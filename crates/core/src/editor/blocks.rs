use super::{Editor, keep_live_selection, text_selection};
use crate::attrs::{BLOCK_STYLE, mark};
use crate::{
    Atom, BlockId, Content, Document, Error, OBJECT, Pos, Result, Role, Selection, Span, Value,
};

impl Editor {
    /// Turns the blocks of the selection into `block_type`, with these
    /// attributes and no others. A block stays as it is when it cannot
    /// become that: when one of the two holds text and the other does not,
    /// when it has children and the type takes none, or when its own type
    /// is unknown here.
    pub fn set_block(&mut self, block_type: &str, attrs: &[(String, Value)]) -> Result<()> {
        let blocks = self.selected_blocks()?;
        self.apply(|doc, selection| {
            let (holds_text, nests, styled) = {
                let spec = doc.schema().block_spec(block_type);
                let spec = spec.ok_or_else(|| Error::UnknownBlockType(block_type.to_owned()))?;
                let content = spec.content() == Content::Inline;
                (content, spec.allows_children(), spec.takes_style())
            };
            for block in blocks {
                let fits = doc.spec(block).is_ok()
                    && !doc.is_table_part(block)
                    && doc.text_len(block).is_ok() == holds_text
                    && (nests || doc.children(Some(block))?.is_empty());
                if !fits {
                    continue;
                }
                // Only what changes, so that asking for what a block already
                // is makes no undo step. Its style stays, as BlockNote keeps
                // it, where the type takes one; and a block of that type
                // already keeps all its attributes, as a checked item does.
                let same = doc.block_type(block)? == block_type;
                for key in doc.attrs(block)?.into_keys().filter(|_| !same) {
                    let style = styled && BLOCK_STYLE.contains(&key.as_str());
                    if !attrs.iter().any(|(kept, _)| *kept == key) && !style {
                        doc.remove_attr(block, &key)?;
                    }
                }
                doc.set_block_type(block, block_type)?;
                for (key, value) in attrs {
                    doc.set_attr(block, key, value.clone())?;
                }
            }
            Ok(keep_live_selection(doc, selection))
        })
    }

    /// Moves the selected blocks one step up or down the page, in the order
    /// blocks are read, as one undo step: past the sibling before or after
    /// them, into the end or start of that sibling's children where it has
    /// some, or out before or after their parent where they are at its edge.
    /// Blocks that cannot go there stay.
    pub fn move_blocks(&mut self, up: bool) -> Result<()> {
        let blocks = self.selected_blocks()?;
        self.apply(|doc, selection| {
            let outermost = doc.outermost(&blocks)?;
            let edge = if up {
                outermost.first()
            } else {
                outermost.last()
            };
            let Some(&edge) = edge else {
                return Ok(selection.cloned());
            };
            let parent = doc.parent(edge)?;
            let siblings = doc.children(parent)?;
            let at = doc.index_of(edge)?;
            let beside = if up { at.checked_sub(1) } else { Some(at + 1) };
            let beside = beside.and_then(|at| siblings.get(at).copied());
            // The block to go next to, and whether after it.
            let (target, after) = match beside {
                Some(sibling) => {
                    // A table's rows are its own, and a heading goes in no block.
                    let top = outermost
                        .iter()
                        .any(|block| doc.spec(*block).is_ok_and(|spec| spec.is_top_level()));
                    let children = if top || doc.is_table_part(sibling) {
                        Vec::new()
                    } else {
                        doc.children(Some(sibling))?
                    };
                    match (up, children.first(), children.last()) {
                        (true, _, Some(&last)) => (last, true),
                        (false, Some(&first), _) => (first, false),
                        _ => (sibling, !up),
                    }
                }
                None => match parent {
                    Some(parent) => (parent, !up),
                    None => return Ok(selection.cloned()),
                },
            };
            // In order, each after the one before when they go after, or when
            // moving the previous block emptied and removed the target alert.
            let mut target = target;
            let mut after = after;
            for block in outermost {
                match doc.move_block_next_to(block, target, after) {
                    Ok(()) => {
                        if after || !doc.contains(target) {
                            target = block;
                            after = true;
                        }
                    }
                    Err(
                        Error::TopLevelOnly(_)
                        | Error::TooDeep
                        | Error::TablePart
                        | Error::CyclicMove,
                    ) => {}
                    Err(error) => return Err(error),
                }
            }
            Ok(keep_live_selection(doc, selection))
        })
    }

