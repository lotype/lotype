//! Generic inline trigger autocomplete popups (such as `[[` wikilinks)
//! that keep focus in the editor while the user types and navigates items.

use std::ops::Range;
use std::rc::Rc;

use gpui::{AnyElement, Context, MouseButton, ScrollHandle, Window, div, prelude::*, px};
use gpui_component::list::ListItem;
use gpui_component::{ActiveTheme, ThemeStyled, h_flex, v_flex};
use lotype_core::{BlockId, Content, Editor, Pos, Role, Selection};

use super::EditorView;
use super::popup::{Placement, popup};

/// An active inline trigger match immediately before the caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineTriggerQuery {
    /// Block containing the caret.
    pub block: BlockId,
    /// UTF-8 byte range covering the trigger prefix and query text.
    pub range: Range<usize>,
    /// Query text typed after the trigger prefix.
    pub query: String,
}

/// One candidate row displayed in an inline trigger popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineTriggerItem {
    /// Application-defined identifier for the item.
    pub id: String,
    /// Primary label rendered in the popup row.
    pub title: String,
    /// Optional secondary line (for example a folder path or hint).
    pub subtitle: Option<String>,
    /// Whether selecting this row creates a new target (e.g. dangling wikilink).
    pub create_new: bool,
}

impl InlineTriggerItem {
    /// Creates a candidate item with an `id` and display `title`.
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            subtitle: None,
            create_new: false,
        }
    }

    /// Attaches a secondary line shown beneath the title.
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Marks the row as creating a new target when accepted.
    pub fn as_create_new(mut self) -> Self {
        self.create_new = true;
        self
    }
}

/// Provider callback returning candidates matching the current query string.
pub type TriggerSuggestFn = Rc<dyn Fn(&str) -> Vec<InlineTriggerItem>>;

/// Accept callback invoked when the user confirms an item from the popup.
pub type TriggerAcceptFn = Rc<dyn Fn(&mut Editor, &InlineTriggerQuery, &InlineTriggerItem)>;

/// Registered trigger definition.
pub(crate) struct InlineTrigger {
    prefix: String,
    closing: Option<String>,
    suggest: TriggerSuggestFn,
    on_accept: TriggerAcceptFn,
}

/// Popup state tracked across frames.
#[derive(Default)]
pub(crate) struct TriggerState {
    pub(super) triggers: Vec<InlineTrigger>,
    highlighted: usize,
    active: Option<(usize, BlockId, usize, String)>,
    /// Match computed during `place_trigger_menu` and consumed by `trigger_menu`
    /// in the same render pass so `suggest` is not called twice per frame.
    cached: Option<(usize, usize, InlineTriggerQuery, Vec<InlineTriggerItem>)>,
    /// `(trigger_idx, block_id, prefix_ordinal)` dismissed via Escape until
    /// the caret leaves that specific unclosed trigger occurrence.
    dismissed: Option<(usize, BlockId, usize)>,
    place: Placement,
    scroll: ScrollHandle,
}

impl EditorView {
    /// Registers an inline autocomplete trigger (such as `"[["` for page links).
    ///
    /// When the caret sits after `prefix` followed by query text on the same line
    /// (outside code blocks and IME composition), `suggest` supplies candidates
    /// and selecting one invokes `on_accept` with the matched query range.
    pub fn with_inline_trigger(
        mut self,
        prefix: impl Into<String>,
        closing: Option<String>,
        suggest: impl Fn(&str) -> Vec<InlineTriggerItem> + 'static,
        on_accept: impl Fn(&mut Editor, &InlineTriggerQuery, &InlineTriggerItem) + 'static,
    ) -> Self {
        let prefix = prefix.into();
        if prefix.is_empty() {
            return self;
        }
        self.triggers.triggers.push(InlineTrigger {
            prefix,
            closing,
            suggest: Rc::new(suggest),
            on_accept: Rc::new(on_accept),
        });
        self
    }

