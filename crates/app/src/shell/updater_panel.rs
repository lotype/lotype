//! UI rendering for the Settings `Updates` section and the sidebar footer update pill.

use gpui::{AnyElement, Context, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};

use super::AppWindow;
use super::updater::UpdateStatus;
use crate::prefs::UpdateChannel;
use crate::updater::{RELEASES_PAGE_URL, format_mb};

/// Compact clickable update pill rendered next to Settings in the sidebar footer
/// only when an actionable update is available, downloading, or ready to restart.
pub fn render_update_pill(view: &AppWindow, cx: &mut Context<AppWindow>) -> Option<AnyElement> {
    let skipped = view.prefs.skipped_update_version.as_deref();
    let release = view.updater.visible_release(skipped)?;
    let (label, accent) = match &view.updater.status {
        UpdateStatus::ReadyToRestart(_) => ("Restart".to_owned(), cx.theme().green),
        UpdateStatus::Downloading {
            downloaded, total, ..
        } => {
            let text = match total {
                Some(t) if *t > 0 => format!(
                    "↓ {}%",
                    ((*downloaded as f64 / *t as f64) * 100.0).min(100.0) as u8
                ),
                _ => "↓ …".to_owned(),
            };
            (text, cx.theme().primary)
        }
        UpdateStatus::Installing(_) => ("Installing…".to_owned(), cx.theme().primary),
        _ => (format!("↑ {}", release.tag), cx.theme().primary),
    };
    Some(
        div()
            .id("sb-update-pill")
            .px_1p5()
            .py_0p5()
            .rounded_full()
            .border_1()
            .border_color(accent.opacity(0.45))
            .bg(accent.opacity(0.12))
            .text_xs()
            .text_color(accent)
            .font_medium()
            .cursor_pointer()
            .hover(|s| s.bg(accent.opacity(0.2)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.vault_menu_open = false;
                this.open_updates_settings(window, cx);
            }))
            .child(label)
            .into_any_element(),
    )
}