    /// Nests the selected blocks under the block before them, as Tab does.
    /// Blocks that cannot go there stay.
    pub fn indent(&mut self) -> Result<()> {
        self.shift(false, Document::indent_block)
    }

    /// Moves the selected blocks out of their parent, as Shift-Tab does.
    /// Blocks that cannot leave stay.
    pub fn outdent(&mut self) -> Result<()> {
        self.shift(true, Document::outdent_block)
    }

    fn shift(
        &mut self,
        backward: bool,
        shift: fn(&mut Document, BlockId) -> Result<bool>,
    ) -> Result<()> {
        let blocks = self.selected_blocks()?;
        self.apply(|doc, selection| {
            // A block inside another selected block moves with that one.
            let mut outermost = doc.outermost(&blocks)?;
            // Moving out starts at the end: a block that takes no children
            // cannot leave while a sibling still follows it.
            if backward {
                outermost.reverse();
            }
            let around: Vec<_> = outermost.iter().map(|block| doc.parent(*block)).collect();
            for block in outermost {
                shift(doc, block)?;
            }
            // An alert whose blocks all left goes.
            for parent in around {
                doc.remove_if_emptied(parent?)?;
            }
            Ok(keep_live_selection(doc, selection))
        })
    }

    /// Inserts an atom in place of the selection, as a step of its own,
    /// with the marks typed text would get there.
    pub fn insert_atom(&mut self, atom: Atom) -> Result<()> {
        let (anchor, head) = text_selection(self.selection.as_ref())?;
        let mut marks = self.active_marks()?;
        self.doc.fit_mark_map(&mut marks);
        let span = Span::atom(atom, marks);
        self.apply(|doc, _| {
            let caret = doc.delete_range(anchor, head)?;
            doc.insert_spans(caret.block, caret.offset, std::slice::from_ref(&span))?;
            let end = Pos::new(caret.block, caret.offset + OBJECT.len_utf8());
            Ok(Some(Selection::caret(end)))
        })
    }

    /// Replaces the inline atom at `at` with `atom`, preserving its marks, as
    /// one undo step. Places the caret immediately after the atom.
    pub fn replace_atom(&mut self, at: Pos, atom: Atom) -> Result<()> {
        self.doc.check_pos(at)?;
        let end = at
            .offset
            .checked_add(OBJECT.len_utf8())
            .ok_or(Error::InvalidRange {
                start: at.offset,
                end: usize::MAX,
            })?;
        let spans = self.doc.spans_in(at.block, at.offset..end)?;
        let Some(existing) = spans.first().filter(|span| span.atom.is_some()) else {
            return Err(Error::InvalidRange {
                start: at.offset,
                end,
            });
        };
        let mut marks = existing.marks.clone();
        self.doc.fit_mark_map(&mut marks);
        let span = Span::atom(atom, marks);
        self.apply(|doc, _| {
            doc.delete_text(at.block, at.offset..end)?;
            doc.insert_spans(at.block, at.offset, std::slice::from_ref(&span))?;
            Ok(Some(Selection::caret(Pos::new(at.block, end))))
        })
    }

    /// Removes the inline atom at `at`, as one undo step, placing the caret at `at`.
    pub fn remove_atom(&mut self, at: Pos) -> Result<()> {
        self.doc.check_pos(at)?;
        let end = at
            .offset
            .checked_add(OBJECT.len_utf8())
            .ok_or(Error::InvalidRange {
                start: at.offset,
                end: usize::MAX,
            })?;
        let spans = self.doc.spans_in(at.block, at.offset..end)?;
        if !spans.first().is_some_and(|span| span.atom.is_some()) {
            return Err(Error::InvalidRange {
                start: at.offset,
                end,
            });
        }
        self.apply(|doc, _| {
            doc.delete_text(at.block, at.offset..end)?;
            Ok(Some(Selection::caret(at)))
        })
    }

