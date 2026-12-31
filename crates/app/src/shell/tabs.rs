//! Top tab bar: open page tabs, traffic-light-safe expand sidebar trigger when
//! collapsed, editor undo/redo buttons, favorite, more-actions export popover,
//! focus mode, right inspector toggle, and save status indicator using Lucide SVGs.

use gpui::{
    AnyElement, Context, Focusable, MouseButton, SharedString, Window, deferred, div, prelude::*,
    px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};

use super::AppWindow;
use super::export_dialog::ExportFormat;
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
    let inspector_shown = view.inspector_visible && !view.focus_mode;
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

    let show_sidebar_tip = if cfg!(target_os = "macos") {
        "Show sidebar (⌘B)"
    } else {
        "Show sidebar (Ctrl+B)"
    };
    let fav_tip = if is_fav {
        "Remove from favorites"
    } else {
        "Add to favorites"
    };
    let focus_tip = if cfg!(target_os = "macos") {
        if view.focus_mode {
            "Exit focus mode (⌘⇧\\)"
        } else {
            "Focus mode (⌘⇧\\)"
        }
    } else if view.focus_mode {
        "Exit focus mode (Ctrl+Shift+\\)"
    } else {
        "Focus mode (Ctrl+Shift+\\)"
    };
    let inspector_tip = if cfg!(target_os = "macos") {
        if inspector_shown {
            "Hide inspector (⌘⌥B)"
        } else {
            "Show inspector (⌘⌥B)"
        }
    } else if inspector_shown {
        "Hide inspector (Ctrl+Alt+B)"
    } else {
        "Show inspector (Ctrl+Alt+B)"
    };

    let left_controls = h_flex()
        .gap_1()
        .items_center()
        .when(!sidebar_shown, |row| {
            row.child(
                Button::new("tb-sidebar-open")
                    .small()
                    .ghost()
                    .tooltip(show_sidebar_tip)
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
                .small()
                .ghost()
                .disabled(!can_undo)
                .opacity(if can_undo { 1.0 } else { 0.3 })
                .when(can_undo, |b| b.cursor_pointer())
                .tooltip(undo_tip)
                .icon(
                    icon(icons::UNDO)
                        .with_size(px(16.))
                        .text_color(if can_undo {
                            cx.theme().foreground
                        } else {
                            muted
                        }),
                )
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
                .small()
                .ghost()
                .disabled(!can_redo)
                .opacity(if can_redo { 1.0 } else { 0.3 })
                .when(can_redo, |b| b.cursor_pointer())
                .tooltip(redo_tip)
                .icon(
                    icon(icons::REDO)
                        .with_size(px(16.))
                        .text_color(if can_redo {
                            cx.theme().foreground
                        } else {
                            muted
                        }),
                )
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

    let show_collab_pill = active_id
        .as_ref()
        .is_some_and(|id| view.collab_link_for_page(id, cx).is_some())
        || view.collab.active.is_some()
        || view.collab.status != lotype_client::SyncStatus::Disconnected;
    let collab_dot = super::collab_panel::status_color(&view.collab.status, cx);
    let collab_text = super::collab_helpers::status_label(&view.collab.status);

    let right_controls = h_flex()
        .gap_1()
        .items_center()
        .when(show_collab_pill, |r| {
            r.child(
                h_flex()
                    .id("tb-collab-pill")
                    .px_2()
                    .py_0p5()
                    .gap_1p5()
                    .items_center()
                    .rounded_full()
                    .border_1()
                    .border_color(border)
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().list_hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open_collab_tab(cx);
                    }))
                    .child(div().size(px(7.)).rounded_full().bg(collab_dot))
                    .child(div().text_xs().text_color(muted).child(collab_text)),
            )
        })
        .child(
            div()
                .pr_2()
                .text_xs()
                .text_color(muted)
                .child(view.save_status_label.clone()),
        )
        .when(active_id.is_some(), |r| {
            let star = icon(icons::STAR).with_size(px(16.)).text_color(if is_fav {
                cx.theme().warning
            } else {
                muted
            });
            r.child(
                Button::new("tb-fav")
                    .small()
                    .ghost()
                    .tooltip(fav_tip)
                    .icon(star)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_active_favorite(cx);
                    })),
            )
            .child(
                Button::new("tb-more")
                    .small()
                    .ghost()
                    .tooltip("More actions")
                    .icon(icon(icons::ELLIPSIS).with_size(px(16.)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.more_menu_open = !this.more_menu_open;
                        cx.notify();
                    })),
            )
        })
        .child(
            Button::new("tb-focus")
                .small()
                .ghost()
                .tooltip(focus_tip)
                .icon(
                    icon(if view.focus_mode {
                        icons::MINIMIZE
                    } else {
                        icons::MAXIMIZE
                    })
                    .with_size(px(15.)),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_focus_mode(cx);
                })),
        )
        .child(
            Button::new("tb-inspector")
                .small()
                .ghost()
                .tooltip(inspector_tip)
                .icon(icon(icons::PANEL_RIGHT).with_size(px(16.)))
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.focus_mode {
                        this.focus_mode = false;
                        this.inspector_visible = true;
                    } else {
                        this.inspector_visible = !this.inspector_visible;
                    }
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

/// Renders the floating export actions popover triggered by the top bar ellipsis button.
pub fn render_more_menu(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> Option<AnyElement> {
    if !view.more_menu_open || view.active_page_id.is_none() {
        return None;
    }
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let right_offset = if view.inspector_visible && !view.focus_mode {
        px(view.inspector_width + 12.)
    } else {
        px(12.)
    };

    type ClickFn = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;
    let item = |id: &'static str,
                glyph: &'static [u8],
                tint: gpui::Hsla,
                label: &'static str,
                ext: &'static str,
                on_click: ClickFn| {
        h_flex()
            .id(id)
            .px_2p5()
            .py_1p5()
            .gap_2()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().list_hover))
            .on_click(on_click)
            .child(icon(glyph).with_size(px(15.)).text_color(tint))
            .child(div().flex_1().min_w_0().text_sm().child(label))
            .child(div().text_xs().text_color(muted).child(ext))
    };

    let pdf_tint = cx.theme().danger;
    let docx_tint = cx.theme().primary;
    let menu = v_flex()
        .w(px(224.))
        .p_1()
        .gap_0p5()
        .rounded_lg()
        .border_1()
        .border_color(border)
        .bg(cx.theme().popover)
        .shadow_md()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(item(
            "more-exp-pdf",
            icons::PRINTER,
            pdf_tint,
            "Export to PDF",
            ".pdf",
            Box::new(cx.listener(|this, _, _, cx| {
                this.more_menu_open = false;
                this.export_dialog.format = ExportFormat::Pdf;
                this.export_dialog.show_format_picker = false;
                this.export_dialog.status = None;
                this.export_dialog.open = true;
                cx.notify();
            })),
        ))
        .child(item(
            "more-exp-docx",
            icons::FILE_TEXT,
            docx_tint,
            "Export to DOCX",
            ".docx",
            Box::new(cx.listener(|this, _, _, cx| {
                this.more_menu_open = false;
                this.export_dialog.format = ExportFormat::Docx;
                this.export_dialog.show_format_picker = false;
                this.export_dialog.status = None;
                this.export_dialog.open = true;
                cx.notify();
            })),
        ))
        .child(item(
            "more-exp-md",
            icons::FILE_CODE,
            muted,
            "Export to Markdown",
            ".md",
            Box::new(cx.listener(|this, _, window, cx| {
                this.more_menu_open = false;
                this.export_active_markdown(window, cx);
                cx.notify();
            })),
        ));

    Some(
        div()
            .id("more-menu-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.more_menu_open = false;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(
                deferred(
                    div()
                        .absolute()
                        .top(px(42.))
                        .right(right_offset)
                        .child(menu),
                )
                .with_priority(2),
            )
            .into_any_element(),
    )
}
