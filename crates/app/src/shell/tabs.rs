//! Top tab bar: open page tabs, traffic-light-safe expand sidebar trigger when
//! collapsed, editor undo/redo buttons, favorite, export, focus mode, right
//! inspector toggle, and save status indicator using embedded Lucide SVG icons.

use gpui::{
    AnyElement, Context, Focusable, MouseButton, SharedString, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Disableable, Sizable, h_flex};

use super::AppWindow;
use crate::icons::{self, icon};
use crate::platform;

/// Renders the integrated top tab/action bar above the editor canvas.
pub fn render_tab_bar(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> AnyElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let active_id = view.active_page_id.clone();
    let is_fav = view.active_page_meta().is_some_and(|m| m.favorite);
    let sidebar_shown = view.sidebar_visible && !view.focus_mode;
    let (can_undo, can_redo) = match &view.active_editor {
        Some(editor) => {
            let ed = editor.read(cx);
            (ed.can_undo(), ed.can_redo())
        }
        None => (false, false),
    };
    let undo_tip = if cfg!(target_os = "macos") {
        "Undo (⌘Z)"
    } else {
        "Undo (Ctrl+Z)"
    };
    let redo_tip = if cfg!(target_os = "macos") {
        "Redo (⌘⇧Z)"
    } else {
        "Redo (Ctrl+Shift+Z)"
    };

    let mut tabs_row = h_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .overflow_x_hidden()
        .items_center();
    for page_id in &view.open_tabs {
        let is_active = active_id.as_ref() == Some(page_id);
        let title = view
            .page_meta(page_id)
            .map(|m| {
                let t = if m.title.trim().is_empty() {
                    "Untitled"
                } else {
                    m.title.as_str()
                };
                match &m.icon {
                    Some(icon_str) if !icon_str.is_empty() => format!("{icon_str} {t}"),
                    _ => t.to_owned(),
                }
            })
            .unwrap_or_else(|| "Untitled".to_owned());
        let open_id = page_id.clone();
        let close_id = page_id.clone();

        tabs_row = tabs_row.child(
            h_flex()
                .id(SharedString::from(format!("tab-{}", page_id.as_str())))
                .h(px(28.))
                .max_w(px(190.))
                .px_2()
                .gap_1p5()
                .rounded_md()
                .items_center()
                .cursor_pointer()
                .bg(if is_active {
                    cx.theme().background
                } else {
                    gpui::transparent_black()
                })
                .border_1()
                .border_color(if is_active {
                    border
                } else {
                    gpui::transparent_black()
                })
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_page(open_id.clone(), window, cx);
                }))
                .child(div().text_xs().truncate().child(title))
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "tab-close-{}",
                            close_id.as_str()
                        )))
                        .p_0p5()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(cx.theme().muted))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close_tab(close_id.clone(), window, cx);
                        }))
                        .child(icon(icons::X).xsmall().text_color(muted)),
                ),
        );
    }

    let left_controls = h_flex()
        .gap_1()
        .items_center()
        .when(!sidebar_shown, |row| {
            row.child(
                Button::new("tb-sidebar-open")
                    .small()
                    .ghost()
                    .icon(icon(icons::PANEL_LEFT_OPEN).with_size(px(16.)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_visible = true;
                        this.focus_mode = false;
                        cx.notify();
                    })),
            )
        })
        .child(
            Button::new("tb-undo")
                .xsmall()
                .ghost()
                .disabled(!can_undo)
                .opacity(if can_undo { 1.0 } else { 0.3 })
                .when(can_undo, |b| b.cursor_pointer())
                .tooltip(undo_tip)
                .icon(icon(icons::UNDO).text_color(if can_undo {
                    cx.theme().foreground
                } else {
                    muted
                }))
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(editor) = this.active_editor.clone() {
                        let changed = editor.update(cx, |ed, cx| ed.undo(cx));
                        if changed {
                            editor.read(cx).focus_handle(cx).focus(window, cx);
                        }
                        cx.notify();
                    }
                })),
        )
        .child(
            Button::new("tb-redo")
                .xsmall()
                .ghost()
                .disabled(!can_redo)
                .opacity(if can_redo { 1.0 } else { 0.3 })
                .when(can_redo, |b| b.cursor_pointer())
                .tooltip(redo_tip)
                .icon(icon(icons::REDO).text_color(if can_redo {
                    cx.theme().foreground
                } else {
                    muted
                }))
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(editor) = this.active_editor.clone() {
                        let changed = editor.update(cx, |ed, cx| ed.redo(cx));
                        if changed {
                            editor.read(cx).focus_handle(cx).focus(window, cx);
                        }
                        cx.notify();
                    }
                })),
        );

    let right_controls = h_flex()
        .gap_1()
        .items_center()
        .child(
            div()
                .pr_2()
                .text_xs()
                .text_color(muted)
                .child(view.save_status_label.clone()),
        )
        .when(active_id.is_some(), |r| {
            let star =
                icon(icons::STAR).text_color(if is_fav { cx.theme().warning } else { muted });
            r.child(
                Button::new("tb-fav")
                    .xsmall()
                    .ghost()
                    .icon(star)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_active_favorite(cx);
                    })),
            )
            .child(
                Button::new("tb-export")
                    .xsmall()
                    .ghost()
                    .icon(icon(icons::DOWNLOAD))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.export_dialog.status = None;
                        this.export_dialog.open = true;
                        cx.notify();
                    })),
            )
        })
        .child(
            Button::new("tb-focus")
                .xsmall()
                .ghost()
                .icon(icon(if view.focus_mode {
                    icons::MINIMIZE
                } else {
                    icons::MAXIMIZE
                }))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_focus_mode(cx);
                })),
        )
        .child(
            Button::new("tb-inspector")
                .xsmall()
                .ghost()
                .icon(icon(icons::PANEL_RIGHT))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inspector_visible = !this.inspector_visible;
                    cx.notify();
                })),
        );

    // Reserve space for native macOS traffic lights when the sidebar is collapsed.
    let left_pad = if sidebar_shown {
        px(8.)
    } else {
        px(platform::traffic_light_inset())
    };

    h_flex()
        .w_full()
        .h(px(40.))
        .flex_none()
        .pl(left_pad)
        .pr_2()
        .gap_2()
        .items_center()
        .border_b_1()
        .border_color(border)
        .bg(cx.theme().title_bar)
        .child(left_controls)
        .child(tabs_row)
        .child(right_controls)
        .into_any_element()
}
