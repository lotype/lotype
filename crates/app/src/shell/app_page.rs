//! Debounced page persistence, metadata mutations, tree moves, Trash lifecycle,
//! open tabs, navigation history, and backlink refreshes.

use std::time::Duration;

use gpui::{Context, Entity, Window};
use lotype_ui::EditorView;
use lotype_workspace::PageId;

use super::app_window::AppWindow;
use super::app_workspace::snapshot_workspace;
use super::build_schema;
pub(crate) use super::page_cache::ActiveSaveState;

impl AppWindow {
    pub(crate) fn schedule_debounced_save(
        &mut self,
        page_id: PageId,
        editor: Entity<EditorView>,
        cx: &mut Context<Self>,
    ) {
        self.save_state.mark_dirty(page_id, editor);
        self.save_status_label = "Saving…".to_owned();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(650))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.flush_dirty_now(cx);
            });
        });
        self.save_state.pending_task = Some(task);
    }

    pub(crate) fn flush_dirty_now(&mut self, cx: &mut Context<Self>) {
        let _ = self.flush_dirty_and_waiters(cx);
    }

    /// Exports all dirty page editors synchronously, dispatches FIFO-ordered
    /// Tokio persistence tasks (protected against LRU eviction while in flight,
    /// restoring dirty state on error), and returns completion receivers for all
    /// currently in-flight saves.
    pub(crate) fn flush_dirty_and_waiters(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Vec<async_channel::Receiver<()>> {
        self.save_state.pending_task = None;
        let Some(ws) = self.workspace.clone() else {
            self.save_state.dirty.clear();
            return self.save_state.active_waiters();
        };
        let pending_dirty = std::mem::take(&mut self.save_state.dirty);
        for (page_id, editor) in pending_dirty {
            let Ok(bytes) = editor.read(cx).editor().document().export_snapshot() else {
                self.save_state.restore_dirty_if_absent(page_id, editor);
                self.save_status_label = "Save failed".to_owned();
                cx.notify();
                continue;
            };
            let (flight_id, done_tx, prev_waiters) =
                self.save_state.begin_in_flight(page_id.clone());
            let saved_id = page_id.clone();
            let retry_editor = editor.clone();
            let epoch = self.workspace_epoch;
            let rt = self.runtime.clone();
            let ws_task = ws.clone();
            let schema = build_schema();

            // Spawn eagerly on Tokio so app quit / window teardown never drops an in-flight commit.
            let join = rt.spawn(async move {
                let _done = done_tx;
                for rx in prev_waiters {
                    let _ = rx.recv().await;
                }
                let mut ws = ws_task.lock().await;
                let doc = lotype_storage::restore_with_schema(schema, [bytes])?;
                ws.save_page_snapshot(&page_id, &doc).await?;
                let backlinks = ws.backlinks_to(&page_id).unwrap_or_default();
                let snap = snapshot_workspace(&ws);
                Ok::<_, lotype_workspace::WorkspaceError>((backlinks, snap))
            });

            cx.spawn(async move |this, cx| {
                let res = join.await;
                let _ = this.update(cx, |view, cx| {
                    view.save_state.end_in_flight(flight_id);
                    if view.workspace_epoch != epoch {
                        return;
                    }
                    match res {
                        Ok(Ok((backlinks, snap))) => {
                            view.apply_snapshot(snap);
                            view.save_state
                                .cache
                                .update_backlinks(&saved_id, backlinks.clone());
                            if !view.open_tabs.contains(&saved_id)
                                && view.active_page_id.as_ref() != Some(&saved_id)
                                && !view.save_state.is_protected(&saved_id)
                            {
                                view.save_state.cache.remove(&saved_id);
                            }
                            if view.active_page_id.as_ref() == Some(&saved_id) {
                                view.active_backlinks = backlinks;
                                view.notify_active_editor(cx);
                            }
                            if !view.save_state.has_pending_saves() {
                                view.save_status_label = "Saved".to_owned();
                            }
                        }
                        Ok(Err(_)) | Err(_) => {
                            let still_active = view
                                .pages_cache
                                .iter()
                                .any(|p| p.id == saved_id && p.trashed_at.is_none());
                            if still_active {
                                view.save_state
                                    .restore_dirty_if_absent(saved_id.clone(), retry_editor);
                                if view.active_page_id.as_ref() == Some(&saved_id) {
                                    view.save_state.last_version = None;
                                }
                                view.save_status_label = "Save failed".to_owned();
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        self.save_state.active_waiters()
    }

    pub(crate) fn rename_page(&mut self, page_id: PageId, title: String, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    ws.rename_page(&page_id, title).await?;
                    Ok::<_, lotype_workspace::WorkspaceError>(snapshot_workspace(&ws))
                })
                .await;
            let Ok(Ok(snap)) = res else { return };
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                view.notify_active_editor(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn set_page_icon(
        &mut self,
        page_id: PageId,
        icon: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    ws.set_icon(&page_id, icon.as_deref()).await?;
                    Ok::<_, lotype_workspace::WorkspaceError>(snapshot_workspace(&ws))
                })
                .await;
            let Ok(Ok(snap)) = res else { return };
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                view.notify_active_editor(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn set_page_tags(
        &mut self,
        page_id: PageId,
        tags: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    ws.set_tags(&page_id, tags).await?;
                    Ok::<_, lotype_workspace::WorkspaceError>(snapshot_workspace(&ws))
                })
                .await;
            let Ok(Ok(snap)) = res else { return };
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                view.notify_active_editor(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn toggle_active_favorite(&mut self, cx: &mut Context<Self>) {
        let Some(meta) = self.active_page_meta() else {
            return;
        };
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let next = !meta.favorite;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    ws.set_favorite(&meta.id, next).await?;
                    Ok::<_, lotype_workspace::WorkspaceError>(snapshot_workspace(&ws))
                })
                .await;
            let Ok(Ok(snap)) = res else { return };
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn move_page_to(
        &mut self,
        page_id: PageId,
        new_parent: Option<PageId>,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    ws.move_page(&page_id, new_parent.as_ref(), index).await?;
                    Ok::<_, lotype_workspace::WorkspaceError>(snapshot_workspace(&ws))
                })
                .await;
            let Ok(Ok(snap)) = res else { return };
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn trash_page(
        &mut self,
        page_id: PageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let pid = page_id.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    let affected = ws.trash_page(&pid).await?;
                    Ok::<_, lotype_workspace::WorkspaceError>((affected, snapshot_workspace(&ws)))
                })
                .await;
            let Ok(Ok((affected, snap))) = res else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                view.remove_pages_from_navigation(&affected, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn restore_pages(&mut self, page_ids: Vec<PageId>, cx: &mut Context<Self>) {
        if page_ids.is_empty() {
            return;
        }
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let clear_ids = page_ids.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    for id in &page_ids {
                        let _ = ws.restore_page(id).await;
                    }
                    Ok::<_, lotype_workspace::WorkspaceError>(snapshot_workspace(&ws))
                })
                .await;
            let Ok(Ok(snap)) = res else { return };
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                for id in &clear_ids {
                    view.selected_trash.remove(id);
                }
                view.apply_snapshot(snap);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn delete_pages_permanently(
        &mut self,
        page_ids: Vec<PageId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if page_ids.is_empty() {
            return;
        }
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    let mut removed = Vec::new();
                    for id in &page_ids {
                        if let Ok(ids) = ws.delete_permanently(id).await {
                            removed.extend(ids);
                        }
                    }
                    Ok::<_, lotype_workspace::WorkspaceError>((removed, snapshot_workspace(&ws)))
                })
                .await;
            let Ok(Ok((removed, snap))) = res else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                for id in &removed {
                    view.selected_trash.remove(id);
                }
                view.cleanup_collab_secrets(&removed);
                view.apply_snapshot(snap);
                view.remove_pages_from_navigation(&removed, window, cx);
            });
        })
        .detach();
    }

    fn remove_pages_from_navigation(
        &mut self,
        ids: &[PageId],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.save_state.dirty.len();
        self.save_state
            .dirty
            .retain(|(dirty_id, _)| !ids.contains(dirty_id));
        if self.save_state.dirty.is_empty() && before > 0 {
            self.save_state.pending_task = None;
            if !self.save_state.has_in_flight() {
                self.save_status_label = "Saved".to_owned();
            }
        }
        prune_history(&mut self.history, &mut self.history_index, ids);
        for id in ids {
            self.collapsed_pages.remove(id);
        }
        self.open_tabs.retain(|id| !ids.contains(id));
        self.save_state.cache.retain_not(ids);
        if self
            .active_page_id
            .as_ref()
            .is_some_and(|active| ids.contains(active))
        {
            if let Some(next) = self.open_tabs.last().cloned() {
                self.open_page(next, window, cx);
            } else {
                self.clear_active_page(window, cx);
            }
        } else {
            cx.notify();
        }
    }

    fn clear_active_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.disconnect_collab(cx);
        self.save_state.subscription = None;
        self.save_state.last_version = None;
        self.active_page_id = None;
        self.active_editor = None;
        self.active_ai_panel = None;
        self.active_backlinks.clear();
        self.cached_outline.clear();
        self.cached_word_count = 0;
        self.sync_header_inputs(window, cx);
        cx.notify();
    }

    pub(crate) fn close_tab(
        &mut self,
        page_id: PageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_page_id.as_ref() == Some(&page_id) {
            self.flush_dirty_now(cx);
        }
        self.open_tabs.retain(|id| id != &page_id);
        if !self.save_state.is_protected(&page_id) {
            self.save_state.cache.remove(&page_id);
        }
        if self.active_page_id.as_ref() == Some(&page_id) {
            if let Some(next) = self.open_tabs.last().cloned() {
                self.open_page(next, window, cx);
            } else {
                self.clear_active_page(window, cx);
            }
        } else {
            cx.notify();
        }
    }

    pub(crate) fn can_go_back(&self) -> bool {
        self.history_index > 0 && self.history_index < self.history.len()
    }

    pub(crate) fn can_go_forward(&self) -> bool {
        !self.history.is_empty() && self.history_index + 1 < self.history.len()
    }

    pub(crate) fn navigate_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_go_back() {
            return;
        }
        let prev_index = self.history_index;
        let target_index = prev_index - 1;
        let id = self.history[target_index].clone();
        self.history_index = target_index;
        self.open_page_with_history(id, Some((target_index, prev_index)), window, cx);
        cx.notify();
    }

    pub(crate) fn navigate_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_go_forward() {
            return;
        }
        let prev_index = self.history_index;
        let target_index = prev_index + 1;
        let id = self.history[target_index].clone();
        self.history_index = target_index;
        self.open_page_with_history(id, Some((target_index, prev_index)), window, cx);
        cx.notify();
    }

    pub(crate) fn refresh_active_backlinks(&mut self, cx: &mut Context<Self>) {
        let (Some(ws), Some(page_id)) = (self.workspace.clone(), self.active_page_id.clone())
        else {
            self.active_backlinks.clear();
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let query_id = page_id.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let ws = ws.lock().await;
                    ws.backlinks_to(&query_id)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch || view.active_page_id.as_ref() != Some(&page_id) {
                    return;
                }
                if let Ok(Ok(links)) = res {
                    view.active_backlinks = links;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// Removes `removed` IDs from `history`, collapsing adjacent duplicates while
/// keeping `index` pointing at the same surviving entry (or nearest valid slot).
fn prune_history(history: &mut Vec<PageId>, index: &mut usize, removed: &[PageId]) {
    let mut new_history: Vec<PageId> = Vec::with_capacity(history.len());
    let mut new_index = 0usize;
    let current_idx = (*index).min(history.len().saturating_sub(1));

    for (i, id) in history.drain(..).enumerate() {
        if removed.contains(&id) {
            if i < current_idx && !new_history.is_empty() {
                new_index = new_history.len() - 1;
            }
            continue;
        }
        if new_history.last() == Some(&id) {
            if i <= current_idx {
                new_index = new_history.len() - 1;
            }
            continue;
        }
        new_history.push(id);
        if i <= current_idx {
            new_index = new_history.len() - 1;
        }
    }

    *history = new_history;
    *index = if history.is_empty() {
        0
    } else {
        new_index.min(history.len() - 1)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prune_history_shifts_index_and_dedups_adjacent() {
        let a = PageId::new("a");
        let b = PageId::new("b");
        let c = PageId::new("c");

        let mut hist = vec![a.clone(), b.clone(), c.clone()];
        let mut idx = 1; // viewing b
        prune_history(&mut hist, &mut idx, std::slice::from_ref(&a));
        assert_eq!(hist, vec![b.clone(), c.clone()]);
        assert_eq!(idx, 0); // still viewing b

        let mut hist2 = vec![a.clone(), b.clone(), a.clone()];
        let mut idx2 = 2; // viewing second a
        prune_history(&mut hist2, &mut idx2, &[b]);
        assert_eq!(hist2, vec![a]);
        assert_eq!(idx2, 0);
    }
}
