//! Runtime-agnostic debounced auto-save state machine for [`Document`] persistence.

use std::time::{Duration, Instant};

use lotype_core::{Document, Version};

use crate::{DocId, DocStore, StoreError};

/// Default quiet period before an edited document is saved.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(500);

/// Default maximum wait from the first unsaved change before forcing a save.
pub const DEFAULT_MAX_WAIT: Duration = Duration::from_secs(5);

/// Timing policy for debounced auto-save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoSaveConfig {
    /// Quiet period after the most recent change before saving.
    pub debounce: Duration,
    /// Optional upper bound between the first unsaved change and a forced save,
    /// preventing starvation under continuous typing or streaming.
    pub max_wait: Option<Duration>,
}

impl Default for AutoSaveConfig {
    fn default() -> Self {
        Self {
            debounce: DEFAULT_DEBOUNCE,
            max_wait: Some(DEFAULT_MAX_WAIT),
        }
    }
}

impl AutoSaveConfig {
    /// Creates a policy with the given `debounce` window and [`DEFAULT_MAX_WAIT`].
    pub fn new(debounce: Duration) -> Self {
        Self {
            debounce,
            max_wait: Some(DEFAULT_MAX_WAIT),
        }
    }

    /// Sets or disables (`None`) the maximum wait before forcing a save.
    pub fn with_max_wait(mut self, max_wait: Option<Duration>) -> Self {
        self.max_wait = max_wait;
        self
    }
}

/// Current persistence state reported by [`SaveTracker`] and `AutoSaver`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveStatus {
    /// Every change known to the saver is persisted in the store.
    Saved,
    /// Unsaved changes are waiting for the debounce window or a flush.
    Dirty,
    /// A save batch is currently being written to the store.
    Saving,
    /// The last save attempt failed; unsaved changes remain queued for retry.
    Failed(String),
}

/// Encoded Loro update(s) ready to be persisted to a [`DocStore`].
#[derive(Debug, Clone, PartialEq)]
pub struct SaveBatch {
    version: Version,
    waiting: Option<Vec<u8>>,
    updates: Vec<Vec<u8>>,
}

impl SaveBatch {
    /// The document [`Version`] covered by this batch.
    pub fn version(&self) -> &Version {
        &self.version
    }

    /// The encoded Loro update blobs to append to a [`DocStore`].
    pub fn updates(&self) -> &[Vec<u8>] {
        &self.updates
    }

    /// Whether the batch carries no update payloads.
    pub fn is_empty(&self) -> bool {
        self.updates.is_empty()
    }

    /// Persists all updates in this batch to `store` under `doc_id`.
    pub async fn write_to<S: DocStore>(&self, store: &S, doc_id: &DocId) -> Result<(), StoreError> {
        store.append_updates(doc_id, &self.updates).await
    }

    #[cfg(feature = "autosave")]
    pub(crate) fn into_parts(self) -> (Version, Option<Vec<u8>>, Vec<Vec<u8>>) {
        (self.version, self.waiting, self.updates)
    }
}

/// Tracks the last persisted [`Version`] of a [`Document`] and computes
/// debounce/max-wait deadlines without binding to any async runtime.
///
/// Suitable for UI event loops (such as GPUI's `BackgroundExecutor`) that own
/// the [`Document`] on the main thread and dispatch [`SaveBatch::write_to`]
/// asynchronously only once a debounce window elapses.
#[derive(Debug, Clone)]
pub struct SaveTracker {
    config: AutoSaveConfig,
    saved_version: Version,
    saved_waiting: Option<Vec<u8>>,
    has_saved_once: bool,
    in_flight: Option<InFlight>,
    dirty_since: Option<Instant>,
    last_change: Option<Instant>,
    last_error: Option<String>,
}

#[derive(Debug, Clone)]
struct InFlight {
    version: Version,
    waiting: Option<Vec<u8>>,
}

impl SaveTracker {
    /// Creates a tracker assuming `saved_version` is already persisted.
    pub fn new(saved_version: Version, config: AutoSaveConfig) -> Self {
        let has_saved_once = saved_version != Version::default();
        Self {
            config,
            saved_version,
            saved_waiting: None,
            has_saved_once,
            in_flight: None,
            dirty_since: None,
            last_change: None,
            last_error: None,
        }
    }

    /// Creates a tracker initialized from a document just restored from a store.
    pub fn for_loaded(doc: &Document, config: AutoSaveConfig) -> Result<Self, StoreError> {
        let saved_version = doc.version();
        let saved_waiting = doc.export_waiting()?;
        let has_saved_once = saved_version != Version::default() || saved_waiting.is_some();
        Ok(Self {
            config,
            saved_version,
            saved_waiting,
            has_saved_once,
            in_flight: None,
            dirty_since: None,
            last_change: None,
            last_error: None,
        })
    }

    /// Creates a tracker for a brand-new document that has not been persisted yet.
    pub fn for_new(config: AutoSaveConfig) -> Self {
        Self::new(Version::default(), config)
    }