    /// Scrolls the editor to bring `block` into view, opening any closed toggle
    /// ancestors along the path and placing the caret at the start of its text
    /// when it holds inline content.
    pub fn scroll_to_block(&mut self, block: BlockId, cx: &mut Context<Self>) {
        let doc = self.editor.document();
        let mut ancestors = Vec::new();
        let mut cursor = doc.parent(block).ok().flatten();
        while let Some(ancestor) = cursor {
            ancestors.push(ancestor);
            cursor = doc.parent(ancestor).ok().flatten();
        }
        let holds_inline = |id: BlockId| {
            doc.block_type(id)
                .ok()
                .and_then(|t| doc.schema().block_spec(&t))
                .is_some_and(|spec| spec.content() == Content::Inline)
        };
        let target_text = if holds_inline(block) {
            Some(block)
        } else {
            doc.children(Some(block))
                .ok()
                .and_then(|kids| kids.first().copied())
                .filter(|id| holds_inline(*id))
        };
        for ancestor in ancestors {
            self.closed.remove(&ancestor);
        }
        if self.ai.session.is_none()
            && let Some(target) = target_text
        {
            self.editor
                .set_selection(Some(Selection::caret(Pos::new(target, 0))))
                .ok();
        }
        // Align the target block to the top of the viewport and stop `reveal`
        // from fighting the jump with minimal edge-scroll.
        self.reveal.set(false);
        self.heights.request_scroll_to(block);
        cx.notify();
    }

    /// Returns whether a previously Escape-dismissed trigger occurrence is
    /// still the active unclosed trigger right before the caret.
    fn is_dismissed_occurrence_active(&self, idx: usize, block: BlockId, ordinal: usize) -> bool {
        if self.composition.is_some() {
            return false;
        }
        let Some(Selection::Text { anchor, head }) = self.editor.selection() else {
            return false;
        };
        if anchor != head || head.block != block {
            return false;
        }
        let doc = self.editor.document();
        if doc.role(head.block) == Role::Code {
            return false;
        }
        let Some(trigger) = self.triggers.triggers.get(idx) else {
            return false;
        };
        let Ok(text) = doc.text(head.block) else {
            return false;
        };
        let Some(before) = text.get(..head.offset) else {
            return false;
        };
        let Some(start) = before.rfind(&trigger.prefix) else {
            return false;
        };
        if before[..start].matches(&trigger.prefix).count() != ordinal {
            return false;
        }
        let query_str = &before[start + trigger.prefix.len()..];
        if query_str.contains('\n') {
            return false;
        }
        if let Some(closing) = &trigger.closing
            && query_str.contains(closing.as_str())
        {
            return false;
        }
        true
    }

    /// Finds the active inline trigger match right before the caret.
    pub(super) fn trigger_match(
        &self,
    ) -> Option<(usize, usize, InlineTriggerQuery, Vec<InlineTriggerItem>)> {
        if self.composition.is_some() || self.triggers.triggers.is_empty() {
            return None;
        }
        let Some(Selection::Text { anchor, head }) = self.editor.selection() else {
            return None;
        };
        if anchor != head {
            return None;
        }
        let doc = self.editor.document();
        if doc.role(head.block) == Role::Code {
            return None;
        }
        let text = doc.text(head.block).ok()?;
        let before = text.get(..head.offset)?;
        for (idx, trigger) in self.triggers.triggers.iter().enumerate() {
            let Some(start) = before.rfind(&trigger.prefix) else {
                continue;
            };
            let ordinal = before[..start].matches(&trigger.prefix).count();
            if self.triggers.dismissed == Some((idx, head.block, ordinal)) {
                continue;
            }
            let query_str = &before[start + trigger.prefix.len()..];
            if query_str.contains('\n') {
                continue;
            }
            if let Some(closing) = &trigger.closing
                && query_str.contains(closing.as_str())
            {
                continue;
            }
            let query = InlineTriggerQuery {
                block: head.block,
                range: start..head.offset,
                query: query_str.to_owned(),
            };
            let items = (trigger.suggest)(&query.query);
            if !items.is_empty() {
                return Some((idx, ordinal, query, items));
            }
        }
        None
    }

