//! Root GPUI window hosting one open workspace, tab bar, collapsible sidebar,
//! centered Notion/Craft-style page header + `EditorView`, right inspector,
//! and modal overlays (`⌘K` palette, export, settings).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use gpui::{Context, Entity, FocusHandle, Focusable, Render, Window, div, prelude::*, px};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme, StyledExt, h_flex, v_flex};
use lotype_core::Editor;
use lotype_ui::{AiPanel, EditorView};
use lotype_workspace::{Backlink, PageId, PageMeta, TreeNode, Workspace};

use super::app_page::ActiveSaveState;
use super::command_palette::{CommandPaletteState, render_palette};
use super::export_dialog::{ExportDialogState, render_export_dialog};
use super::inspector::render_inspector;
use super::page_menu::{PageMenuState, render_page_menu};
use super::settings_dialog::{SettingsDialogState, render_settings_dialog};
use super::sidebar::render_sidebar;
use super::tabs::{render_more_menu, render_tab_bar};
use super::welcome::render_welcome;
use super::{InspectorTab, OutlineEntry, extract_outline, format_timestamp, word_count};
use crate::ai::AiConfig;
use crate::platform::{self, SecretStore};
use crate::prefs::{AppPrefs, ThemePreference};

/// Shared snapshot of page titles/IDs accessible synchronously inside `[[` trigger callbacks.
pub type PageCatalog = Arc<Mutex<Vec<(PageId, String)>>>;

/// Root view for a single workspace window.
pub struct AppWindow {
    pub(crate) runtime: tokio::runtime::Handle,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) prefs: AppPrefs,
    pub(crate) workspace: Option<Arc<tokio::sync::Mutex<Workspace>>>,
    pub(crate) workspace_epoch: u64,
    pub(crate) workspace_root: Option<PathBuf>,
    pub(crate) workspace_name_cache: String,
    pub(crate) pages_cache: Vec<PageMeta>,
    pub(crate) tree_cache: Vec<TreeNode>,
    pub(crate) tags_cache: Vec<String>,
    pub(crate) auto_mirror_cache: bool,
    pub(crate) trash_purge_cache: Option<i64>,
    pub(crate) page_catalog: PageCatalog,
    pub(crate) ai_config: AiConfig,
    pub(crate) show_welcome: bool,
    pub(crate) welcome_error: Option<String>,

    pub(crate) open_tabs: Vec<PageId>,
    pub(crate) active_page_id: Option<PageId>,
    pub(crate) history: Vec<PageId>,
    pub(crate) history_index: usize,
    pub(crate) open_page_seq: u64,
    pub(crate) active_editor: Option<Entity<EditorView>>,
    pub(crate) active_ai_panel: Option<Entity<AiPanel>>,
    pub(crate) active_backlinks: Vec<Backlink>,
    pub(crate) cached_outline: Vec<OutlineEntry>,
    pub(crate) cached_word_count: usize,
    pub(crate) save_status_label: String,
    pub(crate) save_state: ActiveSaveState,

    pub(crate) rename_input: Entity<InputState>,
    pub(crate) renaming_page: Option<PageId>,
    pub(crate) page_menu: Option<PageMenuState>,
    pub(crate) icon_input: Entity<InputState>,
    pub(crate) emoji_picker: super::emoji_picker::EmojiPickerState,
    pub(crate) tags_input: Entity<InputState>,
    pub(crate) syncing_inputs: bool,

    pub(crate) sidebar_visible: bool,
    pub(crate) sidebar_width: f32,
    pub(crate) inspector_visible: bool,
    pub(crate) inspector_width: f32,
    pub(crate) inspector_tab: InspectorTab,
    pub(crate) focus_mode: bool,
    pub(crate) trash_expanded: bool,
    pub(crate) selected_trash: HashSet<PageId>,
    pub(crate) vault_menu_open: bool,
    pub(crate) more_menu_open: bool,
    pub(crate) collapsed_pages: HashSet<PageId>,

    pub(crate) palette: CommandPaletteState,
    pub(crate) export_dialog: ExportDialogState,
    pub(crate) settings_dialog: SettingsDialogState,
    pub(crate) focus: FocusHandle,
}

