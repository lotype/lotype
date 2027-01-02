use std::collections::HashMap;

use super::{Node, Reader};
use crate::{BlockId, Document, MAX_DEPTH, Result, Span, Value, block};

impl Document {
    /// Inserts the blocks that `markdown` describes among the children of
    /// `parent`, from `index` on. Returns those it made at that level.
    ///
    /// Markdown is CommonMark with GitHub's alerts, task lists and
    /// strikethrough. What the schema lacks is kept as plainly as it can be:
    /// a block of a missing type becomes a paragraph, and a missing mark is
    /// left off. Blocks nested deeper than the document allows, or under a
    /// block that takes no children, follow that block instead.
    pub fn insert_markdown(
        &mut self,
        parent: Option<BlockId>,
        index: usize,
        markdown: &str,
    ) -> Result<Vec<BlockId>> {
        self.batch(|doc| doc.read_markdown(parent, index, markdown))
    }

    fn read_markdown(
        &mut self,
        parent: Option<BlockId>,
        index: usize,
        markdown: &str,
    ) -> Result<Vec<BlockId>> {
        let top = parent;
        let depth = top.map_or(Ok(0), |parent| self.depth(parent))?;
        let mut next = HashMap::from([(top, index)]);
        let mut made = Vec::new();
        let text_block = self
            .schema()
            .text_block()
            .unwrap_or(block::PARAGRAPH)
            .to_owned();
        // In reading order: a block, what is in it, then the block after it.
        let nodes = Reader::for_schema(self.schema()).read(markdown);
        let mut stack: Vec<_> = nodes.into_iter().rev().map(|n| (top, depth, n)).collect();
        while let Some((parent, depth, mut node)) = stack.pop() {
            self.unfence(&mut node);
            // A table that cannot be made, for want of room below it or of
            // a type in the schema, is read as what is in it, like any block
            // of a type the schema lacks. So are its rows and cells then:
            // they only get here when their table was taken apart.
            let lacks = |name: &str| self.schema().block_spec(name).is_none();
            let unmade = node.block_type == block::TABLE
                && (depth + 2 > MAX_DEPTH || lacks(block::TABLE_ROW) || lacks(block::TABLE_CELL));
            let part = matches!(&*node.block_type, block::TABLE_ROW | block::TABLE_CELL);
            // Nor is a heading in another block, where none goes.
            let top_level = |name: &str| {
                let spec = self.schema().block_spec(name);
                spec.is_some_and(|spec| spec.is_top_level())
            };
            let nested = parent.is_some() && top_level(&node.block_type);
            if unmade || part || nested || lacks(&node.block_type) {
                node.keep_attachment_as_link();
                // Without its type, its attributes mean nothing.
                (node.block_type, node.attrs) = (text_block.clone().into(), Vec::new());
                if node.spans.is_empty() {
                    // It says nothing itself, so what is in it takes its place.
                    let children = node.children.into_iter().rev();
                    stack.extend(children.map(|child| (parent, depth, child)));
                    continue;
                }
            }
            if node.block_type == block::FILE {
                // The link spans are kept for text-only consumers of the reader.
                node.spans.clear();
            }
            if node.block_type == block::TABLE {
                let index = next.entry(parent).or_insert(0);
                let table = self.insert_rows(parent, *index, node.children)?;
                *index += 1;
                made.extend((parent == top).then_some(table));
                continue;
            }
            let holds_text = self.holds_text(&node.block_type)?;
            if !holds_text && !node.spans.is_empty() {
                // The type holds no text here, so its text goes first inside it.
                let mut text = Node::new_cow(text_block.clone().into());
                text.spans = std::mem::take(&mut node.spans);
                node.children.insert(0, text);
            }
            let index = next.entry(parent).or_insert(0);
            let block = self.insert_block(parent, *index, &node.block_type)?;
            *index += 1;
            if parent == top {
                made.push(block);
            }
            for (key, value) in node.attrs {
                self.set_attr(block, &key, value)?;
            }
            if holds_text {
                self.fit_marks(&mut node.spans);
                self.insert_spans(block, 0, &node.spans)?;
            }
            let nests = self.spec(block)?.allows_children() && depth + 1 < MAX_DEPTH;
            let inside = if nests {
                (Some(block), depth + 1)
            } else {
                (parent, depth)
            };
            let children = node.children.into_iter().rev();
            stack.extend(children.map(|child| (inside.0, inside.1, child)));
        }
        Ok(made)
    }

    /// Leaves off the marks the schema lacks or has with another kind of value.
    pub(crate) fn fit_mark_map(&self, marks: &mut std::collections::BTreeMap<String, Value>) {
        marks.retain(|name, value| {
            let spec = self.mark_spec(name);
            spec.is_ok_and(|spec| spec.check_value(value).is_ok())
        });
    }

    /// Leaves off the marks the schema lacks, or has with another kind of
    /// value, and the atoms of types it lacks.
    pub(crate) fn fit_marks(&self, spans: &mut Vec<Span>) {
        spans.retain(|span| {
            let atom = span.atom.as_ref();
            atom.is_none_or(|atom| self.schema().inline_spec(&atom.name).is_some())
        });
        for span in spans {
            self.fit_mark_map(&mut span.marks);
        }
    }

    /// Inserts a table with these rows of cells, as wide as its widest row.
    fn insert_rows(
        &mut self,
        parent: Option<BlockId>,
        index: usize,
        rows: Vec<Node>,
    ) -> Result<BlockId> {
        let width = rows.iter().map(|row| row.children.len()).max();
        let table = self.insert_table(parent, index, rows.len(), width.unwrap_or(0))?;
        let (blocks, columns) = (self.children(Some(table))?, self.columns(table)?);
        for (row, block) in rows.into_iter().zip(blocks) {
            for (mut cell, column) in row.children.into_iter().zip(&columns) {
                self.fit_marks(&mut cell.spans);
                self.insert_spans(self.cell(block, *column)?, 0, &cell.spans)?;
            }
        }
        Ok(table)
    }
}
