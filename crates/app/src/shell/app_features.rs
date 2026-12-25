//! Command palette execution, Settings & AI `/models` sync, Markdown mirror/import,
//! and native PDF/DOCX export workflow.

use std::path::PathBuf;

use gpui::{Context, Focusable, PathPromptOptions, Window, WindowAppearance};
use lotype_core::Document;
use lotype_export::{ExportMetadata, ExportScope};

use super::app_window::AppWindow;
use super::app_workspace::snapshot_workspace;
use super::command_palette::{PaletteAction, matching_commands};
use super::export_dialog::ExportFormat;
use super::format_timestamp;
use crate::ai::{AiConfig, fetch_models, secret_account_for_workspace};
use crate::prefs::{EditorFontChoice, ThemePreference};

impl AppWindow {
    pub(crate) fn open_palette(
        &mut self,
        search_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette.open = true;
        self.palette.search_only = search_only;
        self.palette.query.clear();
        self.palette.highlighted = 0;
        self.palette
            .input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.palette
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        self.refresh_palette_hits();
        cx.notify();
    }

    pub(crate) fn refresh_palette_hits(&mut self) {
        if let Some(ws) = &self.workspace
            && let Ok(guard) = ws.try_lock()
        {
            self.palette.hits = guard
                .search(&self.palette.query, self.palette.tag_filter.as_deref(), 20)
                .unwrap_or_default();
        }
    }

    pub(crate) fn accept_palette_highlighted(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hit_count = self.palette.hits.len();
        if self.palette.highlighted < hit_count {
            let id = self.palette.hits[self.palette.highlighted].page_id.clone();
            self.run_palette_action(PaletteAction::OpenPage(id), window, cx);
            return;
        }
        let cmds = matching_commands(&self.palette.query, self.palette.search_only);
        if let Some((_, _, action)) = cmds.get(self.palette.highlighted.saturating_sub(hit_count)) {
            self.run_palette_action(action.clone(), window, cx);
        }
    }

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
                self.export_dialog.status = None;
                self.export_dialog.open = true;
            }
            PaletteAction::OpenSettings => self.open_settings(window, cx),
            PaletteAction::MirrorMarkdown => self.mirror_all_markdown(window, cx),
            PaletteAction::ImportMarkdown => self.prompt_import_markdown(window, cx),
            PaletteAction::SwitchWorkspace => self.show_welcome = true,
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
        self.settings_dialog
            .api_key_input
            .update(cx, |i, cx| i.set_value(api_key, window, cx));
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
            let rt = self.runtime.clone();
            let json = cfg.to_json().unwrap_or_default();
            cx.spawn_in(window, async move |this, cx| {
                let _ = rt
                    .spawn(async move {
                        let ws = ws.lock().await;
                        ws.index().set_meta(AiConfig::META_KEY, &json)
                    })
                    .await;
                let _ = this.update_in(cx, |view, window, cx| {
                    view.settings_dialog.status = Some("AI settings saved.".to_owned());
                    view.flush_dirty_now(cx);
                    view.save_state.cache.clear();
                    if let Some(active) = view.active_page_id.clone() {
                        view.open_page(active, window, cx);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(crate) fn apply_theme_preference(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.prefs.theme_preference {
            ThemePreference::System => {
                // Clear any forced NSApplication/native appearance so macOS tracks
                // the system setting for native controls (including traffic lights).
                cx.set_window_appearance(None);
                gpui_component::Theme::sync_system_appearance(Some(window), cx);
            }
            ThemePreference::Light => {
                cx.set_window_appearance(Some(WindowAppearance::Light));
                gpui_component::Theme::change(gpui_component::ThemeMode::Light, Some(window), cx);
            }
            ThemePreference::Dark => {
                cx.set_window_appearance(Some(WindowAppearance::Dark));
                gpui_component::Theme::change(gpui_component::ThemeMode::Dark, Some(window), cx);
            }
        }
        Self::apply_accent_colors(cx);
    }

    pub(crate) fn sync_system_theme(&self, window: &mut Window, cx: &mut Context<Self>) {
        gpui_component::Theme::sync_system_appearance(Some(window), cx);
        Self::apply_accent_colors(cx);
    }

    fn apply_accent_colors(cx: &mut Context<Self>) {
        // Override gpui-component's default monochrome shadcn primary with a
        // crisp native blue accent so primary CTAs stand out in Light and Dark mode.
        gpui_component::Theme::update(cx, |theme| {
            let (base, hover, active) = if theme.mode.is_dark() {
                (
                    gpui::rgb(0x3b82f6).into(),
                    gpui::rgb(0x2563eb).into(),
                    gpui::rgb(0x1d4ed8).into(),
                )
            } else {
                (
                    gpui::rgb(0x2563eb).into(),
                    gpui::rgb(0x1d4ed8).into(),
                    gpui::rgb(0x1e40af).into(),
                )
            };
            let fg: gpui::Hsla = gpui::white();
            theme.colors.primary = base;
            theme.colors.primary_hover = hover;
            theme.colors.primary_active = active;
            theme.colors.primary_foreground = fg;
            theme.colors.button_primary = base;
            theme.colors.button_primary_hover = hover;
            theme.colors.button_primary_active = active;
            theme.colors.button_primary_foreground = fg;
        });
    }

    pub(crate) fn set_theme_preference(
        &mut self,
        pref: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.theme_preference = pref;
        let _ = self.prefs.save();
        self.apply_theme_preference(window, cx);
        cx.notify();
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
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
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
            let Ok(Ok(Some(dest))) = rx.await else {
                return;
            };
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
        let rx = cx.prompt_for_new_path(&dir, Some(&default_name));
        let rt = self.runtime.clone();
        self.export_dialog.status = Some("Exporting…".to_owned());
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(dest))) = rx.await else {
                return;
            };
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
