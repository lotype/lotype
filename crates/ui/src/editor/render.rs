//! A block's text as an element: its spans as text runs, its atoms drawn
//! by their views, and text being composed underlined in place.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, CursorStyle, Div, Entity, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Styled, TextStyle, UnderlineStyle, Window,
    div, px, rems,
};
use gpui_component::ActiveTheme;
use lotype_core::{Align, Atom, BlockId, Content, Document, Role, Selection, Span, block};

use super::EditorView;

/// Renders an optional header above the document blocks inside the scroll canvas.
pub(super) type HeaderView = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// Context passed to an interactive inline atom view.
pub struct AtomContent<'a> {
    /// The block containing this atom.
    pub block: BlockId,
    /// UTF-8 byte offset of this atom's `OBJECT` character in `block` within `document`.
    pub offset: usize,
    /// The atom's type and scalar attributes.
    pub atom: &'a Atom,
    /// The document, to read surrounding content or attributes from.
    pub document: &'a Document,
    pub(crate) view: Entity<EditorView>,
    pub(crate) editable: bool,
    pub(crate) text_style: TextStyle,
}

impl AtomContent<'_> {
    /// Handle to the owning [`EditorView`], for controls that edit or remove this atom.
    pub fn view(&self) -> &Entity<EditorView> {
        &self.view
    }

    /// Whether interactive atom controls should allow edits (`false` during AI
    /// preview or active IME composition).
    pub fn is_editable(&self) -> bool {
        self.editable
    }

    /// Effective text style at this atom's position (including heading size,
    /// block colors, quote italics, and inline marks).
    pub fn text_style(&self) -> &TextStyle {
        &self.text_style
    }
}

/// Rendered inline atom element with an optional typographic baseline.
pub struct RenderedAtom {
    /// The element drawn in place of the atom character.
    pub element: AnyElement,
    /// Distance from the element's top edge down to its typographic baseline.
    /// When `None`, the atom is vertically centered on the line.
    pub baseline: Option<Pixels>,
}

impl RenderedAtom {
    /// Wraps `element` with default vertical centering.
    pub fn new(element: AnyElement) -> Self {
        Self {
            element,
            baseline: None,
        }
    }

    /// Sets the distance from the element's top edge down to its typographic baseline.
    pub fn with_baseline(mut self, baseline: Pixels) -> Self {
        self.baseline = Some(baseline);
        self
    }
}

/// What an empty paragraph says while the caret is in it.
const PLACEHOLDER: &str = "Type '/' for blocks, or just write";
const AI_PLACEHOLDER: &str = "Type '/' for blocks, Space for AI, or just write";
use super::ai_review::Mark;
use super::input::Shown;
use crate::marks::{CODE_FONT, Inks, apply_highlights, span_text_style, text_runs};
use crate::text_el::TextElement;

/// The row of a document with no blocks: where writing starts, as the first
/// click, key or text makes it a paragraph.
pub(super) fn empty_document(has_ai: bool, padding_y: f32, cx: &App) -> AnyElement {
    div()
        .py(px(padding_y))
        .text_color(cx.theme().muted_foreground)
        .debug_selector(|| "empty-document".to_owned())
        .child(if has_ai { AI_PLACEHOLDER } else { PLACEHOLDER })
        .into_any_element()
}

impl EditorView {
    /// Sets an optional header element rendered at the top of the scrollable
    /// editor canvas so it scrolls naturally with the document blocks.
    ///
    /// Clicks inside the header do not move the editor caret or start selection.
    pub fn with_header(
        mut self,
        render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.header_view = Some(Rc::new(render));
        self
    }

