//! Bounded LRU cache of live GPUI `EditorView` instances per open page and
//! lifecycle-safe autosave flush coordination across tab switches, window
//! close, app quit, and AI settings reloads.

use std::collections::HashMap;

use gpui::{Context, Entity, Focusable, Subscription, Task, Window};
use lotype_core::Version;
use lotype_ui::{AiPanel, EditorView};
use lotype_workspace::{Backlink, PageId};

use super::app_window::AppWindow;
use super::app_workspace::snapshot_workspace;

/// Maximum number of page editors kept warm in memory across tab switches.
pub(crate) const MAX_CACHED_PAGES: usize = 10;

/// Live editor state retained for a recently viewed page.
#[derive(Clone)]
pub(crate) struct CachedPage {
    pub(crate) editor: Entity<EditorView>,
    pub(crate) ai_panel: Option<Entity<AiPanel>>,
    pub(crate) backlinks: Vec<Backlink>,
}

/// Bounded LRU map keyed by [`PageId`] (`order.front()` is oldest, `order.back()` is newest).
pub(crate) struct LruPages<T> {
    entries: HashMap<PageId, T>,
    order: Vec<PageId>,
    capacity: usize,
}

impl<T> Default for LruPages<T> {
    fn default() -> Self {
        Self::new(MAX_CACHED_PAGES)
    }
}

impl<T> LruPages<T> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: Vec::new(),
            capacity: capacity.max(1),
        }
    }

    pub(crate) fn get(&mut self, id: &PageId) -> Option<&T> {
        if !self.entries.contains_key(id) {
            return None;
        }
        self.touch(id);
        self.entries.get(id)
    }

    pub(crate) fn insert(&mut self, id: PageId, value: T, protected: &[PageId]) {
        self.entries.insert(id.clone(), value);
        self.touch(&id);
        while self.entries.len() > self.capacity {
            let Some(evict_pos) = self
                .order
                .iter()
                .position(|candidate| candidate != &id && !protected.contains(candidate))
            else {
                break;
            };
            let evicted = self.order.remove(evict_pos);
            self.entries.remove(&evicted);
        }
    }

    pub(crate) fn remove(&mut self, id: &PageId) -> Option<T> {
        self.order.retain(|existing| existing != id);
        self.entries.remove(id)
    }

    pub(crate) fn retain_not(&mut self, removed: &[PageId]) {
        self.order.retain(|id| !removed.contains(id));
        self.entries.retain(|id, _| !removed.contains(id));
    }

    pub(crate) fn clear(&mut self) {
        self.order.clear();
        self.entries.clear();
    }

    fn touch(&mut self, id: &PageId) {
        self.order.retain(|existing| existing != id);
        self.order.push(id.clone());
    }
}

impl LruPages<CachedPage> {
    pub(crate) fn update_backlinks(&mut self, id: &PageId, backlinks: Vec<Backlink>) {
        if let Some(entry) = self.entries.get_mut(id) {
            entry.backlinks = backlinks;
        }
    }

    pub(crate) fn editors(&self) -> Vec<Entity<EditorView>> {
        self.entries.values().map(|e| e.editor.clone()).collect()
    }
}

/// Handle tracking a background Tokio page snapshot write in flight.
pub(crate) struct InFlightSave {
    pub(crate) id: u64,
    pub(crate) page_id: PageId,
    pub(crate) done: async_channel::Receiver<()>,
}

/// Tracks the active editor's observer, last observed document version, unsaved
/// page editors, in-flight Tokio writes, and the bounded LRU editor cache.
#[derive(Default)]
pub(crate) struct ActiveSaveState {
    pub(crate) dirty: Vec<(PageId, Entity<EditorView>)>,
    pub(crate) in_flight: Vec<InFlightSave>,
    pub(crate) next_flight_id: u64,
    pub(crate) closing_window: bool,
    pub(crate) last_version: Option<Version>,
    pub(crate) subscription: Option<Subscription>,
    pub(crate) pending_task: Option<Task<()>>,
    pub(crate) cache: LruPages<CachedPage>,
}

impl ActiveSaveState {
    pub(crate) fn mark_dirty(&mut self, page_id: PageId, editor: Entity<EditorView>) {
        if let Some((_, existing)) = self.dirty.iter_mut().find(|(id, _)| id == &page_id) {
            *existing = editor;
        } else {
            self.dirty.push((page_id, editor));
        }
    }

    pub(crate) fn restore_dirty_if_absent(&mut self, page_id: PageId, editor: Entity<EditorView>) {
        if !self.dirty.iter().any(|(id, _)| id == &page_id) {
            self.dirty.push((page_id, editor));
        }
    }

