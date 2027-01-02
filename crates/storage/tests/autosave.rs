use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use lotype_core::test_support::{assert_document, build};
use lotype_core::{Document, Schema, block, blocks, p};
use lotype_storage::{
    AutoSaveConfig, AutoSaver, DocId, DocStore, SaveStatus, SqliteStore, StoreError,
    restore_with_schema,
};
use tokio::sync::{Mutex, Notify};

type WriteGate = (Arc<Notify>, Arc<Notify>);

#[derive(Clone)]
struct InstrumentedStore {
    inner: SqliteStore,
    batch_writes: Arc<AtomicUsize>,
    fail_remaining: Arc<AtomicUsize>,
    gate: Arc<Mutex<Option<WriteGate>>>,
}

impl InstrumentedStore {
    fn in_memory() -> Self {
        Self {
            inner: SqliteStore::open(":memory:").unwrap(),
            batch_writes: Arc::new(AtomicUsize::new(0)),
            fail_remaining: Arc::new(AtomicUsize::new(0)),
            gate: Arc::new(Mutex::new(None)),
        }
    }

    fn writes(&self) -> usize {
        self.batch_writes.load(Ordering::SeqCst)
    }

    fn fail_next(&self, count: usize) {
        self.fail_remaining.store(count, Ordering::SeqCst);
    }

    async fn arm_gate(&self) -> (Arc<Notify>, Arc<Notify>) {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        *self.gate.lock().await = Some((Arc::clone(&entered), Arc::clone(&release)));
        (entered, release)
    }
}

impl DocStore for InstrumentedStore {
    async fn load(&self, doc: &DocId) -> Result<Vec<Vec<u8>>, StoreError> {
        self.inner.load(doc).await
    }

    async fn append_update(&self, doc: &DocId, update: &[u8]) -> Result<(), StoreError> {
        self.append_updates(doc, &[update.to_vec()]).await
    }

    async fn append_updates(&self, doc: &DocId, updates: &[Vec<u8>]) -> Result<(), StoreError> {
        let gate = self.gate.lock().await.take();
        if let Some((entered, release)) = gate {
            entered.notify_one();
            release.notified().await;
        }
        self.batch_writes.fetch_add(1, Ordering::SeqCst);
        let remaining = self.fail_remaining.load(Ordering::SeqCst);
        if remaining > 0
            && self
                .fail_remaining
                .compare_exchange(remaining, remaining - 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
        {
            return Err("disk busy".into());
        }
        self.inner.append_updates(doc, updates).await
    }
}

async fn settle_tasks() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn rapid_edits_coalesce_into_one_debounced_sqlite_write() {
    let store = InstrumentedStore::in_memory();
    let doc_id = DocId::new("draft");
    let config =
        AutoSaveConfig::new(Duration::from_millis(300)).with_max_wait(Some(Duration::from_secs(5)));

    let mut doc = Document::new(Schema::builtin());
    let saver = AutoSaver::for_new(store.clone(), doc_id.clone(), config);
    assert_eq!(saver.status(), SaveStatus::Saved);

    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(para, 0, "h").unwrap();
    assert!(saver.record(&doc).unwrap());
    // Status transitions to Dirty synchronously on the caller's thread before any yield.
    assert_eq!(saver.status(), SaveStatus::Dirty);
    tokio::time::advance(Duration::from_millis(100)).await;
    settle_tasks().await;

    for (idx, ch) in [(1, 'e'), (2, 'l'), (3, 'l'), (4, 'o')] {
        doc.insert_text(para, idx, &ch.to_string()).unwrap();
        assert!(saver.record(&doc).unwrap());
        tokio::time::advance(Duration::from_millis(100)).await;
        settle_tasks().await;
    }

    // Still within the 300ms quiet period after the last keystroke.
    assert_eq!(store.writes(), 0);
    assert_eq!(saver.status(), SaveStatus::Dirty);

    // Advance past the remaining 200ms of debounce so the single batch commits.
    tokio::time::advance(Duration::from_millis(250)).await;
    let mut rx = saver.subscribe();
    while *rx.borrow() != SaveStatus::Saved {
        rx.changed().await.unwrap();
    }

    assert_eq!(store.writes(), 1);
    let restored =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&restored, None, blocks![p!["hello"]]);
    saver.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn max_wait_forces_save_under_continuous_typing() {
    let store = InstrumentedStore::in_memory();
    let doc_id = DocId::new("stream");
    let config = AutoSaveConfig::new(Duration::from_millis(500))
        .with_max_wait(Some(Duration::from_millis(1200)));

    let mut doc = Document::new(Schema::builtin());
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    let saver = AutoSaver::for_new(store.clone(), doc_id.clone(), config);

    // Type every 300ms (always shorter than 500ms debounce) for 1500ms total.
    for i in 0..5 {
        doc.insert_text(para, i, "x").unwrap();
        assert!(saver.record(&doc).unwrap());
        tokio::time::advance(Duration::from_millis(300)).await;
        settle_tasks().await;
    }

    // Wait briefly for the max_wait-triggered write to finish.
    tokio::time::advance(Duration::from_millis(50)).await;
    settle_tasks().await;
    assert!(
        store.writes() >= 1,
        "max_wait must force a save even when typing never pauses"
    );

    saver.shutdown().await.unwrap();
    let restored =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&restored, None, blocks![p!["xxxxx"]]);
}

