use std::time::{Duration, Instant};

use lotype_core::test_support::{assert_document, build};
use lotype_core::{Document, Schema, blocks, p};

use super::{AutoSaveConfig, MAX_AUTO_RETRIES, MIN_RETRY_DELAY, SaveStatus, SaveTracker};
use crate::restore_with_schema;

#[test]
fn debounce_and_max_wait_schedule_cleanly_without_spurious_cursor_dirtying() {
    let config =
        AutoSaveConfig::new(Duration::from_millis(500)).with_max_wait(Some(Duration::from_secs(2)));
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

    // No-op notifications while dirty (e.g. cursor/selection movement) must return
    // false and must not push the debounce deadline forward.
    assert!(
        !tracker
            .mark_dirty(&doc, t0 + Duration::from_millis(250))
            .unwrap()
    );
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
fn duration_max_and_retry_backoff_never_overflow_or_spin_forever() {
    let manual_only = AutoSaveConfig::new(Duration::MAX).with_max_wait(None);
    let (mut doc, _) = build(blocks![p!["hello"]]);
    let mut tracker = SaveTracker::for_loaded(&doc, manual_only).unwrap();
    let t0 = Instant::now();

    let block = doc.blocks()[0];
    doc.insert_text(block, 5, "!").unwrap();
    assert!(tracker.mark_dirty(&doc, t0).unwrap());
    assert_eq!(tracker.status(), SaveStatus::Dirty);
    assert_eq!(tracker.next_deadline(), None);

    // Zero-debounce failure uses MIN_RETRY_DELAY with exponential backoff and caps attempts.
    let zero_cfg = AutoSaveConfig::new(Duration::ZERO).with_max_wait(Some(Duration::ZERO));
    let mut retry_tracker = SaveTracker::for_new(zero_cfg);
    assert!(retry_tracker.mark_dirty(&doc, t0).unwrap());
    let mut prev_delay = Duration::ZERO;
    for attempt in 1..=MAX_AUTO_RETRIES {
        let _ = retry_tracker.take_batch(&doc).unwrap().unwrap();
        retry_tracker.mark_failed("io err", t0);
        assert_eq!(retry_tracker.status(), SaveStatus::Failed("io err".into()));
        // Cursor move while Failed does not reset backoff or clear Failed.
        assert!(
            !retry_tracker
                .mark_dirty(&doc, t0 + Duration::from_millis(10))
                .unwrap()
        );
        let deadline = retry_tracker.next_deadline().expect("backed-off retry");
        let delay = deadline.duration_since(t0);
        assert!(delay >= MIN_RETRY_DELAY);
        if attempt > 1 {
            assert!(delay > prev_delay);
        }
        prev_delay = delay;
    }
    // Exceeding MAX_AUTO_RETRIES pauses background retries while preserving unsaved data.
    let _ = retry_tracker.take_batch(&doc).unwrap().unwrap();
    retry_tracker.mark_failed("io err", t0);
    assert_eq!(retry_tracker.next_deadline(), None);
    assert!(retry_tracker.has_unsaved_changes(&doc).unwrap());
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
    assert!(tracker.take_batch(&doc).unwrap().is_none());

    // Simulate a write failure: saved_version does not advance and retry is scheduled.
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

#[test]
fn waiting_only_batch_keeps_snapshot_export_pending_for_first_version() {
    let config = AutoSaveConfig::new(Duration::from_millis(100));
    let (mut peer, _) = build(blocks![p!["base"]]);
    let block = peer.blocks()[0];
    peer.insert_text(block, 4, " one").unwrap();
    let v1 = peer.version();
    peer.insert_text(block, 8, " two").unwrap();
    let second = peer.export_updates(&v1).unwrap();

    // Import an out-of-order update into an empty doc (version stays default).
    let mut local = Document::new(Schema::builtin());
    local.import(&second).unwrap();
    let t0 = Instant::now();
    let mut tracker = SaveTracker::for_new(config);
    assert!(tracker.mark_dirty(&local, t0).unwrap());
    let waiting_batch = tracker.take_batch(&local).unwrap().expect("waiting batch");
    tracker.mark_saved(&waiting_batch, &local, t0).unwrap();
    assert!(!tracker.has_saved_once);

    // Also verify `for_loaded` keeps `has_saved_once` false for waiting-only docs.
    let mut loaded_tracker = SaveTracker::for_loaded(&local, config).unwrap();
    assert!(!loaded_tracker.has_saved_once);

    // Now the first real version arrives; both trackers must emit a full snapshot.
    let snap = peer.export_snapshot().unwrap();
    local.import(&snap).unwrap();

    for t in [&mut tracker, &mut loaded_tracker] {
        assert!(t.mark_dirty(&local, t0).unwrap());
        let batch = t.take_batch(&local).unwrap().expect("snapshot batch");
        assert!(!batch.is_empty());
        let restored = restore_with_schema(Schema::builtin(), batch.updates()).unwrap();
        assert_document(&restored, None, blocks![p!["base one two"]]);
    }
}
