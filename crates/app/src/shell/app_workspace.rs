//! Workspace open/create, snapshot syncing, page loading, and `EditorView`
//! wikilink/`[[` trigger & AI wiring.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Context, PathPromptOptions, Task, Window, div, prelude::*};
use gpui_component::ActiveTheme;
use lotype_ui::{AiPanel, EditorView, InlineTriggerItem, MediaSource, RenderedAtom};
use lotype_workspace::{PageId, PageMeta, TreeNode, Workspace, wikilink};

use super::app_window::{AppWindow, install_editor_extensions, make_editor};
use super::build_schema;
use super::page_cache::CachedPage;
use crate::ai::{AiConfig, OpenAiProvider, secret_account_for_workspace};

pub(crate) struct WsSnapshot {
    name: String,
    pages: Vec<PageMeta>,
    tree: Vec<TreeNode>,
    tags: Vec<String>,
    auto_mirror: bool,
    trash_purge_days: Option<i64>,
}

pub(crate) fn snapshot_workspace(ws: &Workspace) -> WsSnapshot {
    WsSnapshot {
        name: ws.bundle().name(),
        pages: ws.manifest().all_pages(),
        tree: ws.active_tree(),
        tags: ws.index().all_tags().unwrap_or_default(),
        auto_mirror: ws.auto_mirror_enabled(),
        trash_purge_days: ws.trash_purge_days(),
    }
}

