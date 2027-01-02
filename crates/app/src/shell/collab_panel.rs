//! Right Inspector `Collab` tab rendering Share/Connect, Join Shared Page,
//! connection status, error messages, and active collaborators.

use gpui::{AnyElement, Context, div, prelude::*, px, rgb};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use lotype_client::SyncStatus;

use super::AppWindow;
use super::collab_helpers::{status_detail, status_label};

/// Returns the accent color for a [`SyncStatus`] dot.
pub(crate) fn status_color(status: &SyncStatus, cx: &Context<AppWindow>) -> gpui::Hsla {
    match status {
        SyncStatus::Connected => cx.theme().green,
        SyncStatus::Connecting | SyncStatus::Reconnecting { .. } => cx.theme().warning,
        SyncStatus::Unauthorized | SyncStatus::UpgradeRequired | SyncStatus::PolicyClosed => {
            cx.theme().danger
        }
        SyncStatus::Disconnected => cx.theme().muted_foreground,
        _ => cx.theme().muted_foreground,
    }
}

/// Renders the `Collab` inspector panel body.
pub fn render_collab_panel(view: &AppWindow, cx: &mut Context<AppWindow>) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let danger = cx.theme().danger;
    let status = view.collab.status.clone();
    let dot_color = status_color(&status, cx);
    let label = status_label(&status);
    let is_active = view.collab.active.is_some();
    let has_link = view
        .active_page_id
        .as_ref()
        .is_some_and(|id| view.collab_link_for_page(id, cx).is_some());
    let join_mode = view.collab.join_mode;
    let error = view
        .collab
        .last_error
        .clone()
        .or_else(|| status_detail(&status).map(str::to_owned));

    let mode_toggle = h_flex()
        .gap_1()
        .child({
            let btn = Button::new("collab-mode-page")
                .xsmall()
                .label("This page")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.collab.join_mode = false;
                    this.collab.last_error = None;
                    cx.notify();
                }));
            if !join_mode {
                btn.outline()
            } else {
                btn.ghost()
            }
        })
        .child({
            let btn = Button::new("collab-mode-join")
                .xsmall()
                .label("Join shared page")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_join_collab_panel(window, cx);
                }));
            if join_mode {
                btn.outline()
            } else {
                btn.ghost()
            }
        });

    let status_row = h_flex()
        .items_center()
        .justify_between()
        .px_2p5()
        .py_1p5()
        .rounded_md()
        .border_1()
        .border_color(border)
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().size(px(8.)).rounded_full().bg(dot_color))
                .child(div().text_xs().font_semibold().child(label)),
        )
        .when_some(view.collab.active.as_ref(), |row, active| {
            row.child(
                div()
                    .size(px(10.))
                    .rounded_full()
                    .bg(rgb(active.color))
                    .border_1()
                    .border_color(border),
            )
        });

    let auto_btn = Button::new("collab-auto-connect")
        .xsmall()
        .label(if view.collab.auto_connect {
            "Auto-connect: On"
        } else {
            "Auto-connect: Off"
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_collab_auto_connect(cx);
        }));
    let auto_btn = if view.collab.auto_connect {
        auto_btn.outline()
    } else {
        auto_btn.ghost()
    };

    let primary_label = if join_mode {
        "Join & Pull"
    } else if is_active {
        "Reconnect"
    } else {
        "Connect"
    };

    let actions = h_flex()
        .gap_1p5()
        .flex_wrap()
        .child(
            Button::new("collab-connect")
                .small()
                .primary()
                .label(primary_label)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.connect_active_collab(window, cx);
                })),
        )
        .when(is_active, |row| {
            row.child(
                Button::new("collab-disconnect")
                    .small()
                    .outline()
                    .label("Disconnect")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.disconnect_collab(cx);
                    })),
            )
        })
        .when(has_link && !join_mode, |row| {
            row.child(
                Button::new("collab-unlink")
                    .small()
                    .ghost()
                    .label("Unlink")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.unlink_active_collab(window, cx);
                    })),
            )
        });

    let mut body = v_flex()
        .id("collab-scroll")
        .size_full()
        .overflow_y_scroll()
        .p_3()
        .gap_3()
        .child(mode_toggle)
        .child(status_row)
        .child(field("Display name", &view.collab.name_input, muted))
        .child(field("Relay URL", &view.collab.url_input, muted))
        .child(field("Document ID", &view.collab.doc_id_input, muted))
        .child(field("Bearer token", &view.collab.token_input, muted))
        .child(auto_btn)
        .child(actions);

    if let Some(err) = error {
        body = body.child(
            div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(danger.opacity(0.4))
                .bg(danger.opacity(0.08))
                .text_xs()
                .text_color(danger)
                .child(err),
        );
    }

    let peers = &view.collab.peer_names;
    let mut peer_section = v_flex()
        .gap_1p5()
        .pt_2()
        .border_t_1()
        .border_color(border)
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(format!("Collaborators ({})", peers.len())),
        );
    if peers.is_empty() {
        peer_section = peer_section.child(
            div()
                .text_xs()
                .text_color(muted)
                .child("No other peers currently in this page."),
        );
    } else {
        for (name, color) in peers {
            peer_section = peer_section.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().size(px(8.)).rounded_full().bg(rgb(*color)))
                    .child(div().text_xs().truncate().child(name.clone())),
            );
        }
    }

    body.child(peer_section).into_any_element()
}

fn field(
    label: &'static str,
    input: &gpui::Entity<gpui_component::input::InputState>,
    muted: gpui::Hsla,
) -> gpui::Div {
    v_flex()
        .gap_1()
        .child(div().text_xs().text_color(muted).child(label))
        .child(Input::new(input).small())
}