    /// Inserts pasted plain text, as a step of its own and as it is: no
    /// input rule reads it. A web or mail address becomes a link: on the
    /// selected text when there is some, and else as text of its own.
    pub fn paste_text(&mut self, text: &str) -> Result<()> {
        let (anchor, head) = text_selection(self.selection.as_ref())?;
        let address = text.trim();
        let links = is_address(address) && self.doc.mark_spec(mark::LINK).is_ok();
        let selected = !self.doc.segments(anchor, head)?.is_empty();
        let mut marks = self.active_marks()?;
        self.doc.fit_mark_map(&mut marks);
        if links {
            marks.insert(mark::LINK.to_owned(), Value::from(address));
        }
        self.apply(|doc, selection| {
            if links && selected {
                doc.mark_range(anchor, head, mark::LINK, address)?;
                return Ok(selection.cloned());
            }
            let text = if links { address } else { text }.to_owned();
            let caret = doc.delete_range(anchor, head)?;
            let end = Pos::new(caret.block, caret.offset + text.len());
            doc.insert_spans(caret.block, caret.offset, &[Span::new(text, marks)])?;
            Ok(Some(Selection::caret(end)))
        })
    }

    /// Inserts pasted Markdown, as [`Self::paste_document`] does.
    pub fn paste_markdown(&mut self, markdown: &str) -> Result<()> {
        let mut pasted = Document::new(self.doc.schema().clone());
        pasted.insert_markdown(None, 0, markdown)?;
        self.paste_document(&pasted)
    }

    /// Inserts `text` as a fenced block when it is a single Markdown fenced
    /// block whose tag is registered with
    /// [`crate::BlockSpec::written_as_fence`], returning `true` when handled.
    /// Supports both text carets/ranges and whole-block selections
    /// (`Selection::Blocks`); inside a code block or table cell, returns
    /// `false` so callers fall back to [`Self::paste_text`].
    pub fn paste_fenced(&mut self, text: &str) -> Result<bool> {
        if !is_single_fenced_block(self.doc.schema(), text) {
            return Ok(false);
        }
        match self.selection.clone() {
            Some(Selection::Text { anchor, head }) => {
                let (start, _) = self.doc.ordered(anchor, head)?;
                if start.block.column().is_some() || self.doc.role(start.block) == Role::Code {
                    return Ok(false);
                }
                let mut pasted = Document::new(self.doc.schema().clone());
                pasted.insert_markdown(None, 0, text)?;
                self.paste_document_inner(&pasted, true)?;
                Ok(true)
            }
            Some(Selection::Blocks(blocks)) => {
                if blocks.is_empty() || blocks.iter().any(|block| self.doc.is_table_part(*block)) {
                    return Ok(false);
                }
                let mut pasted = Document::new(self.doc.schema().clone());
                pasted.insert_markdown(None, 0, text)?;
                self.paste_after_blocks(blocks, &pasted)
            }
            _ => Ok(false),
        }
    }

    pub(super) fn paste_after_blocks(
        &mut self,
        blocks: Vec<BlockId>,
        pasted: &Document,
    ) -> Result<bool> {
        let Some(&after) = blocks.last() else {
            return Ok(false);
        };
        if blocks.iter().any(|block| self.doc.is_table_part(*block)) {
            return Ok(false);
        }
        self.apply(|doc, _| {
            let parent = doc.parent(after)?;
            let index = doc.index_of(after)? + 1;
            let inserted = doc.insert_document(parent, index, pasted)?;
            for block in &inserted {
                if doc.spec(*block)?.is_top_level() {
                    doc.lift_to_top(*block)?;
                }
            }
            let next = if inserted.is_empty() {
                Selection::Blocks(blocks)
            } else {
                Selection::Blocks(inserted)
            };
            Ok(Some(next))
        })?;
        Ok(true)
    }

    /// Inserts the blocks of a pasted document, as a step of its own, as
    /// ProseMirror pastes a slice: a single paragraph goes into the text at
    /// the caret, and blocks go between the two halves of the block at the
    /// caret, with the first joining the text before the caret when it is a
    /// paragraph and the text after the caret joining the last. Whole-block
    /// selections insert the pasted blocks right after the last selected
    /// block. Code and table cells take the pasted text as plain text. What
    /// the schema lacks is left out, as [`Document::insert_document`] leaves it.
    pub fn paste_document(&mut self, pasted: &Document) -> Result<()> {
        self.paste_document_inner(pasted, false)
    }

