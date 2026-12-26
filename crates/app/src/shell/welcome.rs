//! First-run welcome screen & recent workspace picker.

use std::path::PathBuf;

use gpui::{Context, IntoElement, MouseButton, SharedString, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};

use super::AppWindow;
use crate::icons::{self, icon};

/// Renders the workspace launcher shown when no workspace is open yet.
pub fn render_welcome(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> impl IntoElement {
    let fg = cx.theme().foreground;
    let muted = cx.theme().muted_foreground;
    let danger = cx.theme().danger;
    let border = cx.theme().border;
    let card_bg = cx.theme().sidebar;
    let recent: Vec<PathBuf> = view.prefs.recent_workspaces.clone();
    let error = view.welcome_error.clone();

    let mut recent_list = v_flex().gap_1().w_full();
    for (idx, path) in recent.iter().enumerate() {
        let name = {
            let raw = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Workspace");
            raw.strip_suffix(".lotypews").unwrap_or(raw).to_owned()
        };
        let display = path.to_string_lossy().to_string();
        let target = path.clone();
        let remove_target = path.clone();
        let click = cx.listener(move |this, _: &gpui::ClickEvent, window, cx| {
            this.open_workspace_path(target.clone(), false, window, cx);
        });
        recent_list = recent_list.child(
            h_flex()
                .id(SharedString::from(format!("recent-ws-{idx}")))
                .px_3()
                .py_2()
                .gap_2()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(border)
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(click)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().text_color(fg).truncate().child(name))
                        .child(div().text_xs().text_color(muted).truncate().child(display)),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("recent-ws-rm-{idx}")))
                        .p_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(|s| s.bg(cx.theme().muted))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.prefs.remove_workspace(&remove_target);
                            let _ = this.prefs.save();
                            cx.notify();
                        }))
                        .child(icon(icons::X).xsmall().text_color(muted)),
                ),
        );
    }

    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .bg(cx.theme().background)
        .p_8()
        .child(
            v_flex()
                .w(px(460.))
                .gap_5()
                .p_6()
                .rounded_lg()
                .border_1()
                .border_color(border)
                .bg(card_bg)
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_2xl().font_bold().text_color(fg).child("Lotype"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child("A native block-based notes app built on Loro CRDT and GPUI — no browser, no WebView."),
                        ),
                )
                .children(error.map(|msg| {
                    div()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .border_1()
                        .border_color(danger.opacity(0.4))
                        .bg(danger.opacity(0.08))
                        .text_xs()
                        .text_color(danger)
                        .child(msg)
                }))
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            Button::new("create-welcome-ws")
                                .primary()
                                .label("New Workspace")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_create_workspace(window, cx);
                                })),
                        )
                        .child(
                            Button::new("open-existing-ws")
                                .label("Open Workspace")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.prompt_open_workspace(window, cx);
                                })),
                        )
                        .when(view.workspace.is_some(), |row| {
                            row.child(
                                Button::new("cancel-welcome-ws")
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_welcome = false;
                                        this.restore_editor_focus(window, cx);
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .when(!recent.is_empty(), |col| {
                    col.child(
                        v_flex()
                            .gap_2()
                            .pt_2()
                            .border_t_1()
                            .border_color(border)
                            .child(div().text_xs().text_color(muted).child("RECENT WORKSPACES"))
                            .child(recent_list),
                    )
                }),
        )
}
