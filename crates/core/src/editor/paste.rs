//! Smart Markdown clipboard paste detection and block-aware insertion.

use crate::{Document, Editor, MAX_HEADING_LEVEL, Result, Role, Selection};

/// Returns whether `text` contains unambiguous block-level Markdown syntax
/// that should be parsed with [`Editor::paste_markdown`] on paste.
///
/// Conservative by design: plain prose, bare inline markers like `x **y**`,
/// hashtags like `#tag`, and raw URLs return `false` so callers leave them
/// verbatim via [`Editor::paste_text`].
pub fn looks_like_markdown(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    if has_fenced_block(&lines, b'`')
        || has_fenced_block(&lines, b'~')
        || has_math_block(&lines)
        || has_gfm_table(&lines)
    {
        return true;
    }
    lines.iter().any(|line| is_markdown_block_line(line))
}

fn strip_indent(line: &str) -> Option<&str> {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    (spaces <= 3).then(|| &line[spaces..])
}

fn is_markdown_block_line(line: &str) -> bool {
    let Some(s) = strip_indent(line) else {
        return false;
    };
    if s.is_empty() {
        return false;
    }
    // ATX heading: `# Title` through `###### Title`.
    let hashes = s.bytes().take_while(|&b| b == b'#').count();
    if (1..=MAX_HEADING_LEVEL as usize).contains(&hashes)
        && let Some(rest) = s[hashes..].strip_prefix([' ', '\t'])
        && !rest.trim().is_empty()
    {
        return true;
    }
    // Blockquote or GitHub alert line.
    if let Some(rest) = s.strip_prefix('>')
        && (rest.starts_with([' ', '\t']) && !rest.trim().is_empty())
    {
        return true;
    }
    // Divider / thematic break (`---`, `***`, `___`).
    if is_thematic_break(s) {
        return true;
    }
    // Unordered or task list item (`- item`, `* item`, `+ item`, `- [ ] task`).
    if let Some(rest) = s.strip_prefix(['-', '*', '+'])
        && let Some(after) = rest.strip_prefix([' ', '\t'])
        && !after.trim().is_empty()
    {
        return true;
    }
    // Ordered list item (`1. item`).
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && let Some(rest) = s[digits..].strip_prefix('.')
        && let Some(after) = rest.strip_prefix([' ', '\t'])
        && !after.trim().is_empty()
    {
        return true;
    }
    false
}

fn is_thematic_break(s: &str) -> bool {
    let trimmed = s.trim_end();
    let Some(&ch) = trimmed.as_bytes().first() else {
        return false;
    };
    matches!(ch, b'-' | b'*' | b'_') && trimmed.len() >= 3 && trimmed.bytes().all(|b| b == ch)
}