    /// Handles navigation and accept keys when an inline trigger popup is open.
    pub(super) fn trigger_key(&mut self, name: &str) -> bool {
        let Some((idx, ordinal, query, items)) = self.trigger_match() else {
            return false;
        };
        let count = items.len();
        let highlighted = self.triggers.highlighted.min(count - 1);
        match name {
            "ArrowDown" => self.highlight_trigger((highlighted + 1) % count),
            "ArrowUp" => self.highlight_trigger((highlighted + count - 1) % count),
            "Enter" | "Tab" => self.accept_trigger(idx, &query, &items[highlighted]),
            "Escape" => self.triggers.dismissed = Some((idx, query.block, ordinal)),
            _ => return false,
        }
        true
    }

    fn highlight_trigger(&mut self, at: usize) {
        self.triggers.highlighted = at;
        self.triggers.scroll.scroll_to_item(at);
    }

    fn accept_trigger(&mut self, idx: usize, query: &InlineTriggerQuery, item: &InlineTriggerItem) {
        if self.ai.session.is_some() {
            return;
        }
        let Some(trigger) = self.triggers.triggers.get(idx) else {
            return;
        };
        let on_accept = Rc::clone(&trigger.on_accept);
        on_accept(&mut self.editor, query, item);
        self.triggers.highlighted = 0;
    }

    pub(super) fn place_trigger_menu(&mut self) {
        if self.ai.session.is_some() {
            self.triggers.cached = None;
            self.triggers.place.update(None);
            return;
        }
        if let Some((idx, block, ordinal)) = self.triggers.dismissed
            && !self.is_dismissed_occurrence_active(idx, block, ordinal)
        {
            self.triggers.dismissed = None;
        }
        let matched = self.trigger_match();
        let target = matched
            .as_ref()
            .and_then(|(_, _, q, _)| self.caret_bounds(Pos::new(q.block, q.range.start)));
        self.triggers.place.update(target);
        let key = matched
            .as_ref()
            .map(|(idx, ordinal, q, _)| (*idx, q.block, *ordinal, q.query.clone()));
        if self.triggers.active != key {
            self.triggers.active = key;
            self.triggers.highlighted = 0;
            self.triggers.scroll.set_offset(Default::default());
        }
        self.triggers.cached = matched;
    }

    pub(super) fn trigger_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let cached = self.triggers.cached.take();
        if !self.focus.is_focused(window) {
            return None;
        }
        let (idx, _, query, items) = cached?;
        let at = self.triggers.place.get(window)?;
        let highlighted = self.triggers.highlighted.min(items.len() - 1);
        let muted = cx.theme().muted_foreground;
        let accent = cx.theme().accent_foreground;
        let mut rows = Vec::with_capacity(items.len());
        for (index, item) in items.into_iter().enumerate() {
            let title_text = if item.create_new {
                format!("Create “{}”", item.title)
            } else {
                item.title.clone()
            };
            let words = v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .truncate()
                        .when(item.create_new, |d| d.text_color(accent))
                        .child(title_text),
                )
                .children(
                    item.subtitle
                        .clone()
                        .map(|sub| div().text_xs().text_color(muted).truncate().child(sub)),
                );
            let row = h_flex().w_full().gap_2().items_center().child(words);
            let q = query.clone();
            let click = cx.listener(move |view: &mut Self, _: &gpui::ClickEvent, window, cx| {
                view.accept_trigger(idx, &q, &item);
                view.selection_changed(window, cx);
            });
            rows.push(
                ListItem::new(("trigger-item", index))
                    .selected(index == highlighted)
                    .child(row)
                    .on_click(click)
                    .into_any_element(),
            );
        }
        let list = div()
            .id("trigger-menu")
            .debug_selector(|| "trigger-list".to_owned())
            .track_scroll(&self.triggers.scroll)
            .overflow_y_scroll()
            .max_h(px(280.))
            .children(rows);
        let menu = v_flex()
            .popover_style(cx)
            .occlude()
            .w(px(280.))
            .p_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(list);
        Some(popup(at, false, menu))
    }
}