impl AppWindow {
    /// Creates a new workspace window, opening `initial_workspace` if provided
    /// or otherwise restoring the last opened workspace.
    pub fn new(
        runtime: tokio::runtime::Handle,
        initial_workspace: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = AppPrefs::load();
        let secrets = platform::default_secret_store();

        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Page title"));
        let icon_input = cx.new(|cx| InputState::new(window, cx).placeholder("Search or :smile"));
        let tags_input = cx.new(|cx| InputState::new(window, cx).placeholder("guide, notes"));

        cx.subscribe_in(&rename_input, window, |this, _, event, window, cx| {
            if !this.syncing_inputs
                && matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                && let Some(id) = this.renaming_page.take()
            {
                let title = this.rename_input.read(cx).value().trim().to_owned();
                if !title.is_empty() {
                    this.rename_page(id, title, cx);
                }
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.restore_editor_focus(window, cx);
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&icon_input, window, |this, _, event, window, cx| {
            if this.syncing_inputs || !this.emoji_picker.open {
                return;
            }
            match event {
                InputEvent::Change => {
                    let raw = this.icon_input.read(cx).value().trim().to_owned();
                    if raw.len() >= 3
                        && raw.starts_with(':')
                        && raw.ends_with(':')
                        && let Some(glyph) = super::emoji_picker::resolve_shortcode(&raw)
                    {
                        this.apply_page_icon(Some(glyph.to_owned()), window, cx);
                        return;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let raw = this.icon_input.read(cx).value().trim().to_owned();
                    let next = if raw.is_empty() {
                        None
                    } else if let Some(glyph) = super::emoji_picker::resolve_shortcode(&raw) {
                        Some(glyph.to_owned())
                    } else if let Some(first) = super::emoji_picker::search_emojis(&raw).first() {
                        Some(first.as_str().to_owned())
                    } else {
                        Some(raw)
                    };
                    this.apply_page_icon(next, window, cx);
                }
                _ => {}
            }
        })
        .detach();
        cx.subscribe_in(&tags_input, window, |this, _, event, _, cx| {
            if !this.syncing_inputs
                && matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. })
                && let Some(id) = this.active_page_id.clone()
            {
                let raw = this.tags_input.read(cx).value().to_string();
                let tags = raw
                    .split(',')
                    .map(|t| t.trim().to_owned())
                    .filter(|t| !t.is_empty())
                    .collect();
                this.set_page_tags(id, tags, cx);
            }
        })
        .detach();

        let palette = CommandPaletteState::new(window, cx);
        let settings_dialog = SettingsDialogState::new(window, cx);
        let to_open = initial_workspace.or_else(|| {
            prefs
                .last_workspace
                .clone()
                .filter(|p| p.join("workspace.db").exists())
        });

        let mut this = Self {
            runtime,
            secrets,
            prefs,
            workspace: None,
            workspace_epoch: 0,
            workspace_root: None,
            workspace_name_cache: "Lotype".to_owned(),
            pages_cache: Vec::new(),
            tree_cache: Vec::new(),
            tags_cache: Vec::new(),
            auto_mirror_cache: false,
            trash_purge_cache: None,
            page_catalog: Arc::new(Mutex::new(Vec::new())),
            ai_config: AiConfig::default(),
            show_welcome: to_open.is_none(),
            welcome_error: None,
            open_tabs: Vec::new(),
            active_page_id: None,
            history: Vec::new(),
            history_index: 0,
            open_page_seq: 0,
            active_editor: None,
            active_ai_panel: None,
            active_backlinks: Vec::new(),
            cached_outline: Vec::new(),
            cached_word_count: 0,
            save_status_label: "Saved".to_owned(),
            save_state: ActiveSaveState::default(),
            rename_input,
            renaming_page: None,
            page_menu: None,
            icon_input,
            emoji_picker: Default::default(),
            tags_input,
            syncing_inputs: false,
            sidebar_visible: true,
            sidebar_width: 248.0,
            inspector_visible: true,
            inspector_width: 280.0,
            inspector_tab: InspectorTab::Outline,
            focus_mode: false,
            trash_expanded: false,
            selected_trash: HashSet::new(),
            vault_menu_open: false,
            more_menu_open: false,
            collapsed_pages: HashSet::new(),
            palette,
            export_dialog: ExportDialogState::default(),
            settings_dialog,
            focus: cx.focus_handle(),
        };

        if let Some(path) = to_open {
            this.open_workspace_path(path, false, window, cx);
        }
        this.apply_theme_preference(window, cx);
        cx.observe_window_appearance(window, |this, window, cx| {
            if this.prefs.theme_preference == ThemePreference::System {
                this.sync_system_theme(window, cx);
                cx.notify();
            }
        })
        .detach();
        this
    }

    pub(crate) fn workspace_name(&self) -> String {
        self.workspace_name_cache.clone()
    }

    pub(crate) fn auto_mirror_enabled(&self) -> bool {
        self.auto_mirror_cache
    }

    pub(crate) fn trash_purge_days(&self) -> Option<i64> {
        self.trash_purge_cache
    }

    pub(crate) fn active_tree(&self) -> Vec<TreeNode> {
        self.tree_cache.clone()
    }

    pub(crate) fn favorites(&self) -> Vec<PageMeta> {
        let mut favs: Vec<_> = self
            .pages_cache
            .iter()
            .filter(|p| p.trashed_at.is_none() && p.favorite)
            .cloned()
            .collect();
        favs.sort_by_key(|a| a.title.to_lowercase());
        favs
    }

    pub(crate) fn trash(&self) -> Vec<PageMeta> {
        let mut items: Vec<_> = self
            .pages_cache
            .iter()
            .filter(|p| p.trashed_at.is_some())
            .cloned()
            .collect();
        items.sort_by_key(|a| std::cmp::Reverse(a.trashed_at));
        items
    }

    pub(crate) fn available_tags(&self) -> Vec<String> {
        self.tags_cache.clone()
    }

    pub(crate) fn page_meta(&self, id: &PageId) -> Option<PageMeta> {
        self.pages_cache.iter().find(|p| &p.id == id).cloned()
    }

    pub(crate) fn active_page_meta(&self) -> Option<PageMeta> {
        let id = self.active_page_id.as_ref()?;
        self.page_meta(id)
    }

    pub(crate) fn active_outline(&self) -> Vec<OutlineEntry> {
        let Some(editor) = &self.active_editor else {
            return Vec::new();
        };
        let _ = editor;
        // Read on demand via window/cx helper stored or re-queried in render when available.
        self.cached_outline.clone()
    }

    pub(crate) fn active_word_count(&self) -> usize {
        self.cached_word_count
    }

    pub(crate) fn refresh_outline_from_editor(&mut self, cx: &Context<Self>) {
        if let Some(editor) = &self.active_editor {
            let doc = editor.read(cx).editor().document();
            self.cached_outline = extract_outline(doc);
            self.cached_word_count = word_count(doc);
        } else {
            self.cached_outline.clear();
            self.cached_word_count = 0;
        }
    }

    pub(crate) fn begin_rename_page(
        &mut self,
        page_id: PageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .page_meta(&page_id)
            .map(|m| m.title)
            .unwrap_or_default();
        self.syncing_inputs = true;
        self.rename_input
            .update(cx, |input, cx| input.set_value(current, window, cx));
        self.syncing_inputs = false;
        self.renaming_page = Some(page_id);
        self.rename_input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    pub(crate) fn toggle_emoji_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.emoji_picker.open = !self.emoji_picker.open;
        if self.emoji_picker.open {
            self.syncing_inputs = true;
            self.icon_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.syncing_inputs = false;
            self.icon_input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn apply_page_icon(
        &mut self,
        icon: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.emoji_picker.open = false;
        self.syncing_inputs = true;
        self.icon_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.syncing_inputs = false;
        if let Some(id) = self.active_page_id.clone() {
            self.set_page_icon(id, icon, cx);
        }
        self.restore_editor_focus(window, cx);
        cx.notify();
    }

    pub(crate) fn sync_header_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let meta = self.active_page_meta();
        self.syncing_inputs = true;
        self.emoji_picker.open = false;
        self.more_menu_open = false;
        if let Some(meta) = meta {
            let tags = meta.tags.join(", ");
            self.icon_input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.tags_input
                .update(cx, |input, cx| input.set_value(tags, window, cx));
        }
        self.syncing_inputs = false;
    }

    pub(crate) fn toggle_focus_mode(&mut self, cx: &mut Context<Self>) {
        self.focus_mode = !self.focus_mode;
        cx.notify();
    }

    pub(crate) fn focus_inspector_tab(&mut self, tab: InspectorTab, cx: &mut Context<Self>) {
        self.focus_mode = false;
        if self.inspector_visible && self.inspector_tab == tab {
            self.inspector_visible = false;
        } else {
            self.inspector_visible = true;
            self.inspector_tab = tab;
            if tab == InspectorTab::Backlinks {
                self.refresh_active_backlinks();
            }
        }
        cx.notify();
    }

    pub(crate) fn notify_active_editor(&self, cx: &mut Context<Self>) {
        if let Some(editor) = &self.active_editor {
            editor.update(cx, |_, cx| cx.notify());
        }
    }

    pub(crate) fn render_page_header(&self, page_id: &PageId, cx: &gpui::App) -> gpui::AnyElement {
        let Some(meta) = self.page_meta(page_id) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .pt_8()
            .pb_3()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .children(
                        meta.icon
                            .clone()
                            .filter(|i| !i.is_empty())
                            .map(|icon| div().text_2xl().child(icon)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_2xl()
                            .font_bold()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(if meta.title.trim().is_empty() {
                                "Untitled".to_owned()
                            } else {
                                meta.title.clone()
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .text_xs()
                    .text_color(muted)
                    .when(!meta.tags.is_empty(), |r| {
                        r.child(
                            meta.tags
                                .iter()
                                .map(|t| format!("#{t}"))
                                .collect::<Vec<_>>()
                                .join("  "),
                        )
                    })
                    .child(format!("Updated {}", format_timestamp(meta.updated_at))),
            )
            .into_any_element()
    }

    fn render_editor_area(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let max_w = px(self.prefs.reading_width);
        if self.active_page_id.is_none() {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child("Select or create a page to start writing."),
                )
                .into_any_element();
        }
        let Some(editor) = &self.active_editor else {
            return v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .child(div().text_sm().text_color(muted).child("Loading page…"))
                .into_any_element();
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .bg(cx.theme().background)
            .font_family(self.prefs.editor_font.family())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(max_w)
                    .mx_auto()
                    .px_6()
                    .pb_8()
                    .child(editor.clone()),
            )
            .into_any_element()
    }
}

impl Focusable for AppWindow {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for AppWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.show_welcome || self.workspace.is_none() {
            return div()
                .size_full()
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &super::CloseWindow, window, cx| {
                    this.handle_close_shortcut(window, cx);
                }))
                .on_key_down(cx.listener(Self::handle_key_down))
                .child(render_welcome(self, window, cx))
                .into_any_element();
        }

        let show_sidebar = self.sidebar_visible && !self.focus_mode;
        let show_inspector = self.inspector_visible && !self.focus_mode;

        div()
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &super::CloseWindow, window, cx| {
                this.handle_close_shortcut(window, cx);
            }))
            .capture_key_down(cx.listener(Self::handle_capture_key_down))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.vault_menu_open {
                        this.vault_menu_open = false;
                        cx.notify();
                    }
                }),
            )
            .child(
                h_flex()
                    .size_full()
                    .overflow_hidden()
                    .bg(cx.theme().background)
                    .when(show_sidebar, |row| {
                        row.child(render_sidebar(self, window, cx))
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(render_tab_bar(self, window, cx))
                            .child(self.render_editor_area(window, cx)),
                    )
                    .when(show_inspector, |row| {
                        row.child(render_inspector(self, window, cx))
                    }),
            )
            .children(render_page_menu(self, window, cx))
            .children(render_more_menu(self, window, cx))
            .children(render_palette(self, window, cx))
            .children(render_export_dialog(self, window, cx))
            .children(render_settings_dialog(self, window, cx))
            .into_any_element()
    }
}

/// Ensures `AppWindow` compiles with a clean editor factory helper used by `app_ops.rs`.
pub(crate) fn install_editor_extensions(
    view: EditorView,
    cx: &mut Context<EditorView>,
) -> EditorView {
    let view = lotype_code::install(view, cx);
    let view = lotype_diagram::install(view, cx);
    lotype_math::install(view, cx)
}

/// Creates a fresh [`Editor`] wrapper for a loaded document.
pub(crate) fn make_editor(doc: lotype_core::Document) -> Editor {
    Editor::new(doc)
}
