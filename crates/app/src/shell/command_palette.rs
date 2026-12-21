//! Command palette (`⌘K`) and full-text FTS5 search (`⌘⇧F`) overlay.

use gpui::{AnyElement, Context, Entity, MouseButton, Window, div, prelude::*, px};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::list::ListItem;
use gpui_component::{ActiveTheme, h_flex, v_flex};
use lotype_workspace::{PageId, SearchHit};

use super::AppWindow;

/// Action executed when selecting a command palette row.
#[derive(Debug, Clone)]
pub enum PaletteAction {
    OpenPage(PageId),
    NewPage,
    ToggleFocus,
    ToggleSidebar,
    ToggleInspector,
    OpenExport,
    OpenSettings,
    MirrorMarkdown,
    ImportMarkdown,
    SwitchWorkspace,
    CycleFont,
}

/// Interactive state for the `⌘K` palette overlay.
pub struct CommandPaletteState {
    pub open: bool,
    pub search_only: bool,
    pub tag_filter: Option<String>,
    pub input: Entity<InputState>,
    pub query: String,
    pub highlighted: usize,
    pub hits: Vec<SearchHit>,
}

impl CommandPaletteState {
    pub fn new(window: &mut Window, cx: &mut Context<AppWindow>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search pages or run a command…"));
        cx.subscribe_in(
            &input,
            window,
            |this: &mut AppWindow, _, event, window, cx| match event {
                InputEvent::Change => {
                    this.palette.query = this.palette.input.read(cx).value().to_string();
                    this.palette.highlighted = 0;
                    this.refresh_palette_hits();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.accept_palette_highlighted(window, cx);
                }
                _ => {}
            },
        )
        .detach();
        Self {
            open: false,
            search_only: false,
            tag_filter: None,
            input,
            query: String::new(),
            highlighted: 0,
            hits: Vec::new(),
        }
    }
}

/// Builds visible command rows matching the current query.
pub fn matching_commands(
    query: &str,
    search_only: bool,
) -> Vec<(&'static str, &'static str, PaletteAction)> {
    if search_only {
        return Vec::new();
    }
    let key = |mac: &'static str, other: &'static str| {
        if cfg!(target_os = "macos") {
            mac
        } else {
            other
        }
    };
    let all = [
        ("New Page", key("⌘N", "Ctrl+N"), PaletteAction::NewPage),
        (
            "Export PDF / DOCX…",
            key("⇧⌘E", "Ctrl+Shift+E"),
            PaletteAction::OpenExport,
        ),
        (
            "Toggle Focus Mode",
            key("⇧⌘\\", "Ctrl+Shift+\\"),
            PaletteAction::ToggleFocus,
        ),
        (
            "Toggle Sidebar",
            key("⌘B", "Ctrl+B"),
            PaletteAction::ToggleSidebar,
        ),
        (
            "Toggle Right Inspector",
            key("⌥⌘B", "Ctrl+Alt+B"),
            PaletteAction::ToggleInspector,
        ),
        ("Mirror All Pages to .md", "", PaletteAction::MirrorMarkdown),
        ("Import Markdown File…", "", PaletteAction::ImportMarkdown),
        (
            "Cycle Editor Font (Sans / Serif / Mono)",
            "",
            PaletteAction::CycleFont,
        ),
        ("Switch Workspace…", "", PaletteAction::SwitchWorkspace),
        ("Settings", key("⌘,", "Ctrl+,"), PaletteAction::OpenSettings),
    ];
    let q = query.trim().to_lowercase();
    all.into_iter()
        .filter(|(label, _, _)| q.is_empty() || label.to_lowercase().contains(&q))
        .collect()
}

