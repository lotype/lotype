//! Tokio-driven debounced auto-save worker for any [`DocStore`].

use std::sync::Mutex;

use lotype_core::{Document, Schema, Version};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::tracker::{AutoSaveConfig, SaveStatus, export_delta};
use crate::{DocId, DocStore, StoreError, restore_with_schema};

enum Command {
    Append(Vec<Vec<u8>>),
    Flush(oneshot::Sender<Result<(), StoreError>>),
    Shutdown(oneshot::Sender<Result<(), StoreError>>),
}

struct ExportCursor {
    version: Version,
    waiting: Option<Vec<u8>>,
    has_exported_once: bool,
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
    pub fn for_loaded<S: DocStore>(
        store: S,
        doc_id: DocId,
        doc: &Document,
        config: AutoSaveConfig,
    ) -> Result<Self, StoreError> {
        let version = doc.version();
        let waiting = doc.export_waiting()?;
        let has_exported_once = version != Version::default() || waiting.is_some();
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
    pub fn for_new<S: DocStore>(store: S, doc_id: DocId, config: AutoSaveConfig) -> Self {
        Self::new(store, doc_id, Version::default(), config)
    }

    /// Starts an [`AutoSaver`] assuming `saved_version` is already persisted.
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
        let (status_tx, status) = watch::channel(SaveStatus::Saved);
        let worker_doc_id = doc_id.clone();
        let handle = tokio::spawn(worker_loop(store, worker_doc_id, config, rx, status_tx));
        Self {
            doc_id,
            cursor: Mutex::new(cursor),
            tx: Some(tx),
            status,
            worker: Mutex::new(Some(handle)),
        }
    }

    /// The [`DocId`] this saver writes to.
    pub fn doc_id(&self) -> &DocId {
        &self.doc_id
    }

    /// The latest [`SaveStatus`] reported by the background worker.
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
    /// Returns `Ok(true)` if new changes were queued, or `Ok(false)` if `doc`
    /// has not changed (so cursor/selection updates do not reset the timer).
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
        tx.send(Command::Append(updates))
            .map_err(|_| -> StoreError { "auto-save worker stopped".into() })?;
        cursor.version = version;
        cursor.waiting = waiting;
        cursor.has_exported_once = true;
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
    dirty_since: Option<Instant>,
    last_change: Option<Instant>,
    flush_waiters: Vec<oneshot::Sender<Result<(), StoreError>>>,
    closed: bool,
}

impl WorkerState {
    fn new() -> Self {
        Self {
            pending: Vec::new(),
            dirty_since: None,
            last_change: None,
            flush_waiters: Vec::new(),
            closed: false,
        }
    }

    fn apply_command(&mut self, cmd: Command, status_tx: &watch::Sender<SaveStatus>) {
        match cmd {
            Command::Append(updates) => {
                if updates.is_empty() {
                    return;
                }
                let now = Instant::now();
                self.pending.extend(updates);
                self.dirty_since.get_or_insert(now);
                self.last_change = Some(now);
                if *status_tx.borrow() != SaveStatus::Dirty {
                    let _ = status_tx.send(SaveStatus::Dirty);
                }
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

    fn drain_ready(
        &mut self,
        rx: &mut mpsc::UnboundedReceiver<Command>,
        status_tx: &watch::Sender<SaveStatus>,
    ) {
        loop {
            match rx.try_recv() {
                Ok(cmd) => self.apply_command(cmd, status_tx),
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
        let (first, last) = (self.dirty_since?, self.last_change?);
        let debounced = last + config.debounce;
        Some(match config.max_wait {
            Some(max_wait) => debounced.min(first + max_wait),
            None => debounced,
        })
    }
}

async fn worker_loop<S: DocStore>(
    store: S,
    doc_id: DocId,
    config: AutoSaveConfig,
    mut rx: mpsc::UnboundedReceiver<Command>,
    status_tx: watch::Sender<SaveStatus>,
) {
    let mut state = WorkerState::new();

    loop {
        if !state.flush_waiters.is_empty() {
            persist_pending(&store, &doc_id, &mut rx, &mut state, &status_tx).await;
            if state.closed && state.flush_waiters.is_empty() {
                break;
            }
            continue;
        }

        if state.closed {
            if !state.pending.is_empty() {
                persist_pending(&store, &doc_id, &mut rx, &mut state, &status_tx).await;
            }
            break;
        }

        if let Some(deadline) = state.next_deadline(config) {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(cmd)) => state.apply_command(cmd, &status_tx),
                Ok(None) => state.closed = true,
                Err(_) => {
                    persist_pending(&store, &doc_id, &mut rx, &mut state, &status_tx).await;
                }
            }
        } else {
            match rx.recv().await {
                Some(cmd) => state.apply_command(cmd, &status_tx),
                None => break,
            }
        }
    }
}

async fn persist_pending<S: DocStore>(
    store: &S,
    doc_id: &DocId,
    rx: &mut mpsc::UnboundedReceiver<Command>,
    state: &mut WorkerState,
    status_tx: &watch::Sender<SaveStatus>,
) {
    state.drain_ready(rx, status_tx);
    let waiters = std::mem::take(&mut state.flush_waiters);
    if state.pending.is_empty() {
        if *status_tx.borrow() != SaveStatus::Saved {
            let _ = status_tx.send(SaveStatus::Saved);
        }
        for waiter in waiters {
            let _ = waiter.send(Ok(()));
        }
        return;
    }

    let batch = std::mem::take(&mut state.pending);
    state.dirty_since = None;
    state.last_change = None;
    let _ = status_tx.send(SaveStatus::Saving);

    match store.append_updates(doc_id, &batch).await {
        Ok(()) => {
            state.drain_ready(rx, status_tx);
            let next_status = if state.pending.is_empty() {
                SaveStatus::Saved
            } else {
                SaveStatus::Dirty
            };
            let _ = status_tx.send(next_status);
            for waiter in waiters {
                let _ = waiter.send(Ok(()));
            }
        }
        Err(err) => {
            // Preserve causal order by restoring the failed batch ahead of any
            // updates queued while the write was in flight.
            state.drain_ready(rx, status_tx);
            let mut restored = batch;
            restored.append(&mut state.pending);
            state.pending = restored;
            let now = Instant::now();
            state.dirty_since = Some(now);
            state.last_change = Some(now);
            let message = err.to_string();
            let _ = status_tx.send(SaveStatus::Failed(message.clone()));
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
