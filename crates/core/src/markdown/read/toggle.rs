use std::ops::Range;

use super::{Container, ItemKind, Reader};
use crate::block;

/// If an unordered list item's raw Markdown begins with an unescaped `[>]`
/// toggle marker followed by whitespace or end-of-line, returns the byte range
/// of `[>]` plus up to one following space or tab to strip.
pub(super) fn toggle_marker_range(
    markdown: &str,
    item_range: Range<usize>,
) -> Option<Range<usize>> {
    let bytes = markdown.as_bytes();
    let mut i = item_range.start;
    let end = item_range.end.min(bytes.len());
    while i < end && bytes[i] == b' ' {
        i += 1;
    }
    if i >= end || !matches!(bytes[i], b'-' | b'+' | b'*') {
        return None;
    }
    i += 1;
    let after_marker = i;
    while i < end && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    if i == after_marker || !markdown[i..end].starts_with("[>]") {
        return None;
    }
    let after_box = i + 3;
    match bytes[..end].get(after_box) {
        None | Some(b'\n' | b'\r') => Some(i..after_box),
        Some(b' ' | b'\t') => Some(i..after_box + 1),
        Some(_) => None,
    }
}

impl Reader {
    pub(super) fn cancel_pending_toggle(&mut self) {
        if let Some((
            Container::Item {
                kind: ItemKind::Bullet,
                toggle_prefix,
            },
            _,
        )) = self.stack.last_mut()
        {
            *toggle_prefix = None;
        }
    }

    /// Consumes an unescaped leading `[>]` (plus up to one following space/tab)
    /// from the first text events of an unordered list item, marking it as a
    /// toggle list item.
    pub(super) fn strip_toggle_prefix<'a>(
        &mut self,
        text: &'a str,
        range: Range<usize>,
    ) -> Option<&'a str> {
        let no_content_yet = self.opened.is_empty()
            && self.described.is_none()
            && !self.in_file_link
            && self.leaf.as_ref().is_none_or(|leaf| {
                leaf.node.block_type == block::PARAGRAPH
                    && !leaf.heading
                    && leaf.node.spans.is_empty()
            });
        let Some((
            Container::Item {
                kind,
                toggle_prefix,
            },
            nodes,
        )) = self.stack.last_mut()
        else {
            return Some(text);
        };
        let Some(prefix) = toggle_prefix.clone() else {
            return Some(text);
        };
        if !no_content_yet
            || !nodes.is_empty()
            || range.start < prefix.start
            || range.start >= prefix.end
        {
            *toggle_prefix = None;
            return Some(text);
        }
        *kind = ItemKind::Toggle;
        if range.end <= prefix.end {
            if range.end == prefix.end {
                *toggle_prefix = None;
            }
            return None;
        }
        *toggle_prefix = None;
        let drop = prefix.end - range.start;
        text.get(drop..).filter(|rest| !rest.is_empty())
    }

    pub(super) fn is_after_toggle_marker(&self) -> bool {
        self.leaf
            .as_ref()
            .is_none_or(|leaf| leaf.node.spans.is_empty())
            && matches!(
                self.stack.last(),
                Some((
                    Container::Item {
                        kind: ItemKind::Toggle,
                        ..
                    },
                    nodes
                )) if nodes.is_empty()
            )
    }
}
