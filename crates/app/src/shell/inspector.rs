//! Switchable right inspector panel: Outline · Properties · Backlinks · AI.

use gpui::{AnyElement, Context, Focusable, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme, Sizable, StyledExt, h_flex, v_flex};
use lotype_workspace::PageId;

use super::collab_panel::render_collab_panel;
use super::emoji_picker::render_emoji_control;
use super::{AppWindow, InspectorTab, format_timestamp};
use crate::icons::{self, icon};

/// Renders the right inspector drawer when visible and not in Focus Mode.
pub fn render_inspector(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> AnyElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let active_tab = view.inspector_tab;

    let tab_bar = h_flex()
        .w_full()
        .px_2()
        .py_1p5()
        .gap_0p5()
        .flex_wrap()
        .border_b_1()
        .border_color(border)
        .children(InspectorTab::ALL.into_iter().map(|tab| {
            let active = tab == active_tab;
            let btn = Button::new(("ins-tab", tab as usize))
                .xsmall()
                .label(tab.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.inspector_tab = tab;
                    if tab == InspectorTab::Backlinks {
                        this.refresh_active_backlinks(cx);
                    }
                    cx.notify();
                }));
            if active { btn.outline() } else { btn.ghost() }
        }));

    let body: AnyElement = match active_tab {
        InspectorTab::Outline => render_outline(view, muted, cx),
        InspectorTab::Properties => render_properties(view, muted, cx),
        InspectorTab::Backlinks => render_backlinks(view, muted, cx),
        InspectorTab::Ai => render_ai_tab(view, muted, cx),
        InspectorTab::Collab => render_collab_panel(view, cx),
    };

    v_flex()
        .w(px(view.inspector_width))
        .h_full()
        .flex_none()
        .border_l_1()
        .border_color(border)
        .bg(cx.theme().sidebar)
        .child(tab_bar)
        .child(div().flex_1().min_h_0().overflow_hidden().child(body))
        .into_any_element()
}

fn render_outline(view: &AppWindow, muted: gpui::Hsla, cx: &mut Context<AppWindow>) -> AnyElement {
    let outline = view.active_outline();
    if outline.is_empty() {
        return div()
            .p_4()
            .text_xs()
            .text_color(muted)
            .child("No headings on this page yet.")
            .into_any_element();
    }
    let mut col = v_flex()
        .id("outline-scroll")
        .size_full()
        .overflow_y_scroll()
        .p_2()
        .gap_0p5();
    for (idx, entry) in outline.into_iter().enumerate() {
        let block = entry.block;
        let indent = px((entry.level.saturating_sub(1) as f32) * 12.0);
        col = col.child(
            div()
                .id(("out-item", idx))
                .pl(indent + px(8.))
                .pr_2()
                .py_1()
                .rounded_md()
                .text_xs()
                .truncate()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(editor) = &this.active_editor {
                        editor.update(cx, |ed, cx| {
                            ed.scroll_to_block(block, cx);
                        });
                        editor.read(cx).focus_handle(cx).focus(window, cx);
                    }
                }))
                .child(entry.text),
        );
    }
    col.into_any_element()
}

fn render_properties(
    view: &AppWindow,
    muted: gpui::Hsla,
    cx: &mut Context<AppWindow>,
) -> AnyElement {
    let Some(meta) = view.active_page_meta() else {
        return div()
            .p_4()
            .text_xs()
            .text_color(muted)
            .child("Open a page to edit properties.")
            .into_any_element();
    };
    let words = view.active_word_count();
    let row = |label: &'static str, value: String| {
        h_flex()
            .justify_between()
            .text_xs()
            .child(div().text_color(muted).child(label))
            .child(div().child(value))
    };

    v_flex()
        .id("props-scroll")
        .size_full()
        .overflow_y_scroll()
        .p_3()
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child("ICON"))
                .child(render_emoji_control(view, meta.icon.as_deref(), muted, cx)),
        )
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child("TAGS (COMMA-SEPARATED)"),
                )
                .child(Input::new(&view.tags_input)),
        )
        .child(
            h_flex().gap_2().child(
                Button::new("prop-fav-btn")
                    .small()
                    .icon(icon(icons::STAR).text_color(if meta.favorite {
                        cx.theme().warning
                    } else {
                        muted
                    }))
                    .label(if meta.favorite {
                        "Favorited"
                    } else {
                        "Add to Favorites"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_active_favorite(cx);
                    })),
            ),
        )
        .child(
            v_flex()
                .gap_2()
                .pt_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(row("Created", format_timestamp(meta.created_at)))
                .child(row("Updated", format_timestamp(meta.updated_at)))
                .child(row("Words", words.to_string()))
                .child(row("Page ID", meta.id.short().to_owned())),
        )
        .into_any_element()
}

fn render_backlinks(
    view: &AppWindow,
    muted: gpui::Hsla,
    cx: &mut Context<AppWindow>,
) -> AnyElement {
    let links = view.active_backlinks.clone();
    if links.is_empty() {
        return div()
            .p_4()
            .text_xs()
            .text_color(muted)
            .child("No pages link here yet. Use [[Page Title]] to create wikilinks.")
            .into_any_element();
    }
    let mut col = v_flex()
        .id("bl-scroll")
        .size_full()
        .overflow_y_scroll()
        .p_2()
        .gap_1p5();
    for (idx, link) in links.into_iter().enumerate() {
        let source_id = link.source_page_id.clone();
        col = col.child(
            v_flex()
                .id(("bl-item", idx))
                .p_2()
                .gap_0p5()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().list_hover))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_page(source_id.clone(), window, cx);
                }))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .truncate()
                        .child(link.source_title),
                )
                .when(!link.snippet.is_empty(), |c| {
                    c.child(div().text_xs().text_color(muted).child(link.snippet))
                }),
        );
    }
    col.into_any_element()
}

fn render_ai_tab(view: &AppWindow, muted: gpui::Hsla, cx: &mut Context<AppWindow>) -> AnyElement {
    if let Some(panel) = &view.active_ai_panel {
        return div()
            .size_full()
            .p_2()
            .child(panel.clone())
            .into_any_element();
    }
    v_flex()
        .size_full()
        .p_4()
        .gap_2()
        .child(div().text_sm().font_semibold().child("AI Not Configured"))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child("Configure an OpenAI-compatible Base URL, API Key (stored in OS Keychain), and Model in Settings."),
        )
        .child(
            Button::new("ai-open-settings")
                .small()
                .primary()
                .label("Open Settings")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_settings(window, cx);
                })),
        )
        .into_any_element()
}

impl AppWindow {
    /// Renders the Notion/Craft-style page title, icon, tags, and updated date
    /// header inside the scrollable editor canvas.
    pub(crate) fn render_page_header(&self, page_id: &PageId, cx: &gpui::App) -> AnyElement {
        let Some(meta) = self.page_meta(page_id) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        v_flex()
            .w_full()
            .pt_8()
            .pb_3()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .children(
                        meta.icon
                            .clone()
                            .filter(|i| !i.is_empty())
                            .map(|icon| div().text_2xl().child(icon)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_2xl()
                            .font_bold()
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(if meta.title.trim().is_empty() {
                                "Untitled".to_owned()
                            } else {
                                meta.title.clone()
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .text_xs()
                    .text_color(muted)
                    .when(!meta.tags.is_empty(), |r| {
                        r.child(
                            meta.tags
                                .iter()
                                .map(|t| format!("#{t}"))
                                .collect::<Vec<_>>()
                                .join("  "),
                        )
                    })
                    .child(format!("Updated {}", format_timestamp(meta.updated_at))),
            )
            .into_any_element()
    }
}