    /// Returns the active [`AutoSaveConfig`].
    pub fn config(&self) -> AutoSaveConfig {
        self.config
    }

    /// Returns the last [`Version`] confirmed written to the store.
    pub fn saved_version(&self) -> &Version {
        &self.saved_version
    }

    /// Returns the current [`SaveStatus`].
    pub fn status(&self) -> SaveStatus {
        if self.in_flight.is_some() {
            SaveStatus::Saving
        } else if let Some(error) = &self.last_error {
            SaveStatus::Failed(error.clone())
        } else if self.dirty_since.is_some() {
            SaveStatus::Dirty
        } else {
            SaveStatus::Saved
        }
    }

    /// Reports whether `doc` differs from the last confirmed persisted state.
    pub fn has_unsaved_changes(&self, doc: &Document) -> Result<bool, StoreError> {
        Ok(doc.version() != self.saved_version || doc.export_waiting()? != self.saved_waiting)
    }

    /// Inspects `doc` after a potential edit and arms or resets the debounce
    /// window when `doc` has changes beyond the saved or in-flight state.
    ///
    /// Returns `true` when new unsaved changes were observed; returns `false`
    /// for no-op notifications (such as cursor or selection changes).
    pub fn mark_dirty(&mut self, doc: &Document, now: Instant) -> Result<bool, StoreError> {
        let version = doc.version();
        let waiting = doc.export_waiting()?;
        let baseline = self
            .in_flight
            .as_ref()
            .map(|pending| (&pending.version, &pending.waiting))
            .unwrap_or((&self.saved_version, &self.saved_waiting));
        if &version == baseline.0 && &waiting == baseline.1 {
            return Ok(false);
        }
        self.dirty_since.get_or_insert(now);
        self.last_change = Some(now);
        Ok(true)
    }

    /// The next [`Instant`] at which a save should run, or `None` when clean
    /// or while another save batch is already in flight.
    pub fn next_deadline(&self) -> Option<Instant> {
        if self.in_flight.is_some() {
            return None;
        }
        let (first, last) = (self.dirty_since?, self.last_change?);
        let debounced = last + self.config.debounce;
        let deadline = match self.config.max_wait {
            Some(max_wait) => debounced.min(first + max_wait),
            None => debounced,
        };
        Some(deadline)
    }

    /// Whether the debounce or `max_wait` deadline has been reached at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        self.next_deadline().is_some_and(|deadline| now >= deadline)
    }

    /// Exports the delta since the last confirmed persisted state and marks it
    /// in flight. Returns `Ok(None)` when another batch is already in flight
    /// or when `doc` has no unsaved changes.
    pub fn take_batch(&mut self, doc: &Document) -> Result<Option<SaveBatch>, StoreError> {
        if self.in_flight.is_some() {
            return Ok(None);
        }
        let Some(batch) = export_delta(
            doc,
            &self.saved_version,
            &self.saved_waiting,
            self.has_saved_once,
        )?
        else {
            self.dirty_since = None;
            self.last_change = None;
            self.last_error = None;
            return Ok(None);
        };
        self.in_flight = Some(InFlight {
            version: batch.version.clone(),
            waiting: batch.waiting.clone(),
        });
        self.dirty_since = None;
        self.last_change = None;
        self.last_error = None;
        Ok(Some(batch))
    }

    /// Confirms that `batch` was durably written to the store.
    ///
    /// If `doc` received additional edits while `batch` was in flight, the
    /// tracker remains dirty so the trailing edits are scheduled next.
    pub fn mark_saved(
        &mut self,
        batch: &SaveBatch,
        doc: &Document,
        now: Instant,
    ) -> Result<(), StoreError> {
        self.in_flight = None;
        self.saved_version = batch.version.clone();
        self.saved_waiting = batch.waiting.clone();
        self.has_saved_once = true;
        self.last_error = None;
        if self.has_unsaved_changes(doc)? {
            self.dirty_since.get_or_insert(now);
            self.last_change.get_or_insert(now);
        } else {
            self.dirty_since = None;
            self.last_change = None;
        }
        Ok(())
    }

    /// Records a failed write for the in-flight batch without advancing
    /// [`Self::saved_version`], arming a retry after the debounce interval.
    pub fn mark_failed(&mut self, error: impl Into<String>, now: Instant) {
        self.in_flight = None;
        self.last_error = Some(error.into());
        self.dirty_since = Some(now);
        self.last_change = Some(now);
    }
}