    pub(crate) fn has_dirty(&self) -> bool {
        !self.dirty.is_empty()
    }

    pub(crate) fn has_in_flight(&self) -> bool {
        self.in_flight.iter().any(|f| !f.done.is_closed())
    }

    pub(crate) fn has_pending_saves(&self) -> bool {
        self.has_dirty() || self.has_in_flight()
    }

    pub(crate) fn is_protected(&self, page_id: &PageId) -> bool {
        self.dirty.iter().any(|(id, _)| id == page_id)
            || self
                .in_flight
                .iter()
                .any(|f| &f.page_id == page_id && !f.done.is_closed())
    }

    pub(crate) fn protected_ids(&self) -> Vec<PageId> {
        let mut ids: Vec<PageId> = self.dirty.iter().map(|(id, _)| id.clone()).collect();
        for f in &self.in_flight {
            if !f.done.is_closed() && !ids.contains(&f.page_id) {
                ids.push(f.page_id.clone());
            }
        }
        ids
    }

    pub(crate) fn active_waiters(&mut self) -> Vec<async_channel::Receiver<()>> {
        self.in_flight.retain(|f| !f.done.is_closed());
        self.in_flight.iter().map(|f| f.done.clone()).collect()
    }

    pub(crate) fn begin_in_flight(
        &mut self,
        page_id: PageId,
    ) -> (
        u64,
        async_channel::Sender<()>,
        Vec<async_channel::Receiver<()>>,
    ) {
        let prev = self.active_waiters();
        self.next_flight_id = self.next_flight_id.wrapping_add(1);
        let id = self.next_flight_id;
        let (tx, rx) = async_channel::bounded(1);
        self.in_flight.push(InFlightSave {
            id,
            page_id,
            done: rx,
        });
        (id, tx, prev)
    }

    pub(crate) fn end_in_flight(&mut self, flight_id: u64) {
        self.in_flight
            .retain(|f| f.id != flight_id && !f.done.is_closed());
    }

    /// Resets workspace-scoped editor state while retaining in-flight completion
    /// receivers from the previous workspace so app quit still awaits them.
    pub(crate) fn reset_for_workspace(&mut self) {
        self.dirty.clear();
        self.in_flight.retain(|f| !f.done.is_closed());
        self.last_version = None;
        self.subscription = None;
        self.pending_task = None;
        self.cache.clear();
    }
}