    pub(super) fn header_element(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let header = self.header_view.as_ref()?;
        let content = header(window, cx);
        Some(
            div()
                .flex_none()
                .w_full()
                .cursor(CursorStyle::Arrow)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content)
                .into_any_element(),
        )
    }

    pub(super) fn block_text(
        &mut self,
        block: BlockId,
        base: &TextStyle,
        shown: Option<&Shown>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let doc = self.document_of(block);
        let block_type = doc.block_type(block).ok()?;
        let spec = doc.schema().block_spec(&block_type)?;
        if spec.content() != Content::Inline {
            return None;
        }
        let review = self.ai_review_spans(block);
        // Where the lines go in their room, for a type that takes a style.
        let align = match doc.alignment(block) {
            Align::Left => 0.,
            Align::Center => 0.5,
            Align::Right => 1.,
        };
        let mut style = base.clone();
        let mut line = div();
        match block_type.as_str() {
            block::HEADING => {
                let level = doc.heading_level(block);
                let sizes = [2.0, 1.5, 1.25, 1.125, 1.0];
                let size = rems(sizes[level as usize - 1]);
                // The text takes its size from the element around it.
                line = line.text_size(size);
                style.font_size = size.into();
                style.font_weight = FontWeight::BOLD;
            }
            _ if doc.role(block) == Role::Code => style.font_family = CODE_FONT.into(),
            _ => {}
        }
        let shown_here = shown.filter(|shown| shown.block == block);
        let (spans, composed, marks) = match (shown_here, review) {
            (Some(shown), _) => {
                let (spans, composed) = self.composed_spans(shown)?;
                (spans, composed, None)
            }
            (None, Some((spans, marks))) => (spans, None, Some(marks)),
            (None, None) => (doc.spans(block).ok()?, None, None),
        };
        let inks = Inks {
            link: cx.theme().link,
            code: cx.theme().muted,
            dark: cx.theme().mode.is_dark(),
        };
        let mut runs = text_runs(&spans, &style, inks);
        let text: String = spans.iter().map(|span| span.text.as_str()).collect();
        let decoration = if marks.is_none() {
            let decorator = self.text_decorators.get(&block_type).cloned();
            let editing = self.is_editing_block(block);
            decorator.map(|decorate| {
                let doc = self.document_of(block);
                decorate(block, doc, &text, editing, window, cx)
            })
        } else {
            None
        };
        // Text being composed is underlined, and is a span of its own; mark it
        // before `apply_highlights` so merging equal-colored tokens cannot
        // swallow or widen the preedit underline.
        let mut at = 0;
        for run in &mut runs {
            if composed.as_ref().is_some_and(|range| range.contains(&at)) {
                run.underline = Some(UnderlineStyle {
                    color: None,
                    thickness: px(1.),
                    wavy: false,
                });
            }
            at += run.len;
        }
        if let Some(decoration) = &decoration {
            runs = apply_highlights(&text, runs, &decoration.highlights);
        }
        if let Some(marks) = &marks {
            super::ai_review::mark_runs(&mut runs, marks, cx);
        }
        let struck = self.ai_is_struck(block);
        let mut atoms = Vec::new();
        let mut at = 0;
        let mut doc_at = 0;
        for span in &spans {
            let span_len = span.text.len();
            let is_removed = !struck
                && marks.as_ref().is_some_and(|marks| {
                    marks
                        .iter()
                        .any(|(range, mark)| *mark == Mark::Removed && range.contains(&at))
                });
            let doc_offset = match shown_here {
                Some(shown) => shown.to_doc(at),
                None => doc_at,
            };
            if let Some(atom) = &span.atom {
                let atom_style = span_text_style(span, &style, inks);
                let rendered = self.atom_element(block, doc_offset, atom, atom_style, window, cx);
                atoms.push((at..at + span_len, rendered.element, rendered.baseline));
            }
            at += span_len;
            if !is_removed {
                doc_at += span_len;
            }
        }
        let mut element = TextElement::new(text.into(), runs, atoms).align(align);
        if let Some(decoration) = decoration {
            element = element.decorate(decoration);
        }
        if !self.measuring {
            self.layouts.insert(block, element.layout().clone());
            if marks.is_some() {
                self.ai.diffed.insert(block);
            }
        }
        let line = line.relative().child(element);
        Some(match self.placeholder(block, &block_type, window, cx) {
            Some(placeholder) => line.child(placeholder),
            None => line,
        })
    }

    /// What an empty paragraph says while the caret is in it.
    fn placeholder(
        &self,
        block: BlockId,
        block_type: &str,
        window: &Window,
        cx: &App,
    ) -> Option<Div> {
        let caret = match self.editor.selection() {
            Some(Selection::Text { anchor, head }) => anchor == head && head.block == block,
            _ => false,
        };
        let text = self.editor.document().schema().text_block();
        let shown = caret
            && text == Some(block_type)
            && self
                .editor
                .document()
                .text_len(block)
                .is_ok_and(|len| len == 0)
            && self.composition.is_none()
            && self.focus.is_focused(window);
        let placeholder = div()
            .absolute()
            .top_0()
            .left_0()
            .whitespace_nowrap()
            .text_color(cx.theme().muted_foreground)
            .debug_selector(|| "placeholder".to_owned())
            .child(if self.has_ai() {
                AI_PLACEHOLDER
            } else {
                PLACEHOLDER
            });
        shown.then_some(placeholder)
    }

    /// The spans of a block with text being composed in it, which has the
    /// marks typed text would get, and where that text is.
    fn composed_spans(&self, shown: &Shown) -> Option<(Vec<Span>, Option<Range<usize>>)> {
        let doc = self.document_of(shown.block);
        let Some(marked) = shown.marked.clone() else {
            return Some((doc.spans(shown.block).ok()?, None));
        };
        let after = shown.text.len() - marked.end;
        let len = doc.text_len(shown.block).ok()?;
        let mut spans = doc.spans_in(shown.block, 0..marked.start).ok()?;
        let marks = self.editor.active_marks().unwrap_or_default();
        spans.push(Span::new(&shown.text[marked.clone()], marks));
        spans.extend(doc.spans_in(shown.block, len - after..len).ok()?);
        Some((spans, Some(marked)))
    }

    fn atom_element(
        &self,
        block: BlockId,
        offset: usize,
        atom: &Atom,
        text_style: TextStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> RenderedAtom {
        if let Some(view) = self.atom_views.get(&atom.name).cloned() {
            let content = AtomContent {
                block,
                offset,
                atom,
                document: self.document_of(block),
                view: cx.entity(),
                editable: self.ai.session.is_none() && self.composition.is_none(),
                text_style,
            };
            return view(content, window, cx);
        }
        let spec = self.editor.document().schema().inline_spec(&atom.name);
        let text = spec.map_or_else(|| atom.name.clone(), |spec| spec.text(atom));
        let chip = div()
            .px_1()
            .rounded_sm()
            .bg(cx.theme().secondary)
            .child(text);
        RenderedAtom::new(chip.into_any_element())
    }

    /// Whether an active text selection currently touches `block`.
    pub(super) fn is_editing_block(&self, block: BlockId) -> bool {
        if self.ai.session.is_some() {
            return false;
        }
        let Some(Selection::Text { anchor, head }) = self.editor.selection() else {
            return false;
        };
        if anchor.block == block || head.block == block {
            return true;
        }
        let mut from = None;
        let mut to = None;
        let mut current = None;
        for (idx, &id) in self.order.iter().enumerate() {
            if id == anchor.block {
                from = Some(idx);
            }
            if id == head.block {
                to = Some(idx);
            }
            if id == block {
                current = Some(idx);
            }
        }
        match (from, to, current) {
            (Some(a), Some(b), Some(c)) => c >= a.min(b) && c <= a.max(b),
            _ => false,
        }
    }
}
