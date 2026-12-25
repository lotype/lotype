//! Left workspace sidebar: traffic-light top row with collapse/new-page Lucide
//! icons, roomy full-width search bar, Favorites, drag-and-drop Page Tree, Trash,
//! and bottom Vault Switcher footer matching `[Image #1]` inline with Settings.

use gpui::{
    AnyElement, Context, MouseButton, MouseDownEvent, Render, SharedString, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use lotype_workspace::{PageId, TreeNode};

use super::AppWindow;
use super::page_menu::PageMenuState;
use super::trash_section::render_trash_section;
use super::vault_menu::render_vault_menu;
use crate::icons::{self, icon};
use crate::platform;

/// Drag payload representing a page being reordered or reparented in the sidebar.
#[derive(Clone)]
pub struct DraggedPage {
    pub id: PageId,
    pub title: String,
}

impl Render for DraggedPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(cx.theme().popover)
            .border_1()
            .border_color(cx.theme().border)
            .text_sm()
            .child(self.title.clone())
    }
}

/// Renders the collapsible left sidebar when not hidden by Focus Mode.
pub fn render_sidebar(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> AnyElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let sidebar_bg = cx.theme().sidebar;
    let ws_name = view.workspace_name();
    let favorites = view.favorites();
    let tree = view.active_tree();
    let trash = view.trash();
    let active_id = view.active_page_id.clone();

    // Top 40px strip keeps macOS traffic lights clear and holds the collapse button.
    let top_strip = h_flex()
        .w_full()
        .h(px(40.))
        .flex_none()
        .pl(px(platform::traffic_light_inset()))
        .pr_2()
        .items_center()
        .justify_end()
        .border_b_1()
        .border_color(border)
        .child(
            Button::new("sb-collapse")
                .small()
                .ghost()
                .tooltip(if cfg!(target_os = "macos") {
                    "Hide sidebar (⌘B)"
                } else {
                    "Hide sidebar (Ctrl+B)"
                })
                .icon(icon(icons::PANEL_LEFT_CLOSE).with_size(px(16.)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_visible = false;
                    cx.notify();
                })),
        );

    // Full-width search trigger below the traffic-light strip so it never feels cramped.
    let search_bar = div().w_full().px_3().pt_3().pb_1().flex_none().child(
        h_flex()
            .id("sb-search-btn")
            .w_full()
            .px_2p5()
            .py_1p5()
            .gap_2()
            .items_center()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(cx.theme().background.opacity(0.65))
            .text_xs()
            .text_color(muted)
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().list_hover))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_palette(false, window, cx);
            }))
            .child(icon(icons::SEARCH).xsmall().text_color(muted))
            .child(div().flex_1().min_w_0().truncate().child("Search…"))
            .child(
                div()
                    .px_1()
                    .py_0p5()
                    .rounded_sm()
                    .bg(cx.theme().muted)
                    .text_color(muted)
                    .child("⌘K"),
            ),
    );

    let mut sections = v_flex().gap_3().px_2().py_2();

    if !favorites.is_empty() {
        let mut fav_col = v_flex().gap_0p5().child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .font_medium()
                .text_color(muted)
                .child("FAVORITES"),
        );
        for meta in favorites {
            let is_active = active_id.as_ref() == Some(&meta.id);
            let page_id = meta.id.clone();
            let title = if meta.title.trim().is_empty() {
                "Untitled".to_owned()
            } else {
                meta.title.clone()
            };
            let leading: AnyElement = match meta.icon.as_deref().filter(|s| !s.is_empty()) {
                Some(emoji) => div().text_xs().child(emoji.to_owned()).into_any_element(),
                None => icon(icons::STAR)
                    .xsmall()
                    .text_color(cx.theme().warning)
                    .into_any_element(),
            };
            fav_col = fav_col.child(
                h_flex()
                    .id(SharedString::from(format!("fav-row-{}", page_id.as_str())))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .bg(if is_active {
                        cx.theme().list_active
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| s.bg(cx.theme().list_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_page(page_id.clone(), window, cx);
                    }))
                    .child(leading)
                    .child(div().flex_1().min_w_0().text_sm().truncate().child(title)),
            );
        }
        sections = sections.child(fav_col);
    }

    let mut tree_col = v_flex().gap_0p5().child(
        h_flex()
            .px_2()
            .py_1()
            .justify_between()
            .items_center()
            .on_drop(cx.listener(|this, dragged: &DraggedPage, _, cx| {
                this.move_page_to(dragged.id.clone(), None, 0, cx);
            }))
            .child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(muted)
                    .child("PAGES"),
            )
            .child(
                Button::new("tree-root-add")
                    .xsmall()
                    .ghost()
                    .tooltip(if cfg!(target_os = "macos") {
                        "New page (⌘N)"
                    } else {
                        "New page (Ctrl+N)"
                    })
                    .icon(icon(icons::PLUS))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.create_new_page(None, "Untitled", window, cx);
                    })),
            ),
    );
    for (idx, node) in tree.iter().enumerate() {
        tree_col = append_tree_node(tree_col, node, 0, idx, view, cx);
    }
    sections = sections.child(tree_col);

    let trash_pane = div()
        .id("trash-pane")
        .flex_none()
        .max_h(px(260.))
        .overflow_y_scroll()
        .border_t_1()
        .border_color(border)
        .px_2()
        .py_1p5()
        .child(render_trash_section(view, trash, cx));

    // Bottom footer matching reference design: VAULT NAME on the left,
    // ChevronsUpDown switcher + Settings gear icon inline on the right.
    let vault_popover = view
        .vault_menu_open
        .then(|| render_vault_menu(view, &ws_name, cx));

    let footer = div()
        .relative()
        .w_full()
        .flex_none()
        .children(vault_popover)
        .child(
            h_flex()
                .w_full()
                .h(px(42.))
                .px_3()
                .border_t_1()
                .border_color(border)
                .justify_between()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("vault-name-trigger")
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_semibold()
                        .truncate()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.vault_menu_open = !this.vault_menu_open;
                            cx.notify();
                        }))
                        .child(ws_name.to_uppercase()),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(
                            Button::new("vault-switch-btn")
                                .xsmall()
                                .ghost()
                                .tooltip("Switch workspace")
                                .icon(icon(icons::CHEVRONS_UP_DOWN))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.vault_menu_open = !this.vault_menu_open;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("sb-settings")
                                .xsmall()
                                .ghost()
                                .tooltip(if cfg!(target_os = "macos") {
                                    "Settings (⌘,)"
                                } else {
                                    "Settings (Ctrl+,)"
                                })
                                .icon(icon(icons::SETTINGS))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.vault_menu_open = false;
                                    this.open_settings(window, cx);
                                })),
                        ),
                ),
        );

    v_flex()
        .w(px(view.sidebar_width))
        .h_full()
        .flex_none()
        .border_r_1()
        .border_color(border)
        .bg(sidebar_bg)
        .child(top_strip)
        .child(search_bar)
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .justify_between()
                .child(
                    div()
                        .id("sidebar-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(sections),
                )
                .child(trash_pane),
        )
        .child(footer)
        .into_any_element()
}

