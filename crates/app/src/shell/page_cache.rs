//! Bounded LRU cache of live GPUI `EditorView` instances per open page so
//! switching tabs preserves Mermaid/Math/Tree-sitter caches, scroll offset,
//! toggle state, and Undo/Redo history without hitting SQLite again.

use std::collections::HashMap;

use gpui::{Context, Entity, Focusable, Subscription, Task, Window};
use lotype_core::Version;
use lotype_ui::{AiPanel, EditorView};
use lotype_workspace::{Backlink, PageId};

use super::app_window::AppWindow;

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

    pub(crate) fn insert(&mut self, id: PageId, value: T, protected: Option<&PageId>) {
        self.entries.insert(id.clone(), value);
        self.touch(&id);
        while self.entries.len() > self.capacity {
            let Some(evict_pos) = self
                .order
                .iter()
                .position(|candidate| candidate != &id && protected != Some(candidate))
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

/// Tracks the active editor's observer, last observed document version, any
/// unsaved change bound strictly to its own `(PageId, Entity<EditorView>)`,
/// and the bounded LRU cache of warm page editors.
#[derive(Default)]
pub(crate) struct ActiveSaveState {
    pub(crate) dirty: Option<(PageId, Entity<EditorView>)>,
    pub(crate) last_version: Option<Version>,
    pub(crate) subscription: Option<Subscription>,
    pub(crate) pending_task: Option<Task<()>>,
    pub(crate) cache: LruPages<CachedPage>,
}

impl AppWindow {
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

        let observed_page_id = page_id;
        self.save_state.last_version = Some(cached.editor.read(cx).editor().document().version());
        let editor_sub = cx.observe(&cached.editor, move |this: &mut Self, ed, cx| {
            if this.active_page_id.as_ref() != Some(&observed_page_id) {
                return;
            }
            let version = ed.read(cx).editor().document().version();
            if this.save_state.last_version.as_ref() != Some(&version) {
                this.save_state.last_version = Some(version);
                this.schedule_debounced_save(observed_page_id.clone(), ed, cx);
            }
            this.refresh_outline_from_editor(cx);
            cx.notify();
        });
        self.save_state.subscription = Some(editor_sub);

        let focus_handle = cached.editor.read(cx).focus_handle(cx);
        self.active_editor = Some(cached.editor);
        self.sync_header_inputs(window, cx);
        self.refresh_outline_from_editor(cx);
        self.notify_active_editor(cx);
        if self.save_state.dirty.is_none() {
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
    fn lru_evicts_oldest_and_respects_protected() {
        let mut cache = LruPages::new(2);
        let a = PageId::new("a");
        let b = PageId::new("b");
        let c = PageId::new("c");

        cache.insert(a.clone(), 1, None);
        cache.insert(b.clone(), 2, None);
        // Touch `a` so `b` becomes oldest.
        assert_eq!(cache.get(&a), Some(&1));
        cache.insert(c.clone(), 3, None);
        assert_eq!(cache.get(&b), None);
        assert_eq!(cache.get(&a), Some(&1));
        assert_eq!(cache.get(&c), Some(&3));

        // Protecting oldest entry `a` evicts `c` instead when inserting `b`.
        cache.insert(b.clone(), 4, Some(&a));
        assert_eq!(cache.get(&a), Some(&1));
        assert_eq!(cache.get(&c), None);
        assert_eq!(cache.get(&b), Some(&4));
    }

    #[test]
    fn remove_and_retain_not_drop_entries() {
        let mut cache = LruPages::new(4);
        let a = PageId::new("a");
        let b = PageId::new("b");
        let c = PageId::new("c");
        cache.insert(a.clone(), 10, None);
        cache.insert(b.clone(), 20, None);
        cache.insert(c.clone(), 30, None);

        assert_eq!(cache.remove(&b), Some(20));
        cache.retain_not(std::slice::from_ref(&a));
        assert_eq!(cache.get(&a), None);
        assert_eq!(cache.get(&b), None);
        assert_eq!(cache.get(&c), Some(&30));

        cache.clear();
        assert_eq!(cache.get(&c), None);
    }
}
