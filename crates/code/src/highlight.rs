//! Incremental Tree-sitter syntax highlighting and Twoslash text decorations.

mod cards;

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    App, FontWeight, HighlightStyle, Hsla, SharedString, StyledText, TextRun, UnderlineStyle, px,
};
use gpui_component::ActiveTheme as _;
use gpui_component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_component::input::Rope;
use lotype_core::BlockId;
use lotype_ui::{Interline, LineDecoration, TextDecoration};
use tree_sitter::{InputEdit, Point};

use crate::analyzer::Severity;
use crate::languages::canonical_language;
use crate::twoslash::{LineTag, ParsedCode};
use cards::{
    render_completion_dropdown, render_cut_divider, render_diagnostic_banner, render_file_tab,
    render_query_callout,
};

pub(crate) const CODE_FONT: &str = "Menlo";

struct CachedHighlight {
    language: String,
    text: String,
    theme: Arc<HighlightTheme>,
    highlighter: SyntaxHighlighter,
    styles: Vec<(Range<usize>, HighlightStyle)>,
}

struct CachedSnippetRuns {
    theme: Arc<HighlightTheme>,
    base_color: Hsla,
    runs: Vec<TextRun>,
}

const MAX_SNIPPET_HIGHLIGHTERS: usize = 16;
const MAX_SNIPPET_RUNS_CACHE: usize = 64;

/// Per-view cache of Tree-sitter highlighters keyed by [`BlockId`].
#[derive(Default)]
pub(crate) struct HighlightCache {
    blocks: HashMap<BlockId, CachedHighlight>,
    snippets: HashMap<String, (String, SyntaxHighlighter)>,
    snippet_runs: HashMap<(String, String), CachedSnippetRuns>,
}

impl HighlightCache {
    /// Drops cached highlighters for blocks that no longer exist in the document.
    pub(crate) fn retain_blocks(&mut self, keep: impl Fn(&BlockId) -> bool) {
        self.blocks.retain(|id, _| keep(id));
    }

    /// Highlights `text` in `language`, reusing the incremental syntax tree when edited.
    pub(crate) fn highlight_block(
        &mut self,
        block: BlockId,
        language: Option<&str>,
        text: &str,
        theme: &Arc<HighlightTheme>,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let canonical = language
            .map(canonical_language)
            .unwrap_or_else(|| "text".to_owned());
        if canonical == "text" || text.is_empty() {
            self.blocks.remove(&block);
            return Vec::new();
        }
        if let Some(entry) = self.blocks.get_mut(&block)
            && entry.language == canonical
        {
            if entry.text == text && Arc::ptr_eq(&entry.theme, theme) {
                return entry.styles.clone();
            }
            if entry.text != text {
                let edit = compute_input_edit(&entry.text, text);
                let next_rope = Rope::from_str(text);
                entry.highlighter.update(Some(edit), &next_rope, None);
                entry.text.clear();
                entry.text.push_str(text);
            }
            entry.theme = Arc::clone(theme);
            entry.styles = entry.highlighter.styles(&(0..text.len()), theme.as_ref());
            return entry.styles.clone();
        }

        let rope = Rope::from_str(text);
        let mut highlighter = SyntaxHighlighter::new(&canonical);
        highlighter.update(None, &rope, None);
        let styles = highlighter.styles(&(0..text.len()), theme.as_ref());
        self.blocks.insert(
            block,
            CachedHighlight {
                language: canonical,
                text: text.to_owned(),
                theme: Arc::clone(theme),
                highlighter,
                styles: styles.clone(),
            },
        );
        styles
    }

    /// Highlights a short one-line or multi-line type signature for Twoslash callouts and hover cards.
    pub(crate) fn highlight_snippet(
        &mut self,
        language: Option<&str>,
        snippet: &str,
        cx: &App,
    ) -> StyledText {
        let base_color = cx.theme().foreground;
        let canonical = language
            .map(canonical_language)
            .unwrap_or_else(|| "text".to_owned());
        if canonical == "text"
            || snippet.is_empty()
            || !crate::languages::LANGUAGES
                .iter()
                .any(|l| l.id == canonical)
        {
            return StyledText::new(SharedString::from(snippet.to_owned()));
        }
        let theme = &cx.theme().highlight_theme;
        let key = (canonical.clone(), snippet.to_owned());
        if let Some(cached) = self.snippet_runs.get(&key)
            && Arc::ptr_eq(&cached.theme, theme)
            && cached.base_color == base_color
        {
            return StyledText::new(SharedString::from(key.1)).with_runs(cached.runs.clone());
        }
        if !self.snippets.contains_key(&canonical)
            && self.snippets.len() >= MAX_SNIPPET_HIGHLIGHTERS
        {
            self.snippets.clear();
        }
        let highlighter = match self.snippets.get_mut(&canonical) {
            Some((prev, highlighter)) => {
                if prev != snippet {
                    let rope = Rope::from_str(snippet);
                    let edit = compute_input_edit(prev, snippet);
                    highlighter.update(Some(edit), &rope, None);
                    prev.clear();
                    prev.push_str(snippet);
                }
                highlighter
            }
            None => {
                let rope = Rope::from_str(snippet);
                let mut highlighter = SyntaxHighlighter::new(&canonical);
                highlighter.update(None, &rope, None);
                &mut self
                    .snippets
                    .entry(canonical)
                    .or_insert((snippet.to_owned(), highlighter))
                    .1
            }
        };
        let styles = highlighter.styles(&(0..snippet.len()), theme.as_ref());
        let runs = styles_to_runs(snippet.len(), base_color, &styles);
        if self.snippet_runs.len() >= MAX_SNIPPET_RUNS_CACHE {
            self.snippet_runs.clear();
        }
        let text = key.1.clone();
        self.snippet_runs.insert(
            key,
            CachedSnippetRuns {
                theme: Arc::clone(theme),
                base_color,
                runs: runs.clone(),
            },
        );
        StyledText::new(SharedString::from(text)).with_runs(runs)
    }
}