/// Renders the `UPDATES` section inside the Settings dialog.
pub fn render_updates_section(view: &AppWindow, cx: &mut Context<AppWindow>) -> AnyElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let danger = cx.theme().danger;
    let primary = cx.theme().primary;
    let current = env!("CARGO_PKG_VERSION");
    let channel = view.prefs.update_channel;
    let auto_check = view.prefs.auto_check_updates;
    let status = view.updater.status.clone();

    let channel_row = h_flex().gap_1().children(
        [UpdateChannel::Alpha, UpdateChannel::Stable]
            .into_iter()
            .map(|ch| {
                let btn = Button::new(("set-upd-ch", ch as usize))
                    .xsmall()
                    .label(ch.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_update_channel(ch, cx);
                    }));
                if ch == channel {
                    btn.outline()
                } else {
                    btn.ghost()
                }
            }),
    );

    let auto_btn = Button::new("set-upd-auto")
        .xsmall()
        .label(if auto_check {
            "Auto-check: On"
        } else {
            "Auto-check: Off"
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.toggle_auto_check_updates(cx);
        }));
    let auto_btn = if auto_check {
        auto_btn.outline()
    } else {
        auto_btn.ghost()
    };

    let controls = h_flex()
        .items_center()
        .justify_between()
        .gap_2()
        .flex_wrap()
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(channel_row)
                .child(auto_btn),
        )
        .child(
            Button::new("set-upd-check")
                .xsmall()
                .ghost()
                .label("Check now")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.check_for_updates(true, cx);
                })),
        );

    let mut card = v_flex()
        .p_2p5()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(border)
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .text_xs()
                .child(
                    div()
                        .text_color(muted)
                        .child(format!("Current version: v{current}")),
                )
                .child(status_badge(&status, muted)),
        )
        .child(controls);

    match status {
        UpdateStatus::Available(info) => {
            let notes_url = info.url.clone();
            let skipped = view.prefs.skipped_update_version.as_deref() == Some(info.tag.as_str());
            card = card.child(
                v_flex()
                    .gap_1p5()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .child(format!("v{current} → {}", info.tag)),
                    )
                    .when(!info.summary.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(info.summary.clone()),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_1p5()
                            .flex_wrap()
                            .child(
                                Button::new("set-upd-install")
                                    .small()
                                    .primary()
                                    .label("Download & Install")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.download_and_install_update(cx);
                                    })),
                            )
                            .when(!skipped, |row| {
                                row.child(
                                    Button::new("set-upd-skip")
                                        .small()
                                        .ghost()
                                        .label("Skip this version")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.skip_available_update(cx);
                                        })),
                                )
                            })
                            .child(
                                Button::new("set-upd-notes")
                                    .small()
                                    .ghost()
                                    .label("View full notes")
                                    .on_click(move |_, _, cx| cx.open_url(&notes_url)),
                            ),
                    ),
            );
        }
        UpdateStatus::Downloading {
            release,
            downloaded,
            total,
        } => {
            let ratio = match total {
                Some(t) if t > 0 => (downloaded as f32 / t as f32).clamp(0.0, 1.0),
                _ => 0.0,
            };
            let label = match total {
                Some(t) if t > 0 => format!(
                    "Downloading {} — {} / {} ({}%)",
                    release.tag,
                    format_mb(downloaded),
                    format_mb(t),
                    (ratio * 100.0) as u8
                ),
                _ => format!("Downloading {} — {}", release.tag, format_mb(downloaded)),
            };
            card = card.child(
                v_flex()
                    .gap_1p5()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(border)
                    .child(div().text_xs().text_color(muted).child(label))
                    .child(
                        div()
                            .w_full()
                            .h(px(6.))
                            .rounded_full()
                            .bg(border)
                            .overflow_hidden()
                            .child(div().h_full().w(gpui::relative(ratio)).bg(primary)),
                    )
                    .child(
                        Button::new("set-upd-cancel")
                            .xsmall()
                            .outline()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_update_download(cx);
                            })),
                    ),
            );
        }
        UpdateStatus::Installing(release) => {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("Verifying SHA-256 and installing {}…", release.tag)),
            );
        }
        UpdateStatus::ReadyToRestart(release) => {
            card = card.child(
                h_flex()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(border)
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .child(format!("{} installed. Restart to finish.", release.tag)),
                    )
                    .child(
                        Button::new("set-upd-restart")
                            .small()
                            .primary()
                            .label("Restart to Update")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.restart_to_update(cx);
                            })),
                    ),
            );
        }
        UpdateStatus::Blocked { release, reason } => {
            let url = release.url.clone();
            card = card.child(
                v_flex()
                    .gap_1p5()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(border)
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .child(format!("Update available: {}", release.tag)),
                    )
                    .child(div().text_xs().text_color(muted).child(reason))
                    .child(
                        h_flex()
                            .gap_1p5()
                            .child(
                                Button::new("set-upd-open-rel")
                                    .small()
                                    .outline()
                                    .label("Open Releases")
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            )
                            .child(
                                Button::new("set-upd-skip-blocked")
                                    .small()
                                    .ghost()
                                    .label("Skip this version")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.skip_available_update(cx);
                                    })),
                            ),
                    ),
            );
        }
        UpdateStatus::Failed(err) => {
            card = card.child(
                v_flex()
                    .gap_1p5()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(danger.opacity(0.4))
                    .bg(danger.opacity(0.08))
                    .child(div().text_xs().text_color(danger).child(err))
                    .child(
                        Button::new("set-upd-open-err")
                            .xsmall()
                            .outline()
                            .label("Open Releases")
                            .on_click(|_, _, cx| cx.open_url(RELEASES_PAGE_URL)),
                    ),
            );
        }
        _ => {}
    }

    v_flex()
        .gap_2()
        .child(div().text_xs().text_color(muted).child("UPDATES"))
        .child(card)
        .into_any_element()
}

fn status_badge(status: &UpdateStatus, muted: gpui::Hsla) -> gpui::Div {
    let text = match status {
        UpdateStatus::Idle => "",
        UpdateStatus::Checking => "Checking…",
        UpdateStatus::UpToDate => "Up to date",
        UpdateStatus::NoStableRelease => "No stable release yet",
        UpdateStatus::Available(_) => "Update available",
        UpdateStatus::Downloading { .. } => "Downloading",
        UpdateStatus::Installing(_) => "Installing",
        UpdateStatus::ReadyToRestart(_) => "Ready to restart",
        UpdateStatus::Blocked { .. } => "Manual update",
        UpdateStatus::Failed(_) => "Check failed",
    };
    div().text_color(muted).child(text)
}