impl AppWindow {
    /// Hooks app quit and native window close so unsaved debounced edits are
    /// flushed and committed to SQLite before the window or process exits.
    pub(crate) fn register_lifecycle_hooks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_app_quit(|this, cx| {
            let waiters = this.flush_dirty_and_waiters(cx);
            async move {
                for rx in waiters {
                    let _ = rx.recv().await;
                }
            }
        })
        .detach();

        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| {
                if !this.save_state.has_pending_saves() {
                    return true;
                }
                this.request_close_window(window, cx);
                false
            })
            .unwrap_or(true)
        });
    }

    /// Flushes any dirty/in-flight page saves and closes `window` once they
    /// succeed (keeping the window open if a save fails).
    pub(crate) fn request_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let waiters = self.flush_dirty_and_waiters(cx);
        if waiters.is_empty() {
            if !self.save_state.has_dirty() {
                window.remove_window();
            }
            return;
        }
        if self.save_state.closing_window {
            return;
        }
        self.save_state.closing_window = true;
        cx.spawn_in(window, async move |this, cx| {
            for rx in waiters {
                let _ = rx.recv().await;
            }
            let _ = this.update_in(cx, |view, window, _| {
                view.save_state.closing_window = false;
                if !view.save_state.has_pending_saves() {
                    window.remove_window();
                }
            });
        })
        .detach();
    }

    /// Spawns a background worker that persists pages created via `[[` inline
    /// triggers with their pre-assigned real `PageId` without stealing focus.
    pub(crate) fn spawn_inline_link_creator(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> async_channel::Sender<(PageId, String)> {
        let (tx, rx) = async_channel::unbounded::<(PageId, String)>();
        let ws = self.workspace.clone();
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok((new_id, title)) = rx.recv().await {
                let Some(ws) = ws.clone() else {
                    break;
                };
                let res = rt
                    .spawn(async move {
                        let mut ws = ws.lock().await;
                        ws.resolve_or_create_page(Some(&new_id), &title).await?;
                        Ok::<_, lotype_workspace::WorkspaceError>(snapshot_workspace(&ws))
                    })
                    .await;
                if let Ok(Ok(snap)) = res {
                    let _ = this.update_in(cx, |view, _, cx| {
                        if view.workspace_epoch != epoch {
                            return;
                        }
                        view.apply_snapshot(snap);
                        view.notify_active_editor(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
        tx
    }

    /// Activates a cached or newly created page editor, re-attaching the
    /// version-guarded autosave observer without resetting editor state.
    pub(crate) fn activate_editor_page(
        &mut self,
        page_id: PageId,
        cached: CachedPage,
        history_nav: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open_tabs.contains(&page_id) {
            self.open_tabs.push(page_id.clone());
        }
        if history_nav.is_none() && self.history.get(self.history_index) != Some(&page_id) {
            if !self.history.is_empty() {
                self.history.truncate(self.history_index.saturating_add(1));
            }
            self.history.push(page_id.clone());
            self.history_index = self.history.len() - 1;
        }
        self.active_page_id = Some(page_id.clone());
        self.active_backlinks = cached.backlinks;
        self.active_ai_panel = cached.ai_panel;

        let observed_page_id = page_id.clone();
        self.save_state.last_version = Some(cached.editor.read(cx).editor().document().version());
        let editor_sub = cx.observe(&cached.editor, move |this: &mut Self, ed, cx| {
            if this.active_page_id.as_ref() != Some(&observed_page_id) {
                return;
            }
            let version = ed.read(cx).editor().document().version();
            if this.save_state.last_version.as_ref() != Some(&version) {
                this.save_state.last_version = Some(version);
                this.push_collab_local_updates(&observed_page_id, &ed, cx);
                this.schedule_debounced_save(observed_page_id.clone(), ed, cx);
            }
            this.refresh_outline_from_editor(cx);
            cx.notify();
        });
        self.save_state.subscription = Some(editor_sub);

        let focus_handle = cached.editor.read(cx).focus_handle(cx);
        self.active_editor = Some(cached.editor);
        self.sync_collab_on_page_change(&page_id, window, cx);
        self.sync_header_inputs(window, cx);
        self.refresh_outline_from_editor(cx);
        self.notify_active_editor(cx);
        if !self.save_state.has_pending_saves() {
            self.save_status_label = "Saved".to_owned();
        }
        if !self.palette.open && !self.settings_dialog.open && !self.export_dialog.open {
            focus_handle.focus(window, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_evicts_oldest_and_respects_multiple_protected_pages() {
        let mut cache = LruPages::new(2);
        let a = PageId::new("a");
        let b = PageId::new("b");
        let c = PageId::new("c");

        cache.insert(a.clone(), 1, &[]);
        cache.insert(b.clone(), 2, &[]);
        // Touch `a` so `b` becomes oldest.
        assert_eq!(cache.get(&a), Some(&1));
        cache.insert(c.clone(), 3, &[]);
        assert_eq!(cache.get(&b), None);
        assert_eq!(cache.get(&a), Some(&1));
        assert_eq!(cache.get(&c), Some(&3));

        // Protecting oldest entry `a` (e.g. dirty or in-flight save) evicts `c` instead.
        cache.insert(b.clone(), 4, std::slice::from_ref(&a));
        assert_eq!(cache.get(&a), Some(&1));
        assert_eq!(cache.get(&c), None);
        assert_eq!(cache.get(&b), Some(&4));
    }

    #[test]
    fn in_flight_tracking_protects_pages_until_channel_closes() {
        let mut state = ActiveSaveState::default();
        let a = PageId::new("a");
        let (flight_id, tx, prev) = state.begin_in_flight(a.clone());
        assert!(prev.is_empty());
        assert!(state.has_in_flight());
        assert!(state.is_protected(&a));
        assert_eq!(state.protected_ids(), vec![a.clone()]);

        drop(tx);
        assert!(!state.has_in_flight());
        assert!(!state.is_protected(&a));
        state.end_in_flight(flight_id);
        assert!(state.active_waiters().is_empty());
    }

    #[test]
    fn remove_and_retain_not_drop_entries() {
        let mut cache = LruPages::new(4);
        let a = PageId::new("a");
        let b = PageId::new("b");
        let c = PageId::new("c");
        cache.insert(a.clone(), 10, &[]);
        cache.insert(b.clone(), 20, &[]);
        cache.insert(c.clone(), 30, &[]);

        assert_eq!(cache.remove(&b), Some(20));
        cache.retain_not(std::slice::from_ref(&a));
        assert_eq!(cache.get(&a), None);
        assert_eq!(cache.get(&b), None);
        assert_eq!(cache.get(&c), Some(&30));

        cache.clear();
        assert_eq!(cache.get(&c), None);
    }
}
