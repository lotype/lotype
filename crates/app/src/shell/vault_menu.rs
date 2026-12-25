//! Floating Vault Switcher popover anchored above the sidebar footer.

use gpui::{AnyElement, Context, MouseButton, SharedString, div, prelude::*, px};
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};

use super::AppWindow;
use crate::icons::{self, icon};

/// Renders the Vault Switcher menu showing the active vault (checked),
/// recent vaults, Open Vault, and Close Vault (destructive).
pub fn render_vault_menu(
    view: &AppWindow,
    current_name: &str,
    cx: &mut Context<AppWindow>,
) -> AnyElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let danger = cx.theme().danger;
    let link_blue = cx.theme().link;
    let current_root = view.workspace_root.clone();

    let mut menu = v_flex()
        .w_full()
        .p_1()
        .gap_0p5()
        .rounded_lg()
        .border_1()
        .border_color(border)
        .bg(cx.theme().popover)
        .shadow_md()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    menu = menu.child(
        h_flex()
            .id("vault-current")
            .px_2p5()
            .py_1p5()
            .gap_2p5()
            .items_center()
            .rounded_md()
            .bg(cx.theme().list_hover.opacity(0.6))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.vault_menu_open = false;
                cx.notify();
            }))
            .child(icon(icons::CHECK).xsmall().text_color(link_blue))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .truncate()
                    .child(current_name.to_owned()),
            ),
    );

    for (idx, path) in view
        .prefs
        .recent_workspaces
        .iter()
        .filter(|p| current_root.as_ref() != Some(*p))
        .take(4)
        .enumerate()
    {
        let name = {
            let raw = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Workspace");
            raw.strip_suffix(".lotypews").unwrap_or(raw).to_owned()
        };
        let target = path.clone();
        menu = menu.child(
            h_flex()
                .id(SharedString::from(format!("vault-recent-{idx}")))
                .px_2p5()
                .py_1p5()
                .gap_2p5()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.vault_menu_open = false;
                    this.open_workspace_path(target.clone(), false, window, cx);
                }))
                .child(div().w(px(14.)))
                .child(div().flex_1().min_w_0().text_sm().truncate().child(name)),
        );
    }

    menu = menu
        .child(div().my_1().h(px(1.)).w_full().bg(border))
        .child(
            h_flex()
                .id("vault-import-md-action")
                .px_2p5()
                .py_1p5()
                .gap_2p5()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.vault_menu_open = false;
                    this.prompt_import_markdown(window, cx);
                }))
                .child(icon(icons::FILE_TEXT).xsmall().text_color(muted))
                .child(div().text_sm().text_color(muted).child("Import Markdown…")),
        )
        .child(
            h_flex()
                .id("vault-open-action")
                .px_2p5()
                .py_1p5()
                .gap_2p5()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.vault_menu_open = false;
                    this.prompt_open_workspace(window, cx);
                }))
                .child(icon(icons::FOLDER_OPEN).xsmall().text_color(muted))
                .child(div().text_sm().text_color(muted).child("Open Workspace")),
        )
        .child(
            h_flex()
                .id("vault-close-action")
                .px_2p5()
                .py_1p5()
                .gap_2p5()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_vault(cx);
                }))
                .child(icon(icons::X).xsmall().text_color(danger))
                .child(div().text_sm().text_color(danger).child("Close Workspace")),
        );

    div()
        .absolute()
        .left(px(8.))
        .right(px(8.))
        .bottom(px(46.))
        .child(menu)
        .into_any_element()
}
