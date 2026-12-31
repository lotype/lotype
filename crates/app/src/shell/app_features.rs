//! Command palette execution, Settings & AI `/models` sync, Markdown mirror/import,
//! and native PDF/DOCX export workflow.

use std::path::PathBuf;

use gpui::{Context, PathPromptOptions, Window};
use lotype_core::Document;
use lotype_export::{ExportMetadata, ExportScope};

use super::app_window::AppWindow;
use super::app_workspace::snapshot_workspace;
use super::command_palette::PaletteAction;
use super::export_dialog::ExportFormat;
use super::format_timestamp;
use crate::ai::{AiConfig, fetch_models, secret_account_for_workspace};
use crate::prefs::EditorFontChoice;

impl AppWindow {
    pub(crate) fn run_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette.open = false;
        match action {
            PaletteAction::OpenPage(id) => self.open_page(id, window, cx),
            PaletteAction::NewPage => self.create_new_page(None, "Untitled", window, cx),
            PaletteAction::ToggleFocus => self.toggle_focus_mode(cx),
            PaletteAction::ToggleSidebar => {
                self.sidebar_visible = !self.sidebar_visible;
                self.focus_mode = false;
            }
            PaletteAction::ToggleInspector => {
                self.inspector_visible = !self.inspector_visible;
                self.focus_mode = false;
            }
            PaletteAction::OpenExport => {
                self.export_dialog.show_format_picker = true;
                self.export_dialog.status = None;
                self.export_dialog.open = true;
            }
            PaletteAction::OpenSettings => self.open_settings(window, cx),
            PaletteAction::MirrorMarkdown => self.mirror_all_markdown(window, cx),
            PaletteAction::ImportMarkdown => self.prompt_import_markdown(window, cx),
            PaletteAction::SwitchWorkspace => {
                self.flush_dirty_now(cx);
                self.disconnect_collab(cx);
                self.welcome_error = None;
                self.show_welcome = true;
                self.focus.focus(window, cx);
            }
            PaletteAction::JoinSharedPage => self.open_join_collab_panel(window, cx),
            PaletteAction::CheckForUpdates => {
                self.open_updates_settings(window, cx);
                self.check_for_updates(true, cx);
            }
            PaletteAction::CycleFont => {
                let next = match self.prefs.editor_font {
                    EditorFontChoice::Sans => EditorFontChoice::Serif,
                    EditorFontChoice::Serif => EditorFontChoice::Mono,
                    EditorFontChoice::Mono => EditorFontChoice::Sans,
                };
                self.set_editor_font(next, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.ai_config.base_url.clone();
        let model = self.ai_config.model.clone();
        let api_key = self
            .workspace_root
            .as_ref()
            .and_then(|root| {
                self.secrets
                    .get(&secret_account_for_workspace(root))
                    .ok()
                    .flatten()
            })
            .unwrap_or_default();
        self.settings_dialog
            .base_url_input
            .update(cx, |i, cx| i.set_value(base, window, cx));
        self.settings_dialog.api_key_input.update(cx, |i, cx| {
            i.set_value(api_key, window, cx);
            i.set_masked(true, window, cx);
        });
        self.settings_dialog
            .model_input
            .update(cx, |i, cx| i.set_value(model, window, cx));
        self.settings_dialog.status = None;
        self.settings_dialog.open = true;
        cx.notify();
    }

    pub(crate) fn refresh_ai_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base = self
            .settings_dialog
            .base_url_input
            .read(cx)
            .value()
            .to_string();
        let key = self
            .settings_dialog
            .api_key_input
            .read(cx)
            .value()
            .to_string();
        self.settings_dialog.loading_models = true;
        self.settings_dialog.status = Some("Fetching /models…".to_owned());
        cx.notify();
        let rt = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = rt
                .spawn(async move { fetch_models(&base, &key).await })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                view.settings_dialog.loading_models = false;
                match res {
                    Ok(Ok(models)) => {
                        view.settings_dialog.status =
                            Some(format!("Loaded {} models from /models.", models.len()));
                        view.settings_dialog.available_models = models;
                    }
                    Ok(Err(err)) => view.settings_dialog.status = Some(err),
                    Err(err) => view.settings_dialog.status = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn save_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base = self
            .settings_dialog
            .base_url_input
            .read(cx)
            .value()
            .to_string();
        let key = self
            .settings_dialog
            .api_key_input
            .read(cx)
            .value()
            .to_string();
        let model = self
            .settings_dialog
            .model_input
            .read(cx)
            .value()
            .to_string();
        if let Some(root) = &self.workspace_root {
            let account = secret_account_for_workspace(root);
            let res = if key.trim().is_empty() {
                self.secrets.delete(&account)
            } else {
                self.secrets.set(&account, key.trim())
            };
            if let Err(err) = res {
                self.settings_dialog.status = Some(format!("Keychain error: {err}"));
                cx.notify();
                return;
            }
        }
        let cfg = AiConfig {
            base_url: base,
            model,
        };
        self.ai_config = cfg.clone();
        if let Some(ws) = self.workspace.clone() {
            let epoch = self.workspace_epoch;
            let waiters = self.flush_dirty_and_waiters(cx);
            let rt = self.runtime.clone();
            let json = cfg.to_json().unwrap_or_default();
            cx.spawn_in(window, async move |this, cx| {
                for rx in waiters {
                    let _ = rx.recv().await;
                }
                let _ = rt
                    .spawn(async move {
                        let ws = ws.lock().await;
                        ws.index().set_meta(AiConfig::META_KEY, &json)
                    })
                    .await;
                let more_waiters = this
                    .update_in(cx, |view, _, cx| {
                        if view.workspace_epoch == epoch {
                            view.flush_dirty_and_waiters(cx)
                        } else {
                            Vec::new()
                        }
                    })
                    .unwrap_or_default();
                for rx in more_waiters {
                    let _ = rx.recv().await;
                }
                let _ = this.update_in(cx, |view, window, cx| {
                    if view.workspace_epoch != epoch {
                        return;
                    }
                    if view.save_state.has_dirty() {
                        view.settings_dialog.status =
                            Some("AI settings saved (unsaved page kept in memory).".to_owned());
                    } else {
                        view.settings_dialog.status = Some("AI settings saved.".to_owned());
                        view.save_state.cache.clear();
                        if let Some(active) = view.active_page_id.clone() {
                            view.open_page(active, window, cx);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn set_editor_font(&mut self, font: EditorFontChoice, cx: &mut Context<Self>) {
        self.prefs.editor_font = font;
        let _ = self.prefs.save();
        cx.notify();
    }

    pub(crate) fn toggle_auto_mirror(&mut self, cx: &mut Context<Self>) {
        let next = !self.auto_mirror_cache;
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let _ = rt
                .spawn(async move {
                    let ws = ws.lock().await;
                    ws.set_auto_mirror_enabled(next)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.auto_mirror_cache = next;
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn set_trash_purge_days(&mut self, days: Option<i64>, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let _ = rt
                .spawn(async move {
                    let ws = ws.lock().await;
                    ws.set_trash_purge_days(days)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                view.trash_purge_cache = days;
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn mirror_all_markdown(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let waiters = self.flush_dirty_and_waiters(cx);
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            for rx in waiters {
                let _ = rx.recv().await;
            }
            let res = rt
                .spawn(async move {
                    let ws = ws.lock().await;
                    ws.mirror_all_markdown().await
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch {
                    return;
                }
                if let Ok(Ok(count)) = res {
                    view.settings_dialog.status =
                        Some(format!("Mirrored {count} pages to markdown/."));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn prompt_import_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.clone() else {
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select Markdown file (.md)".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let res = rt
                .spawn(async move {
                    let mut ws = ws.lock().await;
                    let meta = ws.import_markdown_file(&path, None).await?;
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
                view.settings_dialog.open = false;
                view.apply_snapshot(snap);
                view.open_page(page_id, window, cx);
            });
        })
        .detach();
    }

    pub(crate) fn export_active_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(page_id), Some(ws)) = (self.active_page_id.clone(), self.workspace.clone())
        else {
            return;
        };
        let waiters = self.flush_dirty_and_waiters(cx);
        let default_name = self
            .active_page_meta()
            .map(|m| format!("{}.md", sanitize_filename(&m.title)))
            .unwrap_or_else(|| "export.md".to_owned());
        let dir = dirs::desktop_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&dir, Some(&default_name));
        let rt = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            for done in waiters {
                let _ = done.recv().await;
            }
            let Ok(Ok(Some(dest))) = rx.await else {
                return;
            };
            let more = this
                .update_in(cx, |view, _, cx| view.flush_dirty_and_waiters(cx))
                .unwrap_or_default();
            for done in more {
                let _ = done.recv().await;
            }
            let res = rt
                .spawn(async move {
                    let ws = ws.lock().await;
                    let meta = ws.manifest().page(&page_id).ok_or_else(|| {
                        lotype_workspace::WorkspaceError::Index("page not found".to_owned())
                    })?;
                    let doc: Document = ws.load_page(&page_id).await?;
                    let md = lotype_workspace::markdown_io::render_page_markdown(
                        &meta,
                        &doc,
                        ws.manifest(),
                    );
                    std::fs::write(&dest, md)?;
                    Ok::<_, lotype_workspace::WorkspaceError>(dest)
                })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                if let Ok(Ok(dest)) = res {
                    view.save_status_label = format!(
                        "Exported {}",
                        dest.file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("Markdown")
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn run_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(page_id), Some(ws)) = (self.active_page_id.clone(), self.workspace.clone())
        else {
            return;
        };
        let format = self.export_dialog.format;
        let options = self.export_dialog.options.clone();
        let ext = match format {
            ExportFormat::Pdf => "pdf",
            ExportFormat::Docx => "docx",
        };
        let default_name = self
            .active_page_meta()
            .map(|m| format!("{}.{}", sanitize_filename(&m.title), ext))
            .unwrap_or_else(|| format!("export.{ext}"));
        let dir = dirs::desktop_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let waiters = self.flush_dirty_and_waiters(cx);
        let rx = cx.prompt_for_new_path(&dir, Some(&default_name));
        let rt = self.runtime.clone();
        self.export_dialog.status = Some("Exporting…".to_owned());
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            for done in waiters {
                let _ = done.recv().await;
            }
            let Ok(Ok(Some(dest))) = rx.await else {
                let _ = this.update_in(cx, |view, _, cx| {
                    view.export_dialog.status = None;
                    cx.notify();
                });
                return;
            };
            let more = this
                .update_in(cx, |view, _, cx| view.flush_dirty_and_waiters(cx))
                .unwrap_or_default();
            for done in more {
                let _ = done.recv().await;
            }
            let res = rt
                .spawn(async move {
                    let ws = ws.lock().await;
                    let ids = match options.scope {
                        ExportScope::SinglePage => vec![page_id],
                        ExportScope::Subtree => ws.manifest().subtree_ids(&page_id)?,
                    };
                    let mut sections = Vec::new();
                    let bundle = ws.bundle().clone();
                    let manifest_pages = ws.manifest().all_pages();
                    let resolve_asset = |reference: &str| {
                        let path = bundle.resolve_asset(reference)?;
                        let bytes = std::fs::read(&path).ok()?;
                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("png")
                            .to_owned();
                        Some((bytes, ext))
                    };
                    let resolve_link = |pid: &str| {
                        manifest_pages
                            .iter()
                            .find(|p| p.id.as_str() == pid)
                            .map(|p| p.title.clone())
                    };
                    for id in &ids {
                        let Some(meta) = ws.manifest().page(id) else {
                            continue;
                        };
                        let doc: Document = ws.load_page(id).await?;
                        let exp_meta = Some(ExportMetadata {
                            tags: meta.tags.clone(),
                            updated_label: Some(format_timestamp(meta.updated_at)),
                        });
                        sections.push(lotype_export::build_section(
                            meta.title,
                            &doc,
                            exp_meta,
                            &resolve_asset,
                            &resolve_link,
                        ));
                    }
                    let title = sections
                        .first()
                        .map(|s| s.title.clone())
                        .unwrap_or_else(|| "Export".to_owned());
                    let ir = lotype_export::ExportDoc {
                        title,
                        metadata: sections.first().and_then(|s| s.metadata.clone()),
                        sections,
                        options,
                    };
                    let bytes = match format {
                        ExportFormat::Pdf => lotype_export::export_pdf(&ir)
                            .map_err(|e| lotype_workspace::WorkspaceError::Index(e.to_string()))?,
                        ExportFormat::Docx => lotype_export::export_docx(&ir)
                            .map_err(|e| lotype_workspace::WorkspaceError::Index(e.to_string()))?,
                    };
                    std::fs::write(&dest, bytes)?;
                    Ok::<_, lotype_workspace::WorkspaceError>(dest)
                })
                .await;
            let _ = this.update_in(cx, |view, _, cx| {
                match res {
                    Ok(Ok(dest)) => {
                        view.export_dialog.status = Some(format!("Saved to {}", dest.display()));
                    }
                    Ok(Err(err)) => view.export_dialog.status = Some(err.to_string()),
                    Err(err) => view.export_dialog.status = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "export".to_owned()
    } else {
        trimmed.to_owned()
    }
}
