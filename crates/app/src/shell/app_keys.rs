//! Global keyboard shortcuts and capture-phase modal/palette handling.

use gpui::{Context, Focusable, KeyDownEvent, Window, actions};

use super::InspectorTab;
use super::app_window::AppWindow;
use super::command_palette::matching_commands;

actions!(lotype, [Quit, MinimizeWindow, CloseWindow]);

impl AppWindow {
    /// Capture-phase handler so Escape, palette Arrow navigation, `⌘K`/`⌘⇧F`,
    /// and global `⌘B` sidebar toggle work even when an `Input` or `EditorView`
    /// holds focus.
    pub(crate) fn handle_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &event.keystroke.modifiers;
        let cmd = if cfg!(target_os = "macos") {
            mods.platform
        } else {
            mods.control
        };
        let key = event.keystroke.key.as_str();

        if self.show_welcome || self.workspace.is_none() {
            if key == "escape" && self.workspace.is_some() {
                self.show_welcome = false;
                self.restore_editor_focus(window, cx);
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }

        if key == "escape"
            && (self.palette.open
                || self.export_dialog.open
                || self.settings_dialog.open
                || self.vault_menu_open
                || self.more_menu_open
                || self.emoji_picker.open
                || self.page_menu.is_some()
                || self.renaming_page.is_some())
        {
            self.palette.open = false;
            self.export_dialog.open = false;
            self.settings_dialog.open = false;
            self.vault_menu_open = false;
            self.more_menu_open = false;
            self.emoji_picker.open = false;
            self.page_menu = None;
            if self.renaming_page.take().is_some() {
                self.syncing_inputs = true;
                self.rename_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                self.syncing_inputs = false;
            }
            self.restore_editor_focus(window, cx);
            cx.notify();
            cx.stop_propagation();
            return;
        }

        if self.palette.open && !cmd && !mods.alt {
            let total = self.palette.hits.len()
                + matching_commands(&self.palette.query, self.palette.search_only).len();
            if total > 0 && key == "down" {
                self.palette.highlighted = (self.palette.highlighted + 1) % total;
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if total > 0 && key == "up" {
                self.palette.highlighted = (self.palette.highlighted + total - 1) % total;
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }

        if !cmd {
            return;
        }

        let handled = match (key, mods.shift, mods.alt) {
            ("k", false, false) => {
                if self.palette.open && !self.palette.search_only {
                    self.close_palette(window, cx);
                } else {
                    self.open_palette(false, window, cx);
                }
                true
            }
            ("f", true, false) => {
                if self.palette.open && self.palette.search_only {
                    self.close_palette(window, cx);
                } else {
                    self.open_palette(true, window, cx);
                }
                true
            }
            ("b", false, false) => {
                self.sidebar_visible = !self.sidebar_visible;
                self.focus_mode = false;
                cx.notify();
                true
            }
            // GPUI on macOS may report `⌘⇧\` as shifted `|` without `mods.shift`.
            ("\\", true, false) | ("|", _, false) => {
                self.toggle_focus_mode(cx);
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    pub(crate) fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.show_welcome || self.workspace.is_none() {
            return;
        }
        let mods = &event.keystroke.modifiers;
        let cmd = if cfg!(target_os = "macos") {
            mods.platform
        } else {
            mods.control
        };
        if !cmd {
            return;
        }
        let key = event.keystroke.key.as_str();

        let handled = match (key, mods.shift, mods.alt) {
            ("b", false, true) => {
                self.inspector_visible = !self.inspector_visible;
                self.focus_mode = false;
                cx.notify();
                true
            }
            ("o", true, false) => {
                self.focus_inspector_tab(InspectorTab::Outline, cx);
                true
            }
            (";", false, false) => {
                self.focus_inspector_tab(InspectorTab::Properties, cx);
                true
            }
            ("l", false, true) => {
                self.focus_inspector_tab(InspectorTab::Backlinks, cx);
                true
            }
            ("j", false, false) => {
                self.focus_inspector_tab(InspectorTab::Ai, cx);
                true
            }
            ("n", false, false) => {
                self.create_new_page(None, "Untitled", window, cx);
                true
            }
            ("[", false, false) => {
                self.navigate_back(window, cx);
                true
            }
            ("]", false, false) => {
                self.navigate_forward(window, cx);
                true
            }
            ("e", true, false) => {
                self.export_dialog.show_format_picker = true;
                self.export_dialog.status = None;
                self.export_dialog.open = true;
                cx.notify();
                true
            }
            (",", false, false) => {
                self.open_settings(window, cx);
                true
            }
            (digit, false, false)
                if digit.len() == 1 && ('1'..='9').contains(&digit.chars().next().unwrap()) =>
            {
                let idx = (digit.as_bytes()[0] - b'1') as usize;
                if let Some(id) = self.open_tabs.get(idx).cloned() {
                    self.open_page(id, window, cx);
                }
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    /// Closes the active tab when one is open, or closes the window otherwise
    /// (matching standard tabbed macOS apps for `⌘W`).
    pub(crate) fn handle_close_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.show_welcome || self.workspace.is_none() {
            self.request_close_window(window, cx);
            return;
        }
        self.flush_dirty_now(cx);
        if let Some(id) = self.active_page_id.clone() {
            self.close_tab(id, window, cx);
        } else {
            self.request_close_window(window, cx);
        }
    }

    pub(crate) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette.open = false;
        self.restore_editor_focus(window, cx);
        cx.notify();
    }

    pub(crate) fn restore_editor_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.active_editor {
            editor.read(cx).focus_handle(cx).focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
    }
}