#[tokio::test(start_paused = true)]
async fn noop_record_does_not_mark_dirty_or_delay_debounce() {
    let store = InstrumentedStore::in_memory();
    let doc_id = DocId::new("noop");
    let config = AutoSaveConfig::new(Duration::from_millis(400));

    let (mut doc, _) = build(blocks![p!["base"]]);
    store
        .append_update(&doc_id, &doc.export_snapshot().unwrap())
        .await
        .unwrap();
    let initial_writes = store.writes();

    let saver = AutoSaver::for_loaded(store.clone(), doc_id.clone(), &doc, config).unwrap();
    assert!(!saver.record(&doc).unwrap());
    assert_eq!(saver.status(), SaveStatus::Saved);

    let para = doc.blocks()[0];
    doc.insert_text(para, 4, "!").unwrap();
    assert!(saver.record(&doc).unwrap());

    // Advance 300ms and call record() with no new document edits: must not reset timer.
    tokio::time::advance(Duration::from_millis(300)).await;
    settle_tasks().await;
    assert!(!saver.record(&doc).unwrap());

    // Only 100ms remains until the original 400ms deadline.
    tokio::time::advance(Duration::from_millis(120)).await;
    let mut rx = saver.subscribe();
    while *rx.borrow() != SaveStatus::Saved {
        rx.changed().await.unwrap();
    }
    assert_eq!(store.writes(), initial_writes + 1);
    saver.shutdown().await.unwrap();
}

#[tokio::test]
async fn open_and_flush_resume_incrementally_from_sqlite() {
    let store = SqliteStore::open(":memory:").unwrap();
    let doc_id = DocId::new("notes");
    let config = AutoSaveConfig::new(Duration::from_secs(60));

    let (mut doc, saver) =
        AutoSaver::open(store.clone(), doc_id.clone(), Schema::builtin(), config)
            .await
            .unwrap();
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(para, 0, "chapter 1").unwrap();
    saver.flush_document(&doc).await.unwrap();
    saver.shutdown().await.unwrap();

    // Reopen from SQLite and append incremental edits.
    let (mut reopened, saver2) =
        AutoSaver::open(store.clone(), doc_id.clone(), Schema::builtin(), config)
            .await
            .unwrap();
    assert_document(&reopened, None, blocks![p!["chapter 1"]]);
    let block = reopened.blocks()[0];
    reopened.insert_text(block, 9, " revised").unwrap();
    saver2.record(&reopened).unwrap();
    saver2.shutdown().await.unwrap();

    let final_doc =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&final_doc, None, blocks![p!["chapter 1 revised"]]);
}

