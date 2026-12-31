//! Command palette (`⌘K`) and full-text FTS5 search (`⌘⇧F`) overlay.

use gpui::{AnyElement, Context, Entity, Focusable, MouseButton, Window, div, prelude::*, px};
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
    JoinSharedPage,
    CheckForUpdates,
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
    pub search_seq: u64,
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
                    this.refresh_palette_hits(cx);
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
            search_seq: 0,
        }
    }
}

impl AppWindow {
    pub(crate) fn open_palette(
        &mut self,
        search_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette.open = true;
        self.palette.search_only = search_only;
        self.palette.query.clear();
        self.palette.hits.clear();
        self.palette.highlighted = 0;
        self.palette
            .input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.palette
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        self.refresh_palette_hits(cx);
        cx.notify();
    }

    pub(crate) fn refresh_palette_hits(&mut self, cx: &mut Context<Self>) {
        self.palette.search_seq = self.palette.search_seq.wrapping_add(1);
        let seq = self.palette.search_seq;
        let Some(ws) = self.workspace.clone() else {
            self.palette.hits.clear();
            return;
        };
        let epoch = self.workspace_epoch;
        let rt = self.runtime.clone();
        let query = self.palette.query.clone();
        let tag = self.palette.tag_filter.clone();
        cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let ws = ws.lock().await;
                    ws.search(&query, tag.as_deref(), 20)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.workspace_epoch != epoch || view.palette.search_seq != seq {
                    return;
                }
                view.palette.hits = res.ok().and_then(Result::ok).unwrap_or_default();
                let total = view.palette.hits.len()
                    + matching_commands(&view.palette.query, view.palette.search_only).len();
                view.palette.highlighted = if total == 0 {
                    0
                } else {
                    view.palette.highlighted.min(total - 1)
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn accept_palette_highlighted(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hit_count = self.palette.hits.len();
        if self.palette.highlighted < hit_count {
            let id = self.palette.hits[self.palette.highlighted].page_id.clone();
            self.run_palette_action(PaletteAction::OpenPage(id), window, cx);
            return;
        }
        let cmds = matching_commands(&self.palette.query, self.palette.search_only);
        if let Some((_, _, action)) = cmds.get(self.palette.highlighted.saturating_sub(hit_count)) {
            self.run_palette_action(action.clone(), window, cx);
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
        ("Join Shared Page…", "", PaletteAction::JoinSharedPage),
        ("Check for Updates…", "", PaletteAction::CheckForUpdates),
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

    let chips = visible_tag_chips(&tags, active_tag.as_deref());
    let tag_chips = (!chips.is_empty()).then(|| {
        let mut bar = h_flex()
            .gap_1()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(border)
            .overflow_x_hidden();
        for tag in chips {
            let is_active = active_tag
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(&tag));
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
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this
                            .palette
                            .tag_filter
                            .as_deref()
                            .is_some_and(|a| a.eq_ignore_ascii_case(&t))
                        {
                            this.palette.tag_filter = None;
                        } else {
                            this.palette.tag_filter = Some(t.clone());
                        }
                        this.palette.highlighted = 0;
                        this.refresh_palette_hits(cx);
                        this.palette
                            .input
                            .read(cx)
                            .focus_handle(cx)
                            .focus(window, cx);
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

/// Returns up to 8 tag chips while guaranteeing any active filter stays visible
/// and clickable to clear even if it falls outside the top 8 or no longer exists.
pub(crate) fn visible_tag_chips(
    available_tags: &[String],
    active_tag: Option<&str>,
) -> Vec<String> {
    let mut chips: Vec<String> = available_tags.iter().take(8).cloned().collect();
    if let Some(active) = active_tag.map(str::trim).filter(|s| !s.is_empty())
        && !chips.iter().any(|t| t.eq_ignore_ascii_case(active))
    {
        let display = available_tags
            .iter()
            .find(|t| t.eq_ignore_ascii_case(active))
            .cloned()
            .unwrap_or_else(|| active.to_owned());
        chips.insert(0, display);
        chips.truncate(8);
    }
    chips
}

#[cfg(test)]
mod tests {
    use super::visible_tag_chips;

    #[test]
    fn visible_tag_chips_keeps_active_filter_when_empty_or_past_limit() {
        assert_eq!(visible_tag_chips(&[], Some("orphan")), vec!["orphan"]);

        let tags: Vec<String> = (1..=10).map(|n| format!("tag-{n:02}")).collect();
        let chips = visible_tag_chips(&tags, Some("TAG-10"));
        assert_eq!(chips.len(), 8);
        assert_eq!(chips[0], "tag-10");

        let chips_in_top = visible_tag_chips(&tags, Some("TAG-03"));
        assert_eq!(chips_in_top.len(), 8);
        assert_eq!(chips_in_top[0], "tag-01");
    }
}