impl AppWindow {
    pub(crate) fn prompt_create_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = dirs::document_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&dir, Some("My Workspace"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(target))) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                view.open_workspace_path(target, true, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn prompt_open_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select workspace folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                view.open_workspace_path(path, false, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn open_workspace_path(
        &mut self,
        path: PathBuf,
        create_if_missing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.flush_dirty_now(cx);
        // Advance epoch synchronously so any in-flight tasks from the previous
        // workspace cannot overwrite state (including Trash) after switching.
        self.workspace_epoch = self.workspace_epoch.wrapping_add(1);
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let schema = build_schema();
        let err_path = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let opened = rt
                .spawn(async move {
                    let mut ws = if create_if_missing {
                        Workspace::open_or_create(&path, schema).await?
                    } else {
                        Workspace::open_existing(&path, schema).await?
                    };
                    if create_if_missing {
                        ws.seed_welcome_if_empty().await?;
                    }
                    let path = std::fs::canonicalize(&path).unwrap_or(path);
                    let ai_cfg = AiConfig::from_json(
                        ws.index()
                            .get_meta(AiConfig::META_KEY)
                            .ok()
                            .flatten()
                            .as_deref(),
                    );
                    let first_page = ws.active_tree().first().map(|n| n.meta.id.clone());
                    let snapshot = snapshot_workspace(&ws);
                    Ok::<_, lotype_workspace::WorkspaceError>((
                        path, ws, ai_cfg, first_page, snapshot,
                    ))
                })
                .await;
            let (path, ws, ai_cfg, first_page, snapshot) = match opened {
                Ok(Ok(data)) => data,
                Ok(Err(err)) => {
                    let _ = this.update_in(cx, |view, _, cx| {
                        if view.workspace_epoch != epoch {
                            return;
                        }
                        view.prefs.remove_workspace(&err_path);
                        let _ = view.prefs.save();
                        view.welcome_error =
                            Some(format!("Could not open {}: {err}", err_path.display()));
                        view.show_welcome = true;
                        cx.notify();
                    });
                    return;
                }
                Err(err) => {
                    let _ = this.update_in(cx, |view, _, cx| {
                        if view.workspace_epoch != epoch {
                            return;
                        }
                        view.welcome_error = Some(err.to_string());
                        view.show_welcome = true;
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.prefs.record_workspace(path.clone());
                let _ = view.prefs.save();
                view.welcome_error = None;
                view.workspace_root = Some(path);
                view.workspace = Some(Arc::new(tokio::sync::Mutex::new(ws)));
                view.ai_config = ai_cfg;
                view.show_welcome = false;
                view.open_tabs.clear();
                view.history.clear();
                view.history_index = 0;
                view.open_page_seq = view.open_page_seq.wrapping_add(1);
                view.active_page_id = None;
                view.active_editor = None;
                view.active_ai_panel = None;
                view.active_backlinks.clear();
                view.cached_outline.clear();
                view.cached_word_count = 0;
                view.save_state.reset_for_workspace();
                view.save_status_label = "Saved".to_owned();
                view.trash_expanded = false;
                view.selected_trash.clear();
                view.page_menu = None;
                view.renaming_page = None;
                view.collapsed_pages.clear();
                view.palette.open = false;
                view.palette.tag_filter = None;
                view.palette.query.clear();
                view.palette.hits.clear();
                view.palette.highlighted = 0;
                view.apply_snapshot(snapshot);
                if let Some(id) = first_page {
                    view.open_page(id, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn close_vault(&mut self, cx: &mut Context<Self>) {
        self.flush_dirty_now(cx);
        self.workspace_epoch = self.workspace_epoch.wrapping_add(1);
        self.vault_menu_open = false;
        self.workspace = None;
        self.workspace_root = None;
        self.workspace_name_cache = "Lotype".to_owned();
        self.pages_cache.clear();
        self.tree_cache.clear();
        self.tags_cache.clear();
        if let Ok(mut catalog) = self.page_catalog.lock() {
            catalog.clear();
        }
        self.open_tabs.clear();
        self.history.clear();
        self.history_index = 0;
        self.open_page_seq = self.open_page_seq.wrapping_add(1);
        self.active_page_id = None;
        self.active_editor = None;
        self.active_ai_panel = None;
        self.active_backlinks.clear();
        self.cached_outline.clear();
        self.cached_word_count = 0;
        self.save_state.reset_for_workspace();
        self.save_status_label = "Saved".to_owned();
        self.trash_expanded = false;
        self.selected_trash.clear();
        self.page_menu = None;
        self.renaming_page = None;
        self.collapsed_pages.clear();
        self.palette.open = false;
        self.palette.tag_filter = None;
        self.palette.query.clear();
        self.palette.hits.clear();
        self.palette.highlighted = 0;
        self.show_welcome = true;
        cx.notify();
    }

    pub(crate) fn apply_snapshot(&mut self, snap: WsSnapshot) {
        self.workspace_name_cache = snap.name;
        self.pages_cache = snap.pages;
        self.tree_cache = snap.tree;
        self.tags_cache = snap.tags;
        self.auto_mirror_cache = snap.auto_mirror;
        self.trash_purge_cache = snap.trash_purge_days;
        if let Ok(mut catalog) = self.page_catalog.lock() {
            *catalog = self
                .pages_cache
                .iter()
                .filter(|p| p.trashed_at.is_none())
                .map(|p| (p.id.clone(), p.title.clone()))
                .collect();
        }
    }

    pub(crate) fn create_new_page(
        &mut self,
        parent: Option<PageId>,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let title = title.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    let (meta, _) = ws.create_page(parent.as_ref(), title, None).await?;
                    let snap = snapshot_workspace(&ws);
                    Ok::<_, lotype_workspace::WorkspaceError>((meta.id, snap))
                })
                .await;
            let Ok(Ok((page_id, snap))) = res else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                view.open_page(page_id, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn open_page(
        &mut self,
        page_id: PageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_page_with_history(page_id, None, window, cx);
    }

    pub(crate) fn open_page_with_history(
        &mut self,
        page_id: PageId,
        history_nav: Option<(usize, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        // Flush any dirty active page immediately before switching.
        self.flush_dirty_now(cx);

        self.open_page_seq = self.open_page_seq.wrapping_add(1);
        let seq = self.open_page_seq;
        // Serve warm tabs immediately from the LRU cache without touching SQLite
        // or rebuilding Mermaid/Math/Tree-sitter caches and Undo/Redo history.
        if let Some(cached) = self.save_state.cache.get(&page_id).cloned() {
            self.activate_editor_page(page_id, cached, history_nav, window, cx);
            return;
        }
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let load_id = page_id.clone();
        let bundle_opt = self.workspace_root.clone();
        let ai_cfg = self.ai_config.clone();
        let api_key = bundle_opt
            .as_ref()
            .and_then(|root| {
                self.secrets
                    .get(&secret_account_for_workspace(root))
                    .ok()
                    .flatten()
            })
            .unwrap_or_default();

        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let ws = ws.lock().await;
                    let doc = ws.load_page(&load_id).await?;
                    let backlinks = ws.backlinks_to(&load_id).unwrap_or_default();
                    let bundle = ws.bundle().clone();
                    Ok::<_, lotype_workspace::WorkspaceError>((doc, backlinks, bundle))
                })
                .await;
            let (doc, backlinks, bundle) = match res {
                Ok(Ok(data)) => data,
                _ => {
                    let _ = this.update_in(cx, |view, _, cx| {
                        if view.workspace_epoch != epoch || view.open_page_seq != seq {
                            return;
                        }
                        if let Some((target_idx, prev_idx)) = history_nav {
                            if view.history.get(target_idx) == Some(&page_id) {
                                view.history.remove(target_idx);
                                let restored = if prev_idx > target_idx {
                                    prev_idx - 1
                                } else {
                                    prev_idx
                                };
                                view.history_index =
                                    restored.min(view.history.len().saturating_sub(1));
                            } else {
                                view.history_index =
                                    prev_idx.min(view.history.len().saturating_sub(1));
                            }
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.workspace_epoch != epoch || view.open_page_seq != seq {
                    return;
                }
                let catalog = Arc::clone(&view.page_catalog);
                let link_creator_tx = view.spawn_inline_link_creator(window, cx);
                let host = cx.entity().downgrade();
                let asset_bundle = bundle.clone();
                let resolver_bundle = bundle;
                let has_ai =
                    !ai_cfg.model.trim().is_empty() && !ai_cfg.normalized_base_url().is_empty();
                let rt_for_ai = view.runtime.clone();

                let editor_spacing = view.prefs.editor_spacing.to_spacing();
                let editor_entity = cx.new(|cx| {
                    let header_host = host.clone();
                    let header_page_id = page_id.clone();
                    let mut ed_view = EditorView::new(make_editor(doc), cx)
                        .with_html_clipboard_reader(crate::platform::read_clipboard_html)
                        .with_spacing(editor_spacing)
                        .with_header(move |_, cx| {
                            header_host
                                .read_with(cx, |app, cx| {
                                    app.render_page_header(&header_page_id, cx)
                                })
                                .unwrap_or_else(|_| div().into_any_element())
                        })
                        .with_media_importer(move |path, _| {
                            let res = asset_bundle.import_asset(&path).map_err(|e| e.to_string());
                            Task::ready(res)
                        })
                        .with_media_resolver(move |reference| {
                            resolver_bundle
                                .resolve_asset(reference)
                                .map(MediaSource::Path)
                                .or_else(|| {
                                    (reference.starts_with("http://")
                                        || reference.starts_with("https://"))
                                    .then(|| MediaSource::Url(reference.to_owned()))
                                })
                        })
                        .with_atom_content_view(wikilink::INLINE_TYPE, {
                            let catalog = Arc::clone(&catalog);
                            let host = host.clone();
                            move |content, _, cx| {
                                let (pid, fallback) =
                                    wikilink::read_atom(content.atom).unwrap_or_default();
                                let display = catalog
                                    .lock()
                                    .ok()
                                    .and_then(|list| {
                                        list.iter()
                                            .find(|(id, _)| id.as_str() == pid)
                                            .map(|(_, t)| t.clone())
                                    })
                                    .filter(|t| !t.is_empty())
                                    .unwrap_or(fallback);
                                let label = if display.is_empty() {
                                    "Untitled".to_owned()
                                } else {
                                    display
                                };
                                let host_click = host.clone();
                                let pid_click = pid.clone();
                                let chip = div()
                                    .id(("wl", content.offset))
                                    .px_1()
                                    .rounded_sm()
                                    .bg(cx.theme().muted)
                                    .text_color(cx.theme().link)
                                    .cursor_pointer()
                                    .child(format!("[[{label}]]"))
                                    .on_click(move |_, window, cx| {
                                        let _ = host_click.update(cx, |app, cx| {
                                            app.open_or_create_wikilink(
                                                pid_click.clone(),
                                                label.clone(),
                                                window,
                                                cx,
                                            );
                                        });
                                    });
                                RenderedAtom::new(chip.into_any_element())
                            }
                        })
                        .with_inline_trigger(
                            "[[",
                            Some("]]".to_owned()),
                            {
                                let catalog = Arc::clone(&catalog);
                                move |query| {
                                    let q = query.trim().to_lowercase();
                                    let mut items: Vec<InlineTriggerItem> = catalog
                                        .lock()
                                        .ok()
                                        .map(|list| {
                                            list.iter()
                                                .filter(|(_, t)| {
                                                    q.is_empty() || t.to_lowercase().contains(&q)
                                                })
                                                .take(10)
                                                .map(|(id, t)| {
                                                    InlineTriggerItem::new(id.as_str(), t.clone())
                                                })
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    if !q.is_empty()
                                        && !items.iter().any(|i| i.title.to_lowercase() == q)
                                    {
                                        items.push(
                                            InlineTriggerItem::new(
                                                format!("__new__:{query}"),
                                                query.trim(),
                                            )
                                            .with_subtitle("Create new page")
                                            .as_create_new(),
                                        );
                                    }
                                    items
                                }
                            },
                            {
                                let catalog = Arc::clone(&catalog);
                                let link_creator_tx = link_creator_tx.clone();
                                move |editor, query, item| {
                                    let target_id = if item.create_new {
                                        let needle = item.title.trim().to_lowercase();
                                        let mut existing = None;
                                        if let Ok(mut list) = catalog.lock() {
                                            if let Some((id, _)) = list
                                                .iter()
                                                .find(|(_, t)| t.trim().to_lowercase() == needle)
                                            {
                                                existing = Some(id.clone());
                                            } else {
                                                let new_id = PageId::generate();
                                                list.push((new_id.clone(), item.title.clone()));
                                                let _ = link_creator_tx
                                                    .try_send((new_id.clone(), item.title.clone()));
                                                existing = Some(new_id);
                                            }
                                        }
                                        existing.unwrap_or_else(|| {
                                            let new_id = PageId::generate();
                                            let _ = link_creator_tx
                                                .try_send((new_id.clone(), item.title.clone()));
                                            new_id
                                        })
                                    } else {
                                        PageId::new(item.id.clone())
                                    };
                                    let atom = wikilink::make_atom(target_id.as_str(), &item.title);
                                    let _ = editor.apply(|doc, _| {
                                        doc.delete_text(query.block, query.range.clone())?;
                                        doc.insert_spans(
                                            query.block,
                                            query.range.start,
                                            &[lotype_core::Span::atom(atom, Default::default())],
                                        )?;
                                        Ok(Some(lotype_core::Selection::caret(
                                            lotype_core::Pos::new(
                                                query.block,
                                                query.range.start + lotype_core::OBJECT.len_utf8(),
                                            ),
                                        )))
                                    });
                                }
                            },
                        );

                    if has_ai {
                        let provider = Arc::new(OpenAiProvider::new(
                            rt_for_ai,
                            ai_cfg.normalized_base_url(),
                            api_key.clone(),
                            ai_cfg.model.clone(),
                        ));
                        ed_view = ed_view.with_ai(provider);
                    }
                    install_editor_extensions(ed_view, cx)
                });

                let ai_panel = has_ai.then(|| {
                    let ed = editor_entity.clone();
                    cx.new(|cx| AiPanel::new(ed, window, cx))
                });
                let cached = CachedPage {
                    editor: editor_entity,
                    ai_panel,
                    backlinks,
                };
                let protected = view.save_state.protected_ids();
                view.save_state
                    .cache
                    .insert(page_id.clone(), cached.clone(), &protected);
                view.activate_editor_page(page_id, cached, history_nav, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn open_or_create_wikilink(
        &mut self,
        raw_id: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let pid = (!raw_id.starts_with("dangling:")).then(|| PageId::new(raw_id));
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    let meta = ws.resolve_or_create_page(pid.as_ref(), &title).await?;
                    let snap = snapshot_workspace(&ws);
                    Ok::<_, lotype_workspace::WorkspaceError>((meta.id, snap))
                })
                .await;
            let Ok(Ok((target_id, snap))) = res else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.apply_snapshot(snap);
                view.open_page(target_id, window, cx);
            });
        })
        .detach();
    }
}