/// Renders the `⌘K` modal overlay when open.
pub fn render_palette(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> Option<AnyElement> {
    if !view.palette.open {
        return None;
    }
    let muted = cx.theme().muted_foreground;
    let border = cx.theme().border;
    let bg = cx.theme().popover;
    let tags = view.available_tags();
    let active_tag = view.palette.tag_filter.clone();
    let commands = matching_commands(&view.palette.query, view.palette.search_only);
    let hits = view.palette.hits.clone();

    let mut rows = Vec::new();
    let mut flat_idx = 0usize;

    if !hits.is_empty() {
        rows.push(
            div()
                .px_3()
                .pt_2()
                .pb_1()
                .text_xs()
                .text_color(muted)
                .child("PAGES")
                .into_any_element(),
        );
        for hit in hits {
            let idx = flat_idx;
            flat_idx += 1;
            let page_id = hit.page_id.clone();
            let selected = idx == view.palette.highlighted;
            rows.push(
                ListItem::new(("pal-page", idx))
                    .cursor_pointer()
                    .selected(selected)
                    .child(
                        v_flex()
                            .w_full()
                            .gap_0p5()
                            .child(div().text_sm().truncate().child(hit.title))
                            .when(!hit.snippet.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .truncate()
                                        .child(hit.snippet),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_palette_action(
                            PaletteAction::OpenPage(page_id.clone()),
                            window,
                            cx,
                        );
                    }))
                    .into_any_element(),
            );
        }
    }

    if !commands.is_empty() {
        rows.push(
            div()
                .px_3()
                .pt_2()
                .pb_1()
                .text_xs()
                .text_color(muted)
                .child("COMMANDS")
                .into_any_element(),
        );
        for (label, shortcut, action) in commands {
            let idx = flat_idx;
            flat_idx += 1;
            let selected = idx == view.palette.highlighted;
            rows.push(
                ListItem::new(("pal-cmd", idx))
                    .cursor_pointer()
                    .selected(selected)
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .child(div().text_sm().child(label))
                            .when(!shortcut.is_empty(), |r| {
                                r.child(div().text_xs().text_color(muted).child(shortcut))
                            }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run_palette_action(action.clone(), window, cx);
                    }))
                    .into_any_element(),
            );
        }
    }

    if rows.is_empty() {
        rows.push(
            div()
                .p_4()
                .text_sm()
                .text_color(muted)
                .child("No matching pages or commands.")
                .into_any_element(),
        );
    }

    let tag_chips = (!tags.is_empty()).then(|| {
        let mut bar = h_flex()
            .gap_1()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(border)
            .overflow_x_hidden();
        for tag in tags.into_iter().take(8) {
            let is_active = active_tag.as_deref() == Some(tag.as_str());
            let t = tag.clone();
            bar = bar.child(
                div()
                    .id(gpui::SharedString::from(format!("pal-tag-{tag}")))
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .cursor_pointer()
                    .bg(if is_active {
                        cx.theme().primary
                    } else {
                        cx.theme().muted
                    })
                    .text_color(if is_active {
                        cx.theme().primary_foreground
                    } else {
                        muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.palette.tag_filter.as_deref() == Some(t.as_str()) {
                            this.palette.tag_filter = None;
                        } else {
                            this.palette.tag_filter = Some(t.clone());
                        }
                        this.refresh_palette_hits();
                        cx.notify();
                    }))
                    .child(format!("#{tag}")),
            );
        }
        bar
    });

    Some(
        div()
            .id("palette-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .pt(px(90.))
            .bg(gpui::hsla(0., 0., 0., 0.3))
            .flex()
            .items_start()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_palette(window, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                v_flex()
                    .w(px(560.))
                    .max_h(px(480.))
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .p_2()
                            .border_b_1()
                            .border_color(border)
                            .child(Input::new(&view.palette.input)),
                    )
                    .children(tag_chips)
                    .child(
                        div()
                            .id("palette-scroll")
                            .flex_1()
                            .overflow_y_scroll()
                            .p_1()
                            .children(rows),
                    ),
            )
            .into_any_element(),
    )
}