#[tokio::test(start_paused = true)]
async fn failed_save_retains_updates_and_recovers_on_retry() {
    let store = InstrumentedStore::in_memory();
    store.fail_next(1);
    let doc_id = DocId::new("retry");
    let config = AutoSaveConfig::new(Duration::from_millis(200));

    let mut doc = Document::new(Schema::builtin());
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(para, 0, "alpha").unwrap();

    let saver = AutoSaver::for_new(store.clone(), doc_id.clone(), config);
    saver.record(&doc).unwrap();

    // Explicit flush surfaces the store error and updates status to Failed.
    let err = saver.flush().await.unwrap_err();
    assert_eq!(err.to_string(), "disk busy");
    assert_eq!(saver.status(), SaveStatus::Failed("disk busy".into()));

    // Additional edits made while Failed stay ordered after the failed batch.
    doc.insert_text(para, 5, " beta").unwrap();
    saver.record(&doc).unwrap();

    // Debounced automatic retry succeeds once the store recovers.
    tokio::time::advance(Duration::from_millis(250)).await;
    let mut rx = saver.subscribe();
    while *rx.borrow() != SaveStatus::Saved {
        rx.changed().await.unwrap();
    }

    let restored =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&restored, None, blocks![p!["alpha beta"]]);
    saver.shutdown().await.unwrap();
}

#[tokio::test]
async fn edits_arriving_while_write_is_in_flight_flush_in_order() {
    let store = InstrumentedStore::in_memory();
    let doc_id = DocId::new("inflight");
    let config = AutoSaveConfig::new(Duration::from_secs(60));

    let mut doc = Document::new(Schema::builtin());
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(para, 0, "one").unwrap();

    let saver = AutoSaver::for_new(store.clone(), doc_id.clone(), config);
    let (entered, release) = store.arm_gate().await;

    saver.record(&doc).unwrap();

    // Start first flush while gated inside `append_updates`.
    {
        let first_flush = saver.flush();
        tokio::pin!(first_flush);

        // Poll until the worker enters the gated store write.
        tokio::select! {
            _ = &mut first_flush => panic!("first flush should wait on the store gate"),
            () = entered.notified() => {}
        }
        assert_eq!(saver.status(), SaveStatus::Saving);

        // Queue a second edit while the first write is still blocked on disk.
        doc.insert_text(para, 3, " two").unwrap();
        assert!(saver.record(&doc).unwrap());

        // Release the first write: first flush resolves, then second flush persists " two".
        release.notify_one();
        first_flush.await.unwrap();
    }
    saver.flush().await.unwrap();
    assert_eq!(saver.status(), SaveStatus::Saved);

    let restored =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&restored, None, blocks![p!["one two"]]);
    saver.shutdown().await.unwrap();
}

#[tokio::test]
async fn out_of_order_waiting_updates_persist_and_restore_when_gap_arrives() {
    let store = SqliteStore::open(":memory:").unwrap();
    let doc_id = DocId::new("waiting");
    let config = AutoSaveConfig::new(Duration::from_secs(60));

    let (mut peer, _) = build(blocks![p!["base"]]);
    let base = peer.export_snapshot().unwrap();
    let block = peer.blocks()[0];
    let v0 = peer.version();
    peer.insert_text(block, 4, " one").unwrap();
    let first = peer.export_updates(&v0).unwrap();
    let v1 = peer.version();
    peer.insert_text(block, 8, " two").unwrap();
    let second = peer.export_updates(&v1).unwrap();

    let mut local = Document::new(Schema::builtin());
    local.import(&base).unwrap();
    let saver = AutoSaver::for_new(store.clone(), doc_id.clone(), config);
    saver.flush_document(&local).await.unwrap();

    // Import `second` before `first` so it sits in Loro's waiting queue.
    local.import(&second).unwrap();
    assert!(saver.record(&local).unwrap());
    saver.flush().await.unwrap();

    // Reopen before `first` arrives: waiting update is preserved in SQLite.
    let (mut reopened, saver2) =
        AutoSaver::open(store.clone(), doc_id.clone(), Schema::builtin(), config)
            .await
            .unwrap();
    assert_document(&reopened, None, blocks![p!["base"]]);

    // Importing the missing `first` update unlocks `second` as well.
    reopened.import(&first).unwrap();
    saver2.flush_document(&reopened).await.unwrap();
    saver2.shutdown().await.unwrap();

    let final_doc =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&final_doc, None, blocks![p!["base one two"]]);
}

