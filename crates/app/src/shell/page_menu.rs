//! Right-click context menu popover for sidebar page tree items:
//! Rename (inline in sidebar) and Delete (move to Trash).

use gpui::{
    Anchor, AnyElement, Context, MouseButton, Pixels, Point, Window, anchored, deferred, div,
    prelude::*, px,
};
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};
use lotype_workspace::PageId;

use super::AppWindow;
use crate::icons::{self, icon};

/// Active right-click menu state for a page row in the sidebar tree.
#[derive(Debug, Clone)]
pub struct PageMenuState {
    /// Target page identifier.
    pub page_id: PageId,
    /// Window-space cursor position where the menu opens.
    pub position: Point<Pixels>,
}

/// Renders the floating page context menu popover when open.
pub fn render_page_menu(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> Option<AnyElement> {
    let state = view.page_menu.clone()?;
    let border = cx.theme().border;
    let danger = cx.theme().danger;
    let muted = cx.theme().muted_foreground;
    let rename_id = state.page_id.clone();
    let delete_id = state.page_id.clone();

    let menu = v_flex()
        .w(px(176.))
        .p_1()
        .gap_0p5()
        .rounded_lg()
        .border_1()
        .border_color(border)
        .bg(cx.theme().popover)
        .shadow_md()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .id("pm-rename")
                .px_2p5()
                .py_1p5()
                .gap_2()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.page_menu = None;
                    this.begin_rename_page(rename_id.clone(), window, cx);
                }))
                .child(icon(icons::PENCIL).xsmall().text_color(muted))
                .child(div().text_sm().child("Rename")),
        )
        .child(div().my_1().h(px(1.)).w_full().bg(border))
        .child(
            h_flex()
                .id("pm-delete")
                .px_2p5()
                .py_1p5()
                .gap_2()
                .items_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.page_menu = None;
                    this.trash_page(delete_id.clone(), window, cx);
                }))
                .child(icon(icons::TRASH).xsmall().text_color(danger))
                .child(div().text_sm().text_color(danger).child("Delete")),
        );

    let placed = anchored()
        .anchor(Anchor::TopLeft)
        .position(state.position)
        .snap_to_window_with_margin(px(8.))
        .child(menu);

    Some(
        div()
            .id("page-menu-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.page_menu = None;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.page_menu = None;
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(deferred(placed).with_priority(2))
            .into_any_element(),
    )
}