fn styles_to_runs(
    len: usize,
    base_color: Hsla,
    styles: &[(Range<usize>, HighlightStyle)],
) -> Vec<TextRun> {
    let base_font = gpui::Font {
        family: CODE_FONT.into(),
        features: Default::default(),
        fallbacks: None,
        weight: FontWeight::NORMAL,
        style: gpui::FontStyle::Normal,
    };
    let plain = |run_len| TextRun {
        len: run_len,
        font: base_font.clone(),
        color: base_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    let mut cursor = 0;
    for (range, style) in styles {
        let start = range.start.min(len);
        let end = range.end.min(len);
        if start > cursor {
            runs.push(plain(start - cursor));
        }
        if end > start {
            let mut font = base_font.clone();
            if let Some(weight) = style.font_weight {
                font.weight = weight;
            }
            if let Some(font_style) = style.font_style {
                font.style = font_style;
            }
            runs.push(TextRun {
                len: end - start,
                font,
                color: style.color.unwrap_or(base_color),
                background_color: style.background_color,
                underline: style.underline,
                strikethrough: style.strikethrough,
            });
            cursor = end;
        }
    }
    if cursor < len {
        runs.push(plain(len - cursor));
    }
    if runs.is_empty() && len > 0 {
        runs.push(plain(len));
    }
    runs
}

fn byte_to_point(text: &str, offset: usize) -> Point {
    let slice = &text[..offset];
    let row = slice.bytes().filter(|&b| b == b'\n').count();
    let line_start = slice.rfind('\n').map_or(0, |idx| idx + 1);
    Point::new(row, offset - line_start)
}

fn compute_input_edit(old_text: &str, new_text: &str) -> InputEdit {
    let prefix = old_text
        .chars()
        .zip(new_text.chars())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let suffix = old_text[prefix..]
        .chars()
        .rev()
        .zip(new_text[prefix..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum::<usize>();
    let old_end = old_text.len() - suffix;
    let new_end = new_text.len() - suffix;
    InputEdit {
        start_byte: prefix,
        old_end_byte: old_end,
        new_end_byte: new_end,
        start_position: byte_to_point(old_text, prefix),
        old_end_position: byte_to_point(old_text, old_end),
        new_end_position: byte_to_point(new_text, new_end),
    }
}

/// Converts syntax highlights and [`ParsedCode`] into a [`TextDecoration`] for `lotype-ui`.
pub(crate) fn build_text_decoration(
    cache: &mut HighlightCache,
    block: BlockId,
    language: Option<&str>,
    text: &str,
    parsed: &ParsedCode,
    editing: bool,
    cx: &App,
) -> TextDecoration {
    let theme = cx.theme().highlight_theme.clone();
    let mut highlights = cache.highlight_block(block, language, text, &theme);

    let total_lines = text.split('\n').count();
    // Fold directive and cut lines when the caret is outside the block, keeping at least
    // one line clickable if the entire block currently consists of directives.
    let fold = !editing && parsed.hidden_in_preview.len() < total_lines;

    for range in &parsed.word_highlights {
        if range.start < range.end
            && text.is_char_boundary(range.start)
            && text.is_char_boundary(range.end)
        {
            highlights.push((
                range.clone(),
                HighlightStyle {
                    background_color: Some(cx.theme().primary.opacity(0.18)),
                    ..Default::default()
                },
            ));
        }
    }

    for diagnostic in &parsed.diagnostics {
        if fold && diagnostic_is_cut(parsed, text, diagnostic) {
            continue;
        }
        let range = &diagnostic.target_range;
        if range.start >= range.end
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
        {
            continue;
        }
        let color = severity_ink(diagnostic.severity, cx);
        highlights.push((
            range.clone(),
            HighlightStyle {
                underline: Some(UnderlineStyle {
                    color: Some(color),
                    thickness: px(1.5),
                    wavy: true,
                }),
                ..Default::default()
            },
        ));
    }

    let lines = parsed
        .lines
        .iter()
        .filter(|marker| !(fold && parsed.is_cut_line(marker.line)))
        .map(|marker| line_decoration(marker.line, marker.tag, cx))
        .collect();

    let mut interlines = Vec::new();
    if !fold {
        for &(line, kind) in &parsed.cuts {
            interlines.push(Interline {
                after_line: line,
                element: render_cut_divider(kind, cx),
            });
        }
    }
    let total_lines = text.split('\n').count();
    let visible_files = visible_virtual_files(parsed, total_lines, fold);
    if !fold || visible_files.len() > 1 {
        for file in visible_files {
            interlines.push(Interline {
                after_line: file.header_line,
                element: render_file_tab(&file.name, cx),
            });
        }
    }
    for query in &parsed.queries {
        if fold && parsed.is_cut_line(query.target_line) {
            continue;
        }
        interlines.push(Interline {
            after_line: query.comment_line,
            element: render_query_callout(cache, language, query, fold, cx),
        });
    }
    for comp in &parsed.completions {
        if fold && parsed.is_cut_line(comp.target_line) {
            continue;
        }
        interlines.push(Interline {
            after_line: comp.comment_line,
            element: render_completion_dropdown(comp, fold, cx),
        });
    }
    for diagnostic in &parsed.diagnostics {
        if fold && diagnostic_is_cut(parsed, text, diagnostic) {
            continue;
        }
        interlines.push(Interline {
            after_line: diagnostic.after_line,
            element: render_diagnostic_banner(diagnostic, cx),
        });
    }

    let (hidden_lines, trimmed_lines) = if fold {
        (
            parsed.hidden_in_preview.clone(),
            parsed.trimmed_in_preview.clone(),
        )
    } else {
        (Vec::new(), Vec::new())
    };

    TextDecoration {
        highlights,
        lines,
        interlines,
        hidden_lines,
        trimmed_lines,
    }
}

fn line_decoration(line: usize, tag: LineTag, cx: &App) -> LineDecoration {
    let theme = cx.theme();
    match tag {
        LineTag::Highlight => LineDecoration {
            line,
            background: Some(theme.primary.opacity(0.10)),
            bar: Some(theme.primary),
            badge: None,
        },
        LineTag::Added => LineDecoration {
            line,
            background: Some(theme.green.opacity(0.14)),
            bar: Some(theme.green),
            badge: Some(("+".into(), theme.green)),
        },
        LineTag::Removed => LineDecoration {
            line,
            background: Some(theme.red.opacity(0.14)),
            bar: Some(theme.red),
            badge: Some(("-".into(), theme.red)),
        },
        LineTag::Error => {
            let color = severity_ink(Severity::Error, cx);
            LineDecoration {
                line,
                background: Some(color.opacity(0.14)),
                bar: Some(color),
                badge: Some(("!".into(), color)),
            }
        }
        LineTag::Warning => {
            let color = severity_ink(Severity::Warning, cx);
            LineDecoration {
                line,
                background: Some(color.opacity(0.14)),
                bar: Some(color),
                badge: None,
            }
        }
    }
}

pub(crate) fn severity_ink(severity: Severity, cx: &App) -> Hsla {
    let status = &cx.theme().highlight_theme.style.status;
    match severity {
        Severity::Error => status.error(cx),
        Severity::Warning => status.warning(cx),
        Severity::Info => status.info(cx),
        Severity::Hint => status.hint(cx),
    }
}

fn diagnostic_is_cut(
    parsed: &ParsedCode,
    text: &str,
    diagnostic: &crate::analyzer::DiagnosticAnnotation,
) -> bool {
    if parsed.is_cut_line(diagnostic.after_line) {
        return true;
    }
    let start = diagnostic.target_range.start.min(text.len());
    let target_line = text.as_bytes()[..start]
        .iter()
        .filter(|&&b| b == b'\n')
        .count();
    parsed.is_cut_line(target_line)
}

fn visible_virtual_files(
    parsed: &ParsedCode,
    total_lines: usize,
    fold: bool,
) -> Vec<&crate::analyzer::VirtualFile> {
    if !fold {
        return parsed.files.iter().collect();
    }
    parsed
        .files
        .iter()
        .enumerate()
        .filter(|(idx, file)| {
            if parsed.is_cut_line(file.header_line) {
                return false;
            }
            let body_start = file.header_line.saturating_add(1);
            let body_end = parsed
                .files
                .get(idx + 1)
                .map_or(total_lines, |next| next.header_line);
            if body_start < body_end {
                (body_start..body_end).any(|line| !parsed.is_cut_line(line))
            } else {
                true
            }
        })
        .map(|(_, file)| file)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::twoslash::parse_code_annotations;

    #[test]
    fn visible_virtual_files_handles_leading_cut_and_trailing_cut_header() {
        let code = concat!(
            "// @filename: a.ts\n",
            "// ---cut-start---\n",
            "type Hidden = number;\n",
            "// ---cut-end---\n",
            "export const x: Hidden = 1;\n",
            "// @filename: b.ts\n",
            "export const y = 2;\n",
            "// ---cut-after---\n",
            "// @filename: c.ts",
        );
        let parsed = parse_code_annotations(code, None, true);
        let names: Vec<&str> = visible_virtual_files(&parsed, code.split('\n').count(), true)
            .into_iter()
            .map(|f| f.name.as_str())
            .collect();
        assert_eq!(names, vec!["a.ts", "b.ts"]);
    }
}