#[tokio::test(start_paused = true)]
async fn duration_max_manual_mode_and_zero_debounce_retry_backoff_are_safe() {
    let store = InstrumentedStore::in_memory();
    let manual_id = DocId::new("manual");
    let manual_cfg = AutoSaveConfig::new(Duration::MAX).with_max_wait(None);

    let mut manual_doc = Document::new(Schema::builtin());
    let p0 = manual_doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    manual_doc.insert_text(p0, 0, "manual flush").unwrap();

    let manual_saver = AutoSaver::for_new(store.clone(), manual_id.clone(), manual_cfg);
    assert!(manual_saver.record(&manual_doc).unwrap());
    assert_eq!(manual_saver.status(), SaveStatus::Dirty);
    tokio::time::advance(Duration::from_secs(3600)).await;
    settle_tasks().await;
    assert_eq!(store.writes(), 0);
    manual_saver.flush().await.unwrap();
    assert_eq!(manual_saver.status(), SaveStatus::Saved);
    manual_saver.shutdown().await.unwrap();

    // Persistent failure with Duration::ZERO uses bounded backoff (never spins)
    // and recovers on explicit flush once the store is healthy again.
    let retry_store = InstrumentedStore::in_memory();
    retry_store.fail_next(100);
    let retry_id = DocId::new("backoff");
    let zero_cfg = AutoSaveConfig::new(Duration::ZERO).with_max_wait(Some(Duration::ZERO));

    let mut doc = Document::new(Schema::builtin());
    let p1 = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(p1, 0, "resilient").unwrap();

    let saver = AutoSaver::for_new(retry_store.clone(), retry_id.clone(), zero_cfg);
    assert!(saver.record(&doc).unwrap());

    // Advance 5 minutes of virtual time: initial attempt + 5 backed-off retries = 6 attempts max.
    for _ in 0..30 {
        tokio::time::advance(Duration::from_secs(10)).await;
        settle_tasks().await;
    }
    assert_eq!(retry_store.writes(), 6);
    assert_eq!(saver.status(), SaveStatus::Failed("disk busy".into()));

    // Store recovers: explicit flush persists all buffered updates cleanly.
    retry_store.fail_next(0);
    saver.flush().await.unwrap();
    assert_eq!(saver.status(), SaveStatus::Saved);
    let restored = restore_with_schema(
        Schema::builtin(),
        retry_store.load(&retry_id).await.unwrap(),
    )
    .unwrap();
    assert_document(&restored, None, blocks![p!["resilient"]]);
    saver.shutdown().await.unwrap();
}

