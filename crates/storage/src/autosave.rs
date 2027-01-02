//! Tokio-driven debounced auto-save worker for any [`DocStore`].

use std::sync::{Arc, Mutex};

use lotype_core::{Document, Schema, Version};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::tracker::{
    AutoSaveConfig, SaveStatus, checked_debounce_deadline, export_delta, retry_delay,
};
use crate::{DocId, DocStore, StoreError, restore_with_schema};

enum Command {
    Append {
        seq: u64,
        updates: Vec<Vec<u8>>,
        queued_at: Instant,
    },
    Flush(oneshot::Sender<Result<(), StoreError>>),
    Shutdown(oneshot::Sender<Result<(), StoreError>>),
}

struct ExportCursor {
    version: Version,
    waiting: Option<Vec<u8>>,
    has_exported_once: bool,
}

struct StatusInner {
    queued_seq: u64,
    saved_seq: u64,
    in_flight: bool,
    last_error: Option<String>,
}

impl StatusInner {
    fn status(&self) -> SaveStatus {
        if self.in_flight {
            SaveStatus::Saving
        } else if let Some(err) = &self.last_error {
            SaveStatus::Failed(err.clone())
        } else if self.queued_seq > self.saved_seq {
            SaveStatus::Dirty
        } else {
            SaveStatus::Saved
        }
    }
}

struct StatusCell {
    inner: Mutex<StatusInner>,
    tx: watch::Sender<SaveStatus>,
}

impl StatusCell {
    fn new() -> (Arc<Self>, watch::Receiver<SaveStatus>) {
        let (tx, rx) = watch::channel(SaveStatus::Saved);
        let cell = Arc::new(Self {
            inner: Mutex::new(StatusInner {
                queued_seq: 0,
                saved_seq: 0,
                in_flight: false,
                last_error: None,
            }),
            tx,
        });
        (cell, rx)
    }

    fn publish(&self, next: SaveStatus) {
        self.tx.send_if_modified(|current| {
            if *current != next {
                *current = next;
                true
            } else {
                false
            }
        });
    }

    fn enqueue(
        &self,
        cmd_tx: &mpsc::UnboundedSender<Command>,
        updates: Vec<Vec<u8>>,
    ) -> Result<(), StoreError> {
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| -> StoreError { "auto-save status lock poisoned".into() })?;
        let next_seq = inner.queued_seq + 1;
        cmd_tx
            .send(Command::Append {
                seq: next_seq,
                updates,
                queued_at: Instant::now(),
            })
            .map_err(|_| -> StoreError { "auto-save worker stopped".into() })?;
        inner.queued_seq = next_seq;
        inner.last_error = None;
        let next_status = inner.status();
        self.publish(next_status);
        Ok(())
    }

    fn mark_saving(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.in_flight = true;
            inner.last_error = None;
            let next_status = inner.status();
            self.publish(next_status);
        }
    }

    fn mark_saved(&self, persisted_seq: u64) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.in_flight = false;
            inner.saved_seq = inner.saved_seq.max(persisted_seq);
            inner.last_error = None;
            let next_status = inner.status();
            self.publish(next_status);
        }
    }

    fn mark_failed(&self, message: String) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.in_flight = false;
            inner.last_error = Some(message);
            let next_status = inner.status();
            self.publish(next_status);
        }
    }
}

