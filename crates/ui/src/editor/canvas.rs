//! The blocks as a column of rows: indented by how deep they are nested,
//! with list markers, and with the bars of the quotes and alerts they are in.

use std::collections::HashSet;

use gpui::{
    AnyElement, App, Bounds, Context, FontStyle, Hsla, MouseButton, Pixels, TextStyle, Window,
    canvas, div, point, prelude::*, px, size,
};
use gpui_component::ActiveTheme;
use lotype_core::{AlertKind, BlockColor, BlockId, Document, Pos, Role, Selection, Value, block};

use super::input::Shown;
use super::{BlockContent, EditorView};

/// Visual spacing metrics for block rows rendered by [`EditorView`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorSpacing {
    /// Vertical padding applied to the top and bottom of each block row (`px`).
    pub block_padding_y: f32,
    /// Extra top padding added above heading blocks (`px`).
    pub heading_margin_top: f32,
    /// Horizontal indentation per nesting level (`px`).
    pub indent: f32,
}

impl Default for EditorSpacing {
    fn default() -> Self {
        Self::compact()
    }
}

impl EditorSpacing {
    /// Tight spacing matching the original SDK defaults (`2px` row padding, `24px` indent).
    pub const fn compact() -> Self {
        Self {
            block_padding_y: 2.0,
            heading_margin_top: 0.0,
            indent: 24.0,
        }
    }

    /// Balanced reading/writing rhythm (`4px` row padding, `10px` heading top space).
    pub const fn comfortable() -> Self {
        Self {
            block_padding_y: 4.0,
            heading_margin_top: 10.0,
            indent: 24.0,
        }
    }

    /// Airy spacing for long-form prose (`6px` row padding, `16px` heading top space, `28px` indent).
    pub const fn relaxed() -> Self {
        Self {
            block_padding_y: 6.0,
            heading_margin_top: 16.0,
            indent: 28.0,
        }
    }
}

/// Deeper blocks go no further right, so that a peer's deep nesting
/// leaves their text room.
const DEEPEST_INDENT: usize = 16;

/// How far right a block `depth` deep is for a given per-level indent.
pub(super) fn indent_at(depth: usize, per_level: f32) -> f32 {
    per_level * depth.min(DEEPEST_INDENT) as f32
}

/// A quote or an alert around a block: how deep it is, and for an alert
/// its kind, which its colour is of.
type Bar = (usize, Option<AlertKind>);

/// A block as it is shown.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    pub block: BlockId,
    pub block_type: String,
    pub depth: usize,
    /// The number of a numbered list item, counted along its siblings.
    pub number: Option<i64>,
    /// The quotes and alerts around the block, itself included.
    pub bars: Vec<Bar>,
    /// How deep the selected block is that this one is, or is in, where
    /// one is: the selection is painted from there.
    pub selected: Option<usize>,
    /// The block is a quote or in one, so its text is italic.
    pub quoted: bool,
}

/// A block around the next one in document order.
struct Around {
    block: BlockId,
    /// It, or one around it, hides what is in it.
    hides: bool,
    selected: Option<usize>,
    quoted: bool,
    bar: Option<Bar>,
}

/// The rows of the blocks shown, in document order: every block but those
/// in a closed toggle or in a table.
pub(crate) fn rows(
    doc: &Document,
    closed: &HashSet<BlockId>,
    selected: &HashSet<BlockId>,
) -> Vec<Row> {
    let mut rows = Vec::new();
    // The blocks around the next one, outermost first.
    let mut around: Vec<Around> = Vec::new();
    // The number of the last sibling at each depth, while siblings are numbered.
    let mut numbers: Vec<Option<i64>> = Vec::new();
    for block in doc.blocks() {
        let parent = doc.parent(block).ok().flatten();
        while around
            .last()
            .is_some_and(|outer| Some(outer.block) != parent)
        {
            around.pop();
        }
        let depth = around.len();
        let block_type = doc.block_type(block).unwrap_or_default();
        numbers.resize(depth + 1, None);
        let numbered = block_type == block::NUMBERED_LIST_ITEM;
        let number = numbered
            .then(|| doc.list_number(block, numbers[depth]))
            .flatten();
        numbers[depth] = number;
        let bar = match block_type.as_str() {
            block::QUOTE => Some((depth, None)),
            block::ALERT => Some((depth, Some(doc.alert_kind(block)))),
            _ => None,
        };
        let outer = around.last();
        let hidden = outer.is_some_and(|outer| outer.hides);
        let chosen = outer
            .and_then(|outer| outer.selected)
            .or(selected.contains(&block).then_some(depth));
        let quoted = block_type == block::QUOTE || outer.is_some_and(|outer| outer.quoted);
        if !hidden {
            let outer = around.iter().filter_map(|outer| outer.bar);
            rows.push(Row {
                block,
                block_type: block_type.clone(),
                depth,
                number,
                bars: outer.chain(bar).collect(),
                selected: chosen,
                quoted,
            });
        }
        let spec = doc.schema().block_spec(&block_type);
        let toggle = spec.is_some_and(|spec| spec.role() == Role::Toggle);
        let hides = block_type == block::TABLE || toggle && closed.contains(&block);
        around.push(Around {
            block,
            hides: hidden || hides,
            selected: chosen,
            quoted,
            bar,
        });
    }
    rows
}