    fn paste_document_inner(&mut self, pasted: &Document, select_code: bool) -> Result<()> {
        if let Some(Selection::Blocks(blocks)) = self.selection.clone() {
            return match self.paste_after_blocks(blocks, pasted)? {
                true => Ok(()),
                false => Err(Error::NoSelection),
            };
        }
        let (anchor, head) = text_selection(self.selection.as_ref())?;
        let top = pasted.children(None)?;
        let (start, _) = self.doc.ordered(anchor, head)?;
        let plain = start.block.column().is_some() || self.doc.role(start.block) == Role::Code;
        let text = pasted.schema().text_block();
        let paragraph = |block| -> Result<bool> {
            Ok(
                text.is_some_and(|text| pasted.block_type(block).is_ok_and(|kind| kind == text))
                    && pasted.children(Some(block))?.is_empty(),
            )
        };
        let single_paragraph = top.len() == 1 && paragraph(top[0])?;
        let mut spans = match top[..] {
            _ if plain => {
                let marks = self.active_marks()?;
                vec![Span::new(pasted.to_plain_text(), marks)]
            }
            [only] if single_paragraph => pasted.spans(only)?,
            _ => Vec::new(),
        };
        self.doc.fit_marks(&mut spans);
        if plain || top.is_empty() || single_paragraph {
            return self.apply(|doc, _| {
                let caret = doc.delete_range(anchor, head)?;
                doc.insert_spans(caret.block, caret.offset, &spans)?;
                let len: usize = spans.iter().map(|span| span.text.len()).sum();
                Ok(Some(Selection::caret(Pos::new(
                    caret.block,
                    caret.offset + len,
                ))))
            });
        }
        let first_kept = top.iter().copied().find(|&block| {
            let Ok(kind) = pasted.block_type(block) else {
                return false;
            };
            if kind == crate::block::TABLE {
                let has = |name| self.doc.schema().block_spec(name).is_some();
                has(crate::block::TABLE)
                    && has(crate::block::TABLE_ROW)
                    && has(crate::block::TABLE_CELL)
            } else {
                self.doc.schema().block_spec(&kind).is_some() && !pasted.is_table_part(block)
            }
        });
        let first_joins = first_kept.map(paragraph).transpose()?.unwrap_or(false);
        self.apply(|doc, _| {
            let caret = doc.delete_range(anchor, head)?;
            let tail = doc.split_block(caret)?.block;
            let parent = doc.parent(caret.block)?;
            let inserted = doc.insert_document(parent, doc.index_of(caret.block)? + 1, pasted)?;
            // A heading pasted into a nest comes out of it where it reads.
            for block in &inserted {
                if doc.spec(*block)?.is_top_level() {
                    doc.lift_to_top(*block)?;
                }
            }
            // Nothing the schema takes: the block is whole again.
            if inserted.is_empty() {
                let caret = doc.merge_backward(tail)?.unwrap_or(caret);
                return Ok(Some(Selection::caret(caret)));
            }
            if first_joins {
                doc.merge_backward(inserted[0])?;
            } else if doc.text_len(caret.block)? == 0 {
                doc.remove_block(caret.block)?;
                doc.remove_if_emptied(parent)?;
            }
            // The text after the caret joins the last pasted block, unless
            // that holds no text (as a divider does) or is a code block with
            // non-empty trailing text that must stay in its own block.
            let last = doc.prev_block(tail)?;
            let tail_empty = doc.text_len(tail)? == 0 && doc.children(Some(tail))?.is_empty();
            let joins = last.is_some_and(|last| {
                doc.text_len(last).is_ok() && (tail_empty || doc.role(last) != Role::Code)
            });
            let caret = match joins {
                true => doc.merge_backward(tail)?.unwrap_or(Pos::new(tail, 0)),
                false => Pos::new(tail, 0),
            };
            if select_code && doc.role(caret.block) == Role::Code {
                Ok(Some(Selection::Blocks(vec![caret.block])))
            } else {
                Ok(Some(Selection::caret(caret)))
            }
        })
    }