fn has_fenced_block(lines: &[&str], fence: u8) -> bool {
    let mut open_len: Option<usize> = None;
    for line in lines {
        let Some(s) = strip_indent(line) else {
            continue;
        };
        let count = s.bytes().take_while(|&b| b == fence).count();
        match open_len {
            None if count >= 3 => {
                // Inline backticks on one line (e.g. ```code```) are not a fence block.
                let info = s[count..].trim();
                if fence == b'`' && info.contains('`') {
                    continue;
                }
                open_len = Some(count);
            }
            Some(min) if count >= min && s[count..].trim().is_empty() => {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn has_math_block(lines: &[&str]) -> bool {
    let mut open = false;
    for line in lines {
        let Some(s) = strip_indent(line) else {
            continue;
        };
        if s.trim() == "$$" {
            if open {
                return true;
            }
            open = true;
        }
    }
    false
}

fn has_gfm_table(lines: &[&str]) -> bool {
    lines.windows(2).any(|pair| {
        let header = pair[0].trim();
        let delim = pair[1].trim();
        header.contains('|') && is_table_delimiter(delim)
    })
}

fn is_table_delimiter(line: &str) -> bool {
    let inner = line.strip_prefix('|').unwrap_or(line);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    if !inner.contains('|') {
        return false;
    }
    inner.split('|').all(|cell| {
        let c = cell.trim();
        let c = c.strip_prefix(':').unwrap_or(c);
        let c = c.strip_suffix(':').unwrap_or(c);
        c.len() >= 3 && c.bytes().all(|b| b == b'-')
    })
}

impl Editor {
    /// Pastes `text` as a fenced block or block-level Markdown when recognized,
    /// returning `true` when handled and `false` so callers fall back to
    /// [`Self::paste_text`].
    ///
    /// Inside code blocks and table cells, always returns `false` so text stays
    /// verbatim. Handles both [`Selection::Text`] and [`Selection::Blocks`].
    pub fn paste_smart(&mut self, text: &str) -> Result<bool> {
        if self.paste_fenced(text)? {
            return Ok(true);
        }
        if !looks_like_markdown(text) {
            return Ok(false);
        }
        self.paste_markdown_at_selection(text)
    }

    /// Converts an HTML clipboard fragment to Markdown and pastes it as blocks
    /// and marks when it carries semantic formatting or multiple blocks.
    ///
    /// Returns `Ok(false)` inside code blocks and table cells, when the HTML
    /// has no formatting/structure (such as syntax-highlighted `<div><span>`
    /// snippets from code editors), or when the converted Markdown is empty,
    /// so callers can fall back to plain text.
    pub fn paste_html(&mut self, html: &str) -> Result<bool> {
        let (md, rich) = crate::markdown::convert_html(html);
        if !rich || md.trim().is_empty() {
            return Ok(false);
        }
        self.paste_markdown_at_selection(&md)
    }

    fn paste_markdown_at_selection(&mut self, text: &str) -> Result<bool> {
        match self.selection.clone() {
            Some(Selection::Text { anchor, head }) => {
                let (start, _) = self.doc.ordered(anchor, head)?;
                if start.block.column().is_some() || self.doc.role(start.block) == Role::Code {
                    return Ok(false);
                }
                self.paste_markdown(text)?;
                Ok(true)
            }
            Some(Selection::Blocks(blocks)) => {
                let Some(&after) = blocks.last() else {
                    return Ok(false);
                };
                if blocks.iter().any(|block| self.doc.is_table_part(*block)) {
                    return Ok(false);
                }
                let mut pasted = Document::new(self.doc.schema().clone());
                pasted.insert_markdown(None, 0, text)?;
                self.apply(|doc, _| {
                    let parent = doc.parent(after)?;
                    let index = doc.index_of(after)? + 1;
                    let inserted = doc.insert_document(parent, index, &pasted)?;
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
            _ => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{assert_editor, block, editor};
    use crate::{b, blocks, bullet, h1, p};

    #[test]
    fn detects_unambiguous_block_markdown_without_false_positives() {
        for md in [
            "## Heading",
            "# Title\n\nBody paragraph",
            "- item one\n- item two",
            "1. first\n2. second",
            "- [ ] todo",
            "> quoted text",
            "---",
            "```rust\nfn main() {}\n```",
            "$$\nx^2 + y^2\n$$",
            "| A | B |\n| --- | --- |\n| 1 | 2 |",
        ] {
            assert!(looks_like_markdown(md), "expected markdown for {md:?}");
        }
        for plain in [
            "hello world",
            "x **y**",
            "#hashtag",
            "##not-a-heading",
            "https://lotype.dev",
            "foo_bar_baz",
            "a - b",
            "1.5 percent",
            "price is $10 and $20",
        ] {
            assert!(!looks_like_markdown(plain), "expected plain for {plain:?}");
        }
    }

    #[test]
    fn paste_smart_renders_heading_and_markdown_round_trip() {
        let h2 = |text: &str| block("heading", vec![text.into()]).attr("level", 2);
        let mut ed = editor(blocks![p!["<a>"]]);
        assert!(ed.paste_smart("## Heading").unwrap());
        assert_editor(&ed, vec![h2("Heading<a>")]);

        // Round-trip: export Markdown and paste back into a fresh empty editor.
        let src = editor(blocks![
            h1!["Title"],
            p!["a ", b!["bold"]],
            bullet!["one"],
            bullet!["two"]
        ]);
        let md = src.document().to_markdown();
        let mut dst = editor(blocks![p!["<a>"]]);
        assert!(dst.paste_smart(&md).unwrap());
        assert_editor(
            &dst,
            blocks![
                h1!["Title"],
                p!["a ", b!["bold"]],
                bullet!["one"],
                bullet!["two<a>"]
            ],
        );
    }

    #[test]
    fn paste_smart_keeps_plain_text_in_code_and_plain_paragraphs() {
        let mut ed = editor(blocks![p!["<a>"]]);
        assert!(!ed.paste_smart("x **y**").unwrap());
        ed.paste_text("x **y**").unwrap();
        assert_editor(&ed, blocks![p!["x **y**<a>"]]);

        let mut code_ed = editor(vec![block("code_block", vec!["<a>".into()])]);
        assert!(!code_ed.paste_smart("## Heading").unwrap());
    }

    #[test]
    fn paste_html_renders_rich_fragments_and_skips_plain_or_code() {
        let h2 = |text: &str| block("heading", vec![text.into()]).attr("level", 2);
        let mut ed = editor(blocks![p!["<a>"]]);
        assert!(
            ed.paste_html("<h2>Web</h2><p>Hello <strong>world</strong></p>")
                .unwrap()
        );
        assert_editor(&ed, vec![h2("Web"), p!["Hello ", b!["world"], "<a>"]]);

        let mut plain_ed = editor(blocks![p!["<a>"]]);
        assert!(
            !plain_ed
                .paste_html(r#"<div style="color:#fff"><span>fn main()</span></div>"#)
                .unwrap()
        );

        let mut code_ed = editor(vec![block("code_block", vec!["<a>".into()])]);
        assert!(!code_ed.paste_html("<h2>Nope</h2>").unwrap());
    }
}