fn muted(cx: &App) -> Hsla {
    cx.theme().muted_foreground
}

impl EditorView {
    /// Sets the visual block spacing metrics used when rendering rows.
    pub fn with_spacing(mut self, spacing: EditorSpacing) -> Self {
        self.spacing = spacing;
        self
    }

    /// Updates the visual block spacing metrics live, invalidating cached row heights.
    pub fn set_spacing(&mut self, spacing: EditorSpacing, cx: &mut Context<Self>) {
        if self.spacing != spacing {
            self.spacing = spacing;
            self.heights.clear_heights();
            cx.notify();
        }
    }

    /// Returns the active [`EditorSpacing`] metrics.
    pub fn spacing(&self) -> EditorSpacing {
        self.spacing
    }

    /// A row's element, or `None` for a block this view does not draw.
    pub(super) fn row_element(
        &mut self,
        row: &Row,
        ai_cursor: bool,
        base: &TextStyle,
        shown: Option<&Shown>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let block = row.block;
        let doc = self.editor.document();
        // A block's own colors, which its marks go on top of, where its
        // type takes colors: code, math and diagrams have their own.
        let painted = |which| {
            let name = doc.block_color(block, which)?;
            let dark = cx.theme().mode.is_dark();
            crate::marks::color(&Value::Str(name), which == BlockColor::Background, dark)
        };
        let (ink, fill) = (painted(BlockColor::Text), painted(BlockColor::Background));
        let mut colored = base.clone();
        if let Some(ink) = ink {
            colored.color = ink;
        }
        // What a quote says, its own text and what is in it, is italic.
        if row.quoted {
            colored.font_style = FontStyle::Italic;
        }
        let base = &colored;
        let per_level = self.spacing.indent;
        let row_indent = indent_at(row.depth, per_level);
        let pad_y = self.spacing.block_padding_y;
        let pad_top = pad_y
            + if row.block_type == block::HEADING {
                self.spacing.heading_margin_top
            } else {
                0.0
            };
        let custom = self.block_views.get(&row.block_type).cloned();
        let content = match row.block_type.as_str() {
            _ if let Some(view) = custom => {
                // A type only a peer knows holds no text here.
                let holds = self.editor.document().text_len(block).is_ok();
                let text = match holds {
                    true => Some(
                        self.block_text(block, base, shown, window, cx)?
                            .into_any_element(),
                    ),
                    false => None,
                };
                let view_handle = cx.entity();
                let editable = self.ai.session.is_none();
                let editing = self.is_editing_block(block);
                let document = self.document_of(block);
                div().child(view(
                    BlockContent {
                        block,
                        document,
                        text,
                        view: view_handle,
                        editable,
                        editing,
                    },
                    window,
                    cx,
                ))
            }
            block::DIVIDER => {
                let line = div().h(px(1.)).w_full().bg(cx.theme().border);
                div().h(px(17.)).w_full().flex().items_center().child(line)
            }
            // Where printing starts a new page: dashed, and named, as word
            // processors draw it, so it is not taken for a divider.
            block::PAGE_BREAK => {
                // GPUI draws no dashed border on one side alone.
                let ink = muted(cx);
                let dashes = || {
                    let paint =
                        move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut App| {
                            let y = bounds.center().y;
                            let mut x = bounds.left();
                            while x < bounds.right() {
                                let dash = Bounds::new(point(x, y), size(px(4.), px(1.)));
                                window.paint_quad(gpui::fill(dash, ink));
                                x += px(8.);
                            }
                        };
                    canvas(|_, _, _| (), paint).flex_1().h(px(1.))
                };
                let label = div()
                    .px_2()
                    .text_size(px(11.))
                    .text_color(ink)
                    .child("Page break");
                let row = div().h(px(17.)).w_full().flex().items_center();
                row.child(dashes()).child(label).child(dashes())
            }
            block::IMAGE | block::FILE => div().child(self.media_block(block, cx)?),
            block::ALERT => div().pl(px(per_level)).child(self.alert_title(block, cx)),
            block::TABLE => div().child(self.table_grid(block, base, shown, window, cx)?),
            block::QUOTE => div()
                .pl(px(per_level))
                .child(self.block_text(block, base, shown, window, cx)?),
            _ if doc.role(block) == Role::Code => div()
                .w_full()
                .p_2()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(self.block_text(block, base, shown, window, cx)?),
            _ => self.block_text(block, base, shown, window, cx)?,
        };
        let bars = row.bars.iter().map(|(depth, kind)| {
            let color = match kind {
                Some(kind) => self.alert_bar(*kind, cx),
                None => cx.theme().border,
            };
            let left = px(indent_at(*depth, per_level) + 2.);
            let bar = div().absolute().top_0().bottom_0().left(left).w(px(3.));
            bar.bg(color)
        });
        // Over the block's own colors, as the text selection is.
        // From the selected block's indent, so that it and what is in it
        // read as one, with an edge on the left that marks it.
        let selected = row.selected.map(|depth| {
            let overlay = div().absolute().top_0().bottom_0().right_0();
            let overlay = overlay.left(px(indent_at(depth, per_level)));
            let edge = cx.theme().primary;
            overlay
                .bg(super::paint::selection_color(cx))
                .border_l_2()
                .border_color(edge)
        });
        let row_element = div()
            .relative()
            .flex()
            .items_start()
            .pt(px(pad_top))
            .pb(px(pad_y))
            .pl(px(row_indent))
            .children(bars)
            .children(self.side_menu(row.block, row_indent, cx))
            .children(self.drop_line(row.block, row_indent, cx))
            .children(self.marker(row, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .rounded_sm()
                    .when_some(fill, |content, fill| content.bg(fill))
                    .child(content),
            )
            .children(selected)
            .children((!self.measuring).then(|| self.boxes.track(row.block)))
            .children(ai_cursor.then(|| super::ai_bar::cursor(cx)))
            // A draft's blocks are read-only even while its AI controls are interactive.
            .children((self.ai.session.is_some() && !self.measuring).then(|| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-super::side_menu::GUTTER))
                    .right_0()
                    .block_mouse_except_scroll()
            }));
        Some(row_element.into_any_element())
    }

    /// The bullet, number, box or arrow before a list item.
    fn marker(&self, row: &Row, cx: &mut Context<Self>) -> Option<AnyElement> {
        let block = row.block;
        let slot = div()
            .w(px(self.spacing.indent))
            .flex_none()
            .flex()
            .justify_center();
        let toggle = self.editor.document().role(block) == Role::Toggle;
        let marker = match row.block_type.as_str() {
            _ if toggle => {
                let open = !self.closed.contains(&block);
                let click = cx.listener(move |view: &mut Self, _: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if !view.closed.remove(&block) {
                        view.close(block);
                    }
                    cx.notify();
                });
                let arrow = div().cursor_pointer().child(if open { "▾" } else { "▸" });
                slot.text_color(muted(cx))
                    .child(arrow.on_mouse_down(MouseButton::Left, click))
            }
            block::BULLET_LIST_ITEM => slot.child("•"),
            block::NUMBERED_LIST_ITEM => slot.child(format!("{}.", row.number.unwrap_or(1))),
            block::CHECK_LIST_ITEM => {
                let checked = self.editor.document().is_checked(block);
                let mut check = div()
                    .mt(px(4.))
                    .size(px(14.))
                    .rounded_sm()
                    .border_1()
                    .border_color(muted(cx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.))
                    .cursor_pointer();
                // Checked, in the theme's blue, as a task list is.
                if checked {
                    let theme = cx.theme();
                    check = check
                        .bg(theme.blue)
                        .border_color(theme.blue)
                        .text_color(theme.background)
                        .child("✓");
                }
                let click = cx.listener(move |view: &mut Self, _: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if view.ai.session.is_none() {
                        view.editor.set_checked(block, !checked).ok();
                        cx.notify();
                    }
                });
                slot.child(check.on_mouse_down(MouseButton::Left, click))
            }
            _ => return None,
        };
        Some(marker.into_any_element())
    }

    /// Closes a toggle, taking the selection out of what it hides.
    fn close(&mut self, toggle: BlockId) {
        self.closed.insert(toggle);
        let doc = self.editor.document();
        let hidden = |block: &BlockId| {
            let mut at = doc.parent(*block).ok().flatten();
            while let Some(parent) = at {
                if parent == toggle {
                    return true;
                }
                at = doc.parent(parent).ok().flatten();
            }
            false
        };
        let end = Pos::new(toggle, doc.text_len(toggle).unwrap_or(0));
        let taken = match self.editor.selection() {
            Some(Selection::Text { anchor, head })
                if hidden(&anchor.block) || hidden(&head.block) =>
            {
                Selection::caret(end)
            }
            // A cell is in its row, which is in the table the toggle hides.
            Some(Selection::Cells { anchor, head }) if hidden(anchor) || hidden(head) => {
                Selection::caret(end)
            }
            Some(Selection::Blocks(blocks)) if blocks.iter().any(hidden) => {
                self.block_range = Some((toggle, toggle));
                Selection::Blocks(vec![toggle])
            }
            _ => return,
        };
        self.editor.set_selection(Some(taken)).ok();
    }

    /// Opens the toggles around the selection, so that it stays in sight.
    pub(super) fn open_around_selection(&mut self) {
        let doc = self.editor.document();
        let inner = match self.editor.selection() {
            Some(Selection::Text { anchor, head }) => vec![anchor.block, head.block],
            Some(Selection::Blocks(blocks)) => blocks.clone(),
            _ => Vec::new(),
        };
        for block in inner {
            let mut at = doc.parent(block).ok().flatten();
            while let Some(block) = at {
                self.closed.remove(&block);
                at = doc.parent(block).ok().flatten();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use lotype_core::test_support::build;
    use lotype_core::{blocks, bullet, p};

    use super::*;

    #[test]
    fn rows_are_nested_numbered_and_hidden_in_closed_toggles() {
        let (mut doc, _) = build(blocks![p!["one", bullet!["child"]], p!["two"]]);
        let blocks = doc.blocks();
        let (one, child, two) = (blocks[0], blocks[1], blocks[2]);
        let quote = doc.insert_block(None, 1, block::QUOTE).unwrap();
        let first = doc
            .insert_block(Some(quote), 0, block::NUMBERED_LIST_ITEM)
            .unwrap();
        let second = doc
            .insert_block(Some(quote), 1, block::NUMBERED_LIST_ITEM)
            .unwrap();
        doc.set_attr(first, lotype_core::attr::START, 3).unwrap();
        let toggle = doc.insert_block(None, 2, block::TOGGLE_LIST_ITEM).unwrap();
        let inside = doc.insert_block(Some(toggle), 0, block::PARAGRAPH).unwrap();

        let shown = |closed: &HashSet<BlockId>| {
            let rows = rows(&doc, closed, &HashSet::new());
            rows.iter()
                .map(|row| (row.block, row.depth, row.number, row.bars.len()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            shown(&HashSet::new()),
            [
                (one, 0, None, 0),
                (child, 1, None, 0),
                (quote, 0, None, 1),
                (first, 1, Some(3), 1),
                (second, 1, Some(4), 1),
                (toggle, 0, None, 0),
                (inside, 1, None, 0),
                (two, 0, None, 0),
            ]
        );
        // A quote's text and what is in it are italic, and nothing after it.
        let quoted: Vec<_> = rows(&doc, &HashSet::new(), &HashSet::new())
            .iter()
            .filter(|row| row.quoted)
            .map(|row| row.block)
            .collect();
        assert_eq!(quoted, [quote, first, second]);
        let closed = HashSet::from([toggle]);
        assert!(!shown(&closed).iter().any(|row| row.0 == inside));
    }
}