    /// Gives the selected blocks the attribute `key`, or takes it off them
    /// for `None`, as one undo step, as a toolbar sets their alignment. A
    /// block whose type takes no style gets none of `text_color`,
    /// `background_color` or `text_alignment`.
    pub fn set_block_attr(&mut self, key: &str, value: Option<Value>) -> Result<()> {
        let blocks = self.selected_blocks()?;
        self.apply(|doc, selection| {
            for block in blocks {
                let styled = doc.spec(block).is_ok_and(|spec| spec.takes_style());
                if doc.is_table_part(block) || BLOCK_STYLE.contains(&key) && !styled {
                    continue;
                }
                match &value {
                    Some(value) => doc.set_attr(block, key, value.clone())?,
                    None => doc.remove_attr(block, key)?,
                }
            }
            Ok(selection.cloned())
        })
    }

    /// Enter in a toggle list item, which a view opens and closes. In an
    /// open one, the text after the caret goes into a paragraph, the first
    /// block in it; in a closed one, into a toggle after it, and what it
    /// hides stays in it. Elsewhere it is [`Self::split_block`].
    pub fn split_toggle(&mut self, open: bool) -> Result<()> {
        // A selection that starts elsewhere ends up there, where Enter is Enter.
        let (anchor, head) = text_selection(self.selection.as_ref())?;
        let start = self.doc.ordered(anchor, head)?.0.block;
        if self.doc.role(start) != Role::Toggle {
            return self.split_block();
        }
        if self.leave_list()? {
            return Ok(());
        }
        self.apply(|doc, selection| {
            let (anchor, head) = text_selection(selection)?;
            let caret = doc.delete_range(anchor, head)?;
            let block = caret.block;
            let new = if open {
                doc.create_block(Some(block), 0, &doc.text_block()?)?
            } else {
                let after = doc.index_of(block)? + 1;
                let kind = doc.block_type(block)?;
                let new = doc.create_block(doc.parent(block)?, after, &kind)?;
                doc.copy_attrs(block, new)?;
                new
            };
            let len = doc.text_len(block)?;
            doc.copy_text(block, caret.offset..len, new, 0)?;
            doc.delete_text(block, caret.offset..len)?;
            Ok(Some(Selection::caret(Pos::new(new, 0))))
        })
    }

    /// The blocks the selection touches, in document order for a text selection.
    fn selected_blocks(&self) -> Result<Vec<BlockId>> {
        match &self.selection {
            Some(Selection::Text { anchor, head }) => {
                let (start, end) = self.doc.ordered(*anchor, *head)?;
                self.doc.span(start.block, end.block)
            }
            Some(Selection::Blocks(blocks)) => Ok(blocks.clone()),
            // Cells are no blocks to retype or move.
            Some(Selection::Cells { .. }) | None => Err(Error::NoSelection),
        }
    }
}

fn is_address(text: &str) -> bool {
    let schemes = ["https://", "http://", "mailto:"];
    let named = |scheme: &&str| text.len() > scheme.len() && text.starts_with(*scheme);
    schemes.iter().any(named) && !text.contains(char::is_whitespace)
}

/// Whether `text` is a single CommonMark backtick-fenced block whose opening
/// tag is registered in `schema` via [`crate::BlockSpec::written_as_fence`].
fn is_single_fenced_block(schema: &crate::Schema, text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    let Some(first_idx) = lines.iter().position(|line| !line.trim().is_empty()) else {
        return false;
    };
    let Some(last_idx) = lines.iter().rposition(|line| !line.trim().is_empty()) else {
        return false;
    };
    if last_idx <= first_idx {
        return false;
    }
    let Some(open) = strip_fence_indent(lines[first_idx]) else {
        return false;
    };
    let ticks = open.bytes().take_while(|&b| b == b'`').count();
    if ticks < 3 {
        return false;
    }
    let info = open[ticks..].trim();
    if info.is_empty() || info.contains('`') {
        return false;
    }
    let Some(tag) = info.split_whitespace().next() else {
        return false;
    };
    if schema.fenced(tag).is_none() {
        return false;
    }
    if !is_closing_fence(lines[last_idx], ticks) {
        return false;
    }
    !lines[first_idx + 1..last_idx]
        .iter()
        .any(|line| is_closing_fence(line, ticks))
}

fn strip_fence_indent(line: &str) -> Option<&str> {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    (spaces <= 3).then(|| &line[spaces..])
}

fn is_closing_fence(line: &str, min_ticks: usize) -> bool {
    let Some(rest) = strip_fence_indent(line) else {
        return false;
    };
    let ticks = rest.bytes().take_while(|&b| b == b'`').count();
    ticks >= min_ticks && rest[ticks..].trim().is_empty()
}