/// Asynchronous debounced auto-saver that coalesces incremental [`Document`]
/// updates and persists them to a [`DocStore`] on a background Tokio task.
///
/// Call [`Self::record`] synchronously whenever the document changes (for
/// example from a UI edit observer). Rapid edits are debounced according to
/// [`AutoSaveConfig::debounce`] and bounded by [`AutoSaveConfig::max_wait`],
/// then committed in a single [`DocStore::append_updates`] call.
pub struct AutoSaver {
    doc_id: DocId,
    cursor: Mutex<ExportCursor>,
    tx: Option<mpsc::UnboundedSender<Command>>,
    status_cell: Arc<StatusCell>,
    status: watch::Receiver<SaveStatus>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl AutoSaver {
    /// Loads `doc_id` from `store`, restores it with `schema`, and starts a
    /// debounced [`AutoSaver`] anchored at the restored document's version.
    pub async fn open<S: DocStore>(
        store: S,
        doc_id: DocId,
        schema: Schema,
        config: AutoSaveConfig,
    ) -> Result<(Document, Self), StoreError> {
        let parts = store.load(&doc_id).await?;
        let doc = restore_with_schema(schema, parts)?;
        let saver = Self::for_loaded(store, doc_id, &doc, config)?;
        Ok((doc, saver))
    }

    /// Starts an [`AutoSaver`] for a document already restored from `store`.
    ///
    /// # Panics
    ///
    /// Panics if called outside the context of a Tokio runtime because it spawns
    /// a background worker via [`tokio::spawn`].
    pub fn for_loaded<S: DocStore>(
        store: S,
        doc_id: DocId,
        doc: &Document,
        config: AutoSaveConfig,
    ) -> Result<Self, StoreError> {
        let version = doc.version();
        let waiting = doc.export_waiting()?;
        let has_exported_once = version != Version::default();
        Ok(Self::spawn(
            store,
            doc_id,
            ExportCursor {
                version,
                waiting,
                has_exported_once,
            },
            config,
        ))
    }

    /// Starts an [`AutoSaver`] for a brand-new document with nothing stored yet.
    ///
    /// # Panics
    ///
    /// Panics if called outside the context of a Tokio runtime because it spawns
    /// a background worker via [`tokio::spawn`].
    pub fn for_new<S: DocStore>(store: S, doc_id: DocId, config: AutoSaveConfig) -> Self {
        Self::new(store, doc_id, Version::default(), config)
    }

    /// Starts an [`AutoSaver`] assuming `saved_version` is already persisted.
    ///
    /// # Panics
    ///
    /// Panics if called outside the context of a Tokio runtime because it spawns
    /// a background worker via [`tokio::spawn`].
    pub fn new<S: DocStore>(
        store: S,
        doc_id: DocId,
        saved_version: Version,
        config: AutoSaveConfig,
    ) -> Self {
        let has_exported_once = saved_version != Version::default();
        Self::spawn(
            store,
            doc_id,
            ExportCursor {
                version: saved_version,
                waiting: None,
                has_exported_once,
            },
            config,
        )
    }

    fn spawn<S: DocStore>(
        store: S,
        doc_id: DocId,
        cursor: ExportCursor,
        config: AutoSaveConfig,
    ) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let (status_cell, status) = StatusCell::new();
        let worker_doc_id = doc_id.clone();
        let worker_status = Arc::clone(&status_cell);
        let handle = tokio::spawn(worker_loop(store, worker_doc_id, config, rx, worker_status));
        Self {
            doc_id,
            cursor: Mutex::new(cursor),
            tx: Some(tx),
            status_cell,
            status,
            worker: Mutex::new(Some(handle)),
        }
    }

    /// The [`DocId`] this saver writes to.
    pub fn doc_id(&self) -> &DocId {
        &self.doc_id
    }

    /// The latest [`SaveStatus`], updated synchronously when [`Self::record`]
    /// queues new edits and asynchronously as background saves progress.
    pub fn status(&self) -> SaveStatus {
        self.status.borrow().clone()
    }

    /// Returns a [`watch::Receiver`] that yields every [`SaveStatus`] transition.
    pub fn subscribe(&self) -> watch::Receiver<SaveStatus> {
        self.status.clone()
    }