pub(crate) fn export_delta(
    doc: &Document,
    since_version: &Version,
    since_waiting: &Option<Vec<u8>>,
    has_exported_once: bool,
) -> Result<Option<SaveBatch>, StoreError> {
    let version = doc.version();
    let waiting = doc.export_waiting()?;
    let version_changed = &version != since_version;
    let waiting_changed = &waiting != since_waiting;
    if !version_changed && !waiting_changed {
        return Ok(None);
    }
    let mut updates = Vec::new();
    if version_changed {
        if !has_exported_once {
            updates.push(doc.export_snapshot()?);
        } else {
            updates.push(doc.export_updates(since_version)?);
        }
    }
    if waiting_changed && let Some(bytes) = &waiting {
        updates.push(bytes.clone());
    }
    if updates.is_empty() {
        return Ok(None);
    }
    Ok(Some(SaveBatch {
        version,
        waiting,
        updates,
    }))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use lotype_core::test_support::{assert_document, build};
    use lotype_core::{Document, Schema, blocks, p};

    use super::{AutoSaveConfig, SaveStatus, SaveTracker};
    use crate::restore_with_schema;

    #[test]
    fn debounce_and_max_wait_schedule_cleanly_without_spurious_cursor_dirtying() {
        let config = AutoSaveConfig::new(Duration::from_millis(500))
            .with_max_wait(Some(Duration::from_secs(2)));
        let (mut doc, _) = build(blocks![p!["hello"]]);
        let mut tracker = SaveTracker::for_loaded(&doc, config).unwrap();
        let t0 = Instant::now();

        assert_eq!(tracker.status(), SaveStatus::Saved);
        assert!(!tracker.mark_dirty(&doc, t0).unwrap());
        assert_eq!(tracker.next_deadline(), None);

        let block = doc.blocks()[0];
        doc.insert_text(block, 5, " a").unwrap();
        assert!(tracker.mark_dirty(&doc, t0).unwrap());
        assert_eq!(tracker.status(), SaveStatus::Dirty);
        assert_eq!(
            tracker.next_deadline(),
            Some(t0 + Duration::from_millis(500))
        );

        // Continuous typing pushes the debounce window until max_wait caps it.
        doc.insert_text(block, 7, "b").unwrap();
        assert!(
            tracker
                .mark_dirty(&doc, t0 + Duration::from_millis(400))
                .unwrap()
        );
        assert_eq!(
            tracker.next_deadline(),
            Some(t0 + Duration::from_millis(900))
        );

        doc.insert_text(block, 8, "c").unwrap();
        assert!(
            tracker
                .mark_dirty(&doc, t0 + Duration::from_millis(1800))
                .unwrap()
        );
        assert_eq!(tracker.next_deadline(), Some(t0 + Duration::from_secs(2)));
        assert!(!tracker.is_due(t0 + Duration::from_millis(1999)));
        assert!(tracker.is_due(t0 + Duration::from_secs(2)));
    }

    #[test]
    fn edits_during_in_flight_save_and_failures_never_lose_data() {
        let config = AutoSaveConfig::new(Duration::from_millis(200));
        let mut doc = Document::new(Schema::builtin());
        let mut tracker = SaveTracker::for_new(config);
        let t0 = Instant::now();

        let para = doc
            .insert_block(None, 0, lotype_core::block::PARAGRAPH)
            .unwrap();
        doc.insert_text(para, 0, "first").unwrap();
        assert!(tracker.mark_dirty(&doc, t0).unwrap());

        let first_batch = tracker.take_batch(&doc).unwrap().expect("initial batch");
        assert_eq!(tracker.status(), SaveStatus::Saving);
        assert_eq!(tracker.next_deadline(), None);
        // Overlapping take_batch while in flight is suppressed.
        assert!(tracker.take_batch(&doc).unwrap().is_none());

        // Simulate a write failure: saved_version does not advance and dirty stays armed.
        tracker.mark_failed("disk full", t0 + Duration::from_millis(50));
        assert_eq!(tracker.status(), SaveStatus::Failed("disk full".into()));
        assert!(tracker.has_unsaved_changes(&doc).unwrap());
        assert_eq!(
            tracker.next_deadline(),
            Some(t0 + Duration::from_millis(250))
        );

        // Retry succeeds while another edit arrives mid-flight.
        let retry_batch = tracker.take_batch(&doc).unwrap().expect("retry batch");
        assert_eq!(retry_batch.version(), first_batch.version());
        doc.insert_text(para, 5, " second").unwrap();
        assert!(
            tracker
                .mark_dirty(&doc, t0 + Duration::from_millis(260))
                .unwrap()
        );
        tracker
            .mark_saved(&retry_batch, &doc, t0 + Duration::from_millis(270))
            .unwrap();
        assert_eq!(tracker.status(), SaveStatus::Dirty);
        assert_eq!(
            tracker.next_deadline(),
            Some(t0 + Duration::from_millis(460))
        );

        // Second batch exports only the trailing edit and restores cleanly with the first.
        let second_batch = tracker.take_batch(&doc).unwrap().expect("trailing batch");
        tracker
            .mark_saved(&second_batch, &doc, t0 + Duration::from_millis(470))
            .unwrap();
        assert_eq!(tracker.status(), SaveStatus::Saved);

        let mut all_parts = Vec::new();
        all_parts.extend(retry_batch.updates().iter().cloned());
        all_parts.extend(second_batch.updates().iter().cloned());
        let restored = restore_with_schema(Schema::builtin(), all_parts).unwrap();
        assert_document(&restored, None, blocks![p!["first second"]]);
    }
}