#[tokio::test]
async fn mid_flight_edit_during_failed_write_does_not_emit_spurious_dirty_glitch() {
    let store = InstrumentedStore::in_memory();
    store.fail_next(1);
    let doc_id = DocId::new("no-glitch");
    let config = AutoSaveConfig::new(Duration::from_secs(60));

    let mut doc = Document::new(Schema::builtin());
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(para, 0, "first").unwrap();

    let saver = AutoSaver::for_new(store.clone(), doc_id.clone(), config);
    let (entered, release) = store.arm_gate().await;

    saver.record(&doc).unwrap();
    let mut rx = saver.subscribe();

    {
        let failing_flush = saver.flush();
        tokio::pin!(failing_flush);
        tokio::select! {
            _ = &mut failing_flush => panic!("flush should block at write gate"),
            () = entered.notified() => {}
        }
        assert_eq!(*rx.borrow_and_update(), SaveStatus::Saving);

        // Queue another edit while the failing write is in flight: status stays Saving,
        // and when the write fails it transitions directly to Failed without Dirty in between.
        doc.insert_text(para, 5, " second").unwrap();
        assert!(saver.record(&doc).unwrap());
        assert_eq!(saver.status(), SaveStatus::Saving);

        release.notify_one();
        assert!(failing_flush.await.is_err());
    }

    rx.changed().await.unwrap();
    assert_eq!(
        *rx.borrow_and_update(),
        SaveStatus::Failed("disk busy".into())
    );

    // Flushing again persists both "first" and " second" in order.
    saver.flush().await.unwrap();
    let restored =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&restored, None, blocks![p!["first second"]]);
    saver.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn mid_flight_edit_after_max_retries_resets_backoff_and_saves() {
    let store = InstrumentedStore::in_memory();
    store.fail_next(100);
    let doc_id = DocId::new("retry-stall");
    let config = AutoSaveConfig::new(Duration::from_millis(200));

    let mut doc = Document::new(Schema::builtin());
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(para, 0, "first").unwrap();

    let saver = AutoSaver::for_new(store.clone(), doc_id.clone(), config);
    saver.record(&doc).unwrap();

    // Exhaust initial attempt + MAX_AUTO_RETRIES so background retries pause.
    for _ in 0..10 {
        tokio::time::advance(Duration::from_secs(30)).await;
        settle_tasks().await;
    }
    assert_eq!(store.writes(), 6);
    assert_eq!(saver.status(), SaveStatus::Failed("disk busy".into()));

    // Trigger another failing write via flush while queuing a new edit mid-flight.
    let (entered, release) = store.arm_gate().await;
    {
        let failing_flush = saver.flush();
        tokio::pin!(failing_flush);
        tokio::select! {
            _ = &mut failing_flush => panic!("flush should block at write gate"),
            () = entered.notified() => {}
        }
        doc.insert_text(para, 5, " second").unwrap();
        assert!(saver.record(&doc).unwrap());
        release.notify_one();
        assert!(failing_flush.await.is_err());
    }

    // Store recovers: the combined batch must retry automatically instead of stalling.
    store.fail_next(0);
    tokio::time::advance(Duration::from_millis(250)).await;
    let mut rx = saver.subscribe();
    while *rx.borrow() != SaveStatus::Saved {
        rx.changed().await.unwrap();
    }

    let restored =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&restored, None, blocks![p!["first second"]]);
    saver.shutdown().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn dropping_manual_autosaver_flushes_pending_updates() {
    let store = InstrumentedStore::in_memory();
    let doc_id = DocId::new("drop-manual");
    let manual_cfg = AutoSaveConfig::new(Duration::MAX).with_max_wait(None);

    let mut doc = Document::new(Schema::builtin());
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(para, 0, "saved on drop").unwrap();

    let saver = AutoSaver::for_new(store.clone(), doc_id.clone(), manual_cfg);
    assert!(saver.record(&doc).unwrap());
    // Dropping without calling `shutdown()` must still flush pending updates.
    drop(saver);
    for _ in 0..16 {
        settle_tasks().await;
        if store.writes() >= 1 {
            break;
        }
        tokio::time::advance(Duration::from_millis(10)).await;
    }

    let restored =
        restore_with_schema(Schema::builtin(), store.load(&doc_id).await.unwrap()).unwrap();
    assert_document(&restored, None, blocks![p!["saved on drop"]]);
}