fn append_tree_node(
    mut col: gpui::Div,
    node: &TreeNode,
    depth: usize,
    _sibling_index: usize,
    view: &AppWindow,
    cx: &mut Context<AppWindow>,
) -> gpui::Div {
    let page_id = node.meta.id.clone();
    let open_id = page_id.clone();
    let menu_id = page_id.clone();
    let subpage_id = page_id.clone();
    let drop_target_id = page_id.clone();
    let group_id = SharedString::from(format!("tree-row-grp-{}", page_id.as_str()));
    let is_active = view.active_page_id.as_ref() == Some(&page_id);
    let is_renaming = view.renaming_page.as_ref() == Some(&page_id);
    let collapsed = view.collapsed_pages.contains(&page_id);
    let has_children = !node.children.is_empty();
    let title = if node.meta.title.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        node.meta.title.clone()
    };
    let muted = cx.theme().muted_foreground;
    let leading: AnyElement = match node.meta.icon.as_deref().filter(|s| !s.is_empty()) {
        Some(emoji) => div().text_xs().child(emoji.to_owned()).into_any_element(),
        None => icon(icons::FILE_TEXT)
            .xsmall()
            .text_color(muted)
            .into_any_element(),
    };
    let drag_payload = DraggedPage {
        id: page_id.clone(),
        title: title.clone(),
    };
    let toggle_id = page_id.clone();

    let title_el: AnyElement = if is_renaming {
        div()
            .flex_1()
            .min_w_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(Input::new(&view.rename_input).xsmall())
            .into_any_element()
    } else {
        div()
            .flex_1()
            .min_w_0()
            .text_sm()
            .truncate()
            .child(title)
            .into_any_element()
    };

    let row = h_flex()
        .id(SharedString::from(format!("tree-row-{}", page_id.as_str())))
        .group(group_id.clone())
        .pl(px(8.0 + (depth.min(8) as f32) * 14.0))
        .pr_2()
        .py_1()
        .rounded_md()
        .gap_1p5()
        .items_center()
        .cursor_pointer()
        .bg(if is_active {
            cx.theme().list_active
        } else {
            gpui::transparent_black()
        })
        .hover(|s| s.bg(cx.theme().list_hover))
        .drag_over::<DraggedPage>(|s, _, _, cx| s.border_1().border_color(cx.theme().primary))
        .on_drag(drag_payload, |payload, _, _, cx| {
            cx.new(|_| payload.clone())
        })
        .on_drop(cx.listener(move |this, dragged: &DraggedPage, _, cx| {
            if dragged.id != drop_target_id {
                this.move_page_to(dragged.id.clone(), Some(drop_target_id.clone()), 0, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                this.page_menu = Some(PageMenuState {
                    page_id: menu_id.clone(),
                    position: ev.position,
                });
                cx.notify();
                cx.stop_propagation();
            }),
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            if this.renaming_page.as_ref() != Some(&open_id) {
                this.open_page(open_id.clone(), window, cx);
            }
        }))
        .child(
            div()
                .id(SharedString::from(format!(
                    "tree-exp-{}",
                    toggle_id.as_str()
                )))
                .w(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .when(has_children, |d| d.cursor_pointer())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.collapsed_pages.remove(&toggle_id) {
                        this.collapsed_pages.insert(toggle_id.clone());
                    }
                    cx.notify();
                }))
                .when(has_children, |d| {
                    d.child(
                        icon(if collapsed {
                            icons::CHEVRON_RIGHT
                        } else {
                            icons::CHEVRON_DOWN
                        })
                        .xsmall()
                        .text_color(muted),
                    )
                }),
        )
        .child(leading)
        .child(title_el)
        .when(!is_renaming, |row| {
            row.child(
                div()
                    .id(SharedString::from(format!(
                        "tree-add-sub-{}",
                        subpage_id.as_str()
                    )))
                    .flex_none()
                    .p_0p5()
                    .rounded_sm()
                    .invisible()
                    .group_hover(&group_id, |s| s.visible())
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().muted))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.collapsed_pages.remove(&subpage_id);
                        this.create_new_page(Some(subpage_id.clone()), "Untitled", window, cx);
                    }))
                    .child(icon(icons::PLUS).xsmall().text_color(muted)),
            )
        });

    col = col.child(row);
    if has_children && !collapsed {
        for (idx, child) in node.children.iter().enumerate() {
            col = append_tree_node(col, child, depth + 1, idx, view, cx);
        }
    }
    col
}
