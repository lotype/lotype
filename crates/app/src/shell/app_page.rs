//! Debounced page persistence, metadata mutations, tree moves, Trash lifecycle,
//! open tabs, navigation history, and backlink refreshes.

use std::time::Duration;

use gpui::{Context, Window};
use lotype_workspace::PageId;

use super::app_window::AppWindow;
use super::app_workspace::snapshot_workspace;
use super::build_schema;

impl AppWindow {
    pub(crate) fn schedule_debounced_save(&mut self, page_id: PageId, cx: &mut Context<Self>) {
        self.dirty_page = Some(page_id.clone());
        self.save_status_label = "Saving…".to_owned();
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(650))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.flush_dirty_now(cx);
            });
        });
        self.pending_save_task = Some(task);
    }

    pub(crate) fn flush_dirty_now(&mut self, cx: &mut Context<Self>) {
        let (Some(page_id), Some(editor), Some(ws)) = (
            self.dirty_page.take(),
            self.active_editor.clone(),
            self.workspace.clone(),
        ) else {
            return;
        };
        self.pending_save_task = None;
        let snapshot = editor.read(cx).editor().document().export_snapshot();
        let Ok(bytes) = snapshot else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let schema = build_schema();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    let doc = lotype_storage::restore_with_schema(schema, [bytes])?;
                    ws.save_page_snapshot(&page_id, &doc).await?;
                    let backlinks = ws.backlinks_to(&page_id).unwrap_or_default();
                    let snap = snapshot_workspace(&ws);
                    Ok::<_, lotype_workspace::WorkspaceError>((backlinks, snap))
                })
                .await;
            let Ok(Ok((backlinks, snap))) = res else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                view.active_backlinks = backlinks;
                if view.dirty_page.is_none() {
                    view.save_status_label = "Saved".to_owned();
                }
                view.notify_active_editor(cx);
                cx.notify();
            });
        })
        .detach();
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
        if self
            .dirty_page
            .as_ref()
            .is_some_and(|dirty| ids.contains(dirty))
        {
            self.dirty_page = None;
            self.pending_save_task = None;
            self.save_status_label = "Saved".to_owned();
        }
        self.history.retain(|id| !ids.contains(id));
        if self.history.is_empty() {
            self.history_index = 0;
        } else {
            self.history_index = self.history_index.min(self.history.len() - 1);
        }
        for id in ids {
            self.collapsed_pages.remove(id);
        }
        self.open_tabs.retain(|id| !ids.contains(id));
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
        self.open_tabs.retain(|id| id != &page_id);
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

    pub(crate) fn navigate_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_index > 0 {
            self.history_index -= 1;
            let id = self.history[self.history_index].clone();
            self.open_page(id, window, cx);
        }
    }

    pub(crate) fn navigate_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.history_index + 1 < self.history.len() {
            self.history_index += 1;
            let id = self.history[self.history_index].clone();
            self.open_page(id, window, cx);
        }
    }

    pub(crate) fn refresh_active_backlinks(&mut self) {
        if let (Some(ws), Some(id)) = (&self.workspace, &self.active_page_id)
            && let Ok(guard) = ws.try_lock()
        {
            self.active_backlinks = guard.backlinks_to(id).unwrap_or_default();
        }
    }
}