    /// Exports any changes in `doc` since the previous call and schedules them
    /// for debounced persistence.
    ///
    /// Returns `Ok(true)` if new changes were queued (immediately transitioning
    /// [`Self::status`] to [`SaveStatus::Dirty`] unless a write is already in
    /// flight), or `Ok(false)` if `doc` has not changed.
    pub fn record(&self, doc: &Document) -> Result<bool, StoreError> {
        let mut cursor = self
            .cursor
            .lock()
            .map_err(|_| -> StoreError { "auto-save cursor lock poisoned".into() })?;
        let Some(batch) = export_delta(
            doc,
            &cursor.version,
            &cursor.waiting,
            cursor.has_exported_once,
        )?
        else {
            return Ok(false);
        };
        let (version, waiting, updates) = batch.into_parts();
        let tx = self
            .tx
            .as_ref()
            .ok_or_else(|| -> StoreError { "auto-save worker shut down".into() })?;
        self.status_cell.enqueue(tx, updates)?;
        cursor.has_exported_once |= version != Version::default();
        cursor.version = version;
        cursor.waiting = waiting;
        Ok(true)
    }

    /// Immediately persists all queued updates, bypassing the debounce timer,
    /// and waits until the store confirms the write.
    pub async fn flush(&self) -> Result<(), StoreError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let tx = self
            .tx
            .as_ref()
            .ok_or_else(|| -> StoreError { "auto-save worker shut down".into() })?;
        tx.send(Command::Flush(reply_tx))
            .map_err(|_| -> StoreError { "auto-save worker stopped".into() })?;
        reply_rx.await.map_err(|_| -> StoreError {
            "auto-save worker stopped before flush completed".into()
        })?
    }

    /// Convenience helper that calls [`Self::record`] followed by [`Self::flush`].
    pub async fn flush_document(&self, doc: &Document) -> Result<(), StoreError> {
        self.record(doc)?;
        self.flush().await
    }

    /// Flushes all pending updates, stops the background worker, and awaits its
    /// completion.
    pub async fn shutdown(mut self) -> Result<(), StoreError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let send_ok = self
            .tx
            .take()
            .is_some_and(|tx| tx.send(Command::Shutdown(reply_tx)).is_ok());
        let result = if send_ok {
            reply_rx.await.map_err(|_| -> StoreError {
                "auto-save worker stopped before shutdown completed".into()
            })?
        } else {
            Err("auto-save worker already stopped".into())
        };
        let handle = self.worker.lock().ok().and_then(|mut slot| slot.take());
        if let Some(handle) = handle {
            let _ = handle.await;
        }
        result
    }
}

struct WorkerState {
    pending: Vec<Vec<u8>>,
    pending_seq: u64,
    dirty_since: Option<Instant>,
    last_change: Option<Instant>,
    retry_until: Option<Instant>,
    consecutive_failures: u32,
    flush_waiters: Vec<oneshot::Sender<Result<(), StoreError>>>,
    closed: bool,
}

impl WorkerState {
    fn new() -> Self {
        Self {
            pending: Vec::new(),
            pending_seq: 0,
            dirty_since: None,
            last_change: None,
            retry_until: None,
            consecutive_failures: 0,
            flush_waiters: Vec::new(),
            closed: false,
        }
    }

    fn enqueue_command(&mut self, cmd: Command) {
        match cmd {
            Command::Append {
                seq,
                updates,
                queued_at,
            } => {
                if updates.is_empty() {
                    return;
                }
                self.pending.extend(updates);
                self.pending_seq = self.pending_seq.max(seq);
                self.retry_until = None;
                self.consecutive_failures = 0;
                self.dirty_since = Some(
                    self.dirty_since
                        .map_or(queued_at, |first| first.min(queued_at)),
                );
                self.last_change = Some(
                    self.last_change
                        .map_or(queued_at, |last| last.max(queued_at)),
                );
            }
            Command::Flush(reply) => {
                self.flush_waiters.push(reply);
            }
            Command::Shutdown(reply) => {
                self.flush_waiters.push(reply);
                self.closed = true;
            }
        }
    }

