//! Collapsible Trash sidebar section with multi-select checkboxes and a single
//! shared actions bar for Restore and Delete Permanently.

use gpui::{AnyElement, Context, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use lotype_workspace::{PageId, PageMeta};

use super::AppWindow;
use crate::icons::{self, icon};

/// Renders the Trash section inside the left sidebar.
pub fn render_trash_section(
    view: &AppWindow,
    trash: Vec<PageMeta>,
    cx: &mut Context<AppWindow>,
) -> AnyElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let primary = cx.theme().primary;
    let trash_open = view.trash_expanded;

    let mut col = v_flex().gap_1().child(
        h_flex()
            .id("trash-toggle")
            .px_2()
            .py_1()
            .gap_1p5()
            .items_center()
            .cursor_pointer()
            .rounded_md()
            .hover(|s| s.bg(cx.theme().list_hover))
            .on_click(cx.listener(|this, _, _, cx| {
                this.trash_expanded = !this.trash_expanded;
                cx.notify();
            }))
            .child(
                icon(if trash_open {
                    icons::CHEVRON_DOWN
                } else {
                    icons::CHEVRON_RIGHT
                })
                .xsmall()
                .text_color(muted),
            )
            .child(icon(icons::TRASH).xsmall().text_color(muted))
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(muted)
                    .child(format!("TRASH ({})", trash.len())),
            ),
    );

    if !trash_open {
        return col.into_any_element();
    }

    if trash.is_empty() {
        return col
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(muted)
                    .child("Trash is empty."),
            )
            .into_any_element();
    }

    let all_ids: Vec<PageId> = trash.iter().map(|m| m.id.clone()).collect();
    let selected_ids: Vec<PageId> = all_ids
        .iter()
        .filter(|id| view.selected_trash.contains(*id))
        .cloned()
        .collect();
    let all_selected = !all_ids.is_empty() && selected_ids.len() == all_ids.len();
    let has_selection = !selected_ids.is_empty();

    // Selection summary + Select All toggle
    let toggle_all_ids = all_ids.clone();
    col = col.child(
        h_flex()
            .px_2()
            .py_0p5()
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .id("trash-select-all")
                    .gap_1p5()
                    .items_center()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if all_selected {
                            this.selected_trash.clear();
                        } else {
                            this.selected_trash.extend(toggle_all_ids.iter().cloned());
                        }
                        cx.notify();
                    }))
                    .child(checkbox(all_selected, border, primary, cx))
                    .child(div().text_xs().text_color(muted).child(if has_selection {
                        format!("{} selected", selected_ids.len())
                    } else {
                        "Select all".to_owned()
                    })),
            ),
    );

    // Single shared action bar when at least one item is selected
    if has_selection {
        let restore_ids = selected_ids.clone();
        let delete_ids = selected_ids.clone();
        col = col.child(
            h_flex()
                .mx_1()
                .px_1p5()
                .py_1()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(cx.theme().background.opacity(0.6))
                .items_center()
                .child(
                    Button::new("trash-action-restore")
                        .xsmall()
                        .ghost()
                        .icon(icon(icons::UNDO))
                        .label("Restore")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.restore_pages(restore_ids.clone(), cx);
                        })),
                )
                .child(
                    Button::new("trash-action-delete")
                        .xsmall()
                        .danger()
                        .icon(icon(icons::TRASH))
                        .label("Delete")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.delete_pages_permanently(delete_ids.clone(), window, cx);
                        })),
                ),
        );
    }

    for meta in trash {
        let id = meta.id.clone();
        let checked = view.selected_trash.contains(&id);
        let title = if meta.title.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            meta.title.clone()
        };
        let row_id = id.clone();
        col = col.child(
            h_flex()
                .id(SharedString::from(format!("trash-row-{}", id.as_str())))
                .px_2()
                .py_1()
                .rounded_md()
                .gap_2()
                .items_center()
                .cursor_pointer()
                .bg(if checked {
                    cx.theme().list_active
                } else {
                    gpui::transparent_black()
                })
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.selected_trash.remove(&row_id) {
                        this.selected_trash.insert(row_id.clone());
                    }
                    cx.notify();
                }))
                .child(checkbox(checked, border, primary, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(if checked {
                            cx.theme().foreground
                        } else {
                            muted
                        })
                        .truncate()
                        .child(title),
                ),
        );
    }

    col.into_any_element()
}

fn checkbox(
    checked: bool,
    border: gpui::Hsla,
    primary: gpui::Hsla,
    cx: &Context<AppWindow>,
) -> AnyElement {
    div()
        .size(px(14.))
        .flex_none()
        .rounded_sm()
        .border_1()
        .border_color(if checked { primary } else { border })
        .bg(if checked {
            primary
        } else {
            gpui::transparent_black()
        })
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |box_el| {
            box_el.child(
                icon(icons::CHECK)
                    .xsmall()
                    .text_color(cx.theme().primary_foreground),
            )
        })
        .into_any_element()
}