    fn drain_ready(&mut self, rx: &mut mpsc::UnboundedReceiver<Command>) {
        loop {
            match rx.try_recv() {
                Ok(cmd) => self.enqueue_command(cmd),
                Err(mpsc::error::TryRecvError::Empty) => break,
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.closed = true;
                    break;
                }
            }
        }
    }

    fn next_deadline(&self, config: AutoSaveConfig) -> Option<Instant> {
        if self.pending.is_empty() {
            return None;
        }
        if self.consecutive_failures > 0 {
            return self.retry_until;
        }
        let (first, last) = (self.dirty_since?, self.last_change?);
        checked_debounce_deadline(config, first, last, Instant::checked_add)
    }
}

async fn worker_loop<S: DocStore>(
    store: S,
    doc_id: DocId,
    config: AutoSaveConfig,
    mut rx: mpsc::UnboundedReceiver<Command>,
    status_cell: Arc<StatusCell>,
) {
    let mut state = WorkerState::new();

    loop {
        if !state.flush_waiters.is_empty() {
            persist_pending(&store, &doc_id, config, &mut rx, &mut state, &status_cell).await;
            if state.closed && state.flush_waiters.is_empty() {
                break;
            }
            continue;
        }

        if state.closed {
            if !state.pending.is_empty() {
                persist_pending(&store, &doc_id, config, &mut rx, &mut state, &status_cell).await;
            }
            break;
        }

        if let Some(deadline) = state.next_deadline(config) {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(cmd)) => state.enqueue_command(cmd),
                Ok(None) => state.closed = true,
                Err(_) => {
                    persist_pending(&store, &doc_id, config, &mut rx, &mut state, &status_cell)
                        .await;
                }
            }
        } else {
            match rx.recv().await {
                Some(cmd) => state.enqueue_command(cmd),
                None => state.closed = true,
            }
        }
    }
}

async fn persist_pending<S: DocStore>(
    store: &S,
    doc_id: &DocId,
    config: AutoSaveConfig,
    rx: &mut mpsc::UnboundedReceiver<Command>,
    state: &mut WorkerState,
    status_cell: &StatusCell,
) {
    state.drain_ready(rx);
    let waiters = std::mem::take(&mut state.flush_waiters);
    if state.pending.is_empty() {
        for waiter in waiters {
            let _ = waiter.send(Ok(()));
        }
        return;
    }

    let batch = std::mem::take(&mut state.pending);
    let batch_seq = state.pending_seq;
    state.dirty_since = None;
    state.last_change = None;
    state.retry_until = None;
    status_cell.mark_saving();

    match store.append_updates(doc_id, &batch).await {
        Ok(()) => {
            state.consecutive_failures = 0;
            state.drain_ready(rx);
            status_cell.mark_saved(batch_seq);
            for waiter in waiters {
                let _ = waiter.send(Ok(()));
            }
        }
        Err(err) => {
            // Preserve causal order by restoring the failed batch ahead of any
            // updates queued while the write was in flight.
            let prev_failures = state.consecutive_failures;
            state.drain_ready(rx);
            let had_new_edits = !state.pending.is_empty();
            let mut restored = batch;
            restored.append(&mut state.pending);
            state.pending = restored;
            if had_new_edits {
                // New edits arrived while the write was in flight: keep their
                // debounce timestamps and reset retry backoff so the combined
                // batch is not stalled past MAX_AUTO_RETRIES.
                state.consecutive_failures = 0;
                state.retry_until = None;
            } else {
                state.consecutive_failures = prev_failures.saturating_add(1);
                state.dirty_since = None;
                state.last_change = None;
                let now = Instant::now();
                state.retry_until = retry_delay(config, state.consecutive_failures)
                    .and_then(|d| now.checked_add(d));
            }
            let message = err.to_string();
            status_cell.mark_failed(message.clone());
            let mut first = Some(err);
            for waiter in waiters {
                let err = first
                    .take()
                    .unwrap_or_else(|| -> StoreError { message.clone().into() });
                let _ = waiter.send(Err(err));
            }
        }
    }
}
