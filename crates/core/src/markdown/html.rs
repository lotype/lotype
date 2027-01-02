//! Pure-Rust HTML-to-Markdown converter for rich clipboard paste.
//!
//! Converts common HTML fragments copied from browsers, Notion, Google Docs,
//! Slack, and GitHub into CommonMark + GFM Markdown that
//! [`Document::insert_markdown`](crate::Document::insert_markdown) parses into
//! native Lotype blocks and marks.

mod parse;
mod style;

use parse::{Token, attr, decode_entities, heading_level, is_block_tag, tokenize};
use style::{
    append_collapsed, append_inline_fragment, collapse_newlines, escape_link_label,
    extract_language, format_inline_code, format_link_dest, has_scheme_ignore_ascii_case, is_bold,
    is_italic, is_strike, join_blocks, join_list_blocks, longest_run, normalize_block_text,
    wrap_marker,
};

const MAX_HTML_DEPTH: usize = 64;

/// Converts an HTML fragment into Markdown.
///
/// Handles headings (`<h1>`–`<h6>`), paragraphs, `<br>`, bold/italic/strike,
/// inline `<code>`, `<pre><code>` fenced blocks, links, images, nested
/// ordered/unordered/task lists, blockquotes, `<hr>`, GFM tables, and HTML
/// entities (named and numeric). `<script>`, `<style>`, `<head>`, `<title>`,
/// `<noscript>`, `<template>`, `<svg>`, and HTML comments are stripped.
pub fn html_to_markdown(html: &str) -> String {
    convert_html(html).0
}

/// Converts `html` to Markdown and also reports whether semantic structure or
/// formatting was actually emitted (headings, lists, quotes, code, tables,
/// dividers, links, images, bold/italic/strike, or multiple blocks).
///
/// Used by clipboard paste so plain syntax-highlighted `<div><span>` HTML
/// copied from code editors falls back to verbatim `text/plain`.
pub(crate) fn convert_html(html: &str) -> (String, bool) {
    let tokens = tokenize(html);
    let mut conv = Converter::new(&tokens);
    let blocks = conv.render_blocks(None, 0);
    let md = join_blocks(blocks);
    let rich = conv.rich || md.contains("\n\n");
    (md, rich)
}

struct Converter<'a> {
    tokens: &'a [Token<'a>],
    pos: usize,
    rich: bool,
    open: Vec<&'a str>,
}

impl<'a> Converter<'a> {
    fn new(tokens: &'a [Token<'a>]) -> Self {
        Self {
            tokens,
            pos: 0,
            rich: false,
            open: Vec::new(),
        }
    }

    fn closes_ancestor(&self, name: &str, stop_at: Option<&str>) -> bool {
        let skip = usize::from(stop_at.is_some());
        self.open
            .iter()
            .rev()
            .skip(skip)
            .any(|ancestor| *ancestor == name)
    }

    fn render_blocks(&mut self, stop_at: Option<&'a str>, depth: usize) -> Vec<String> {
        if depth > MAX_HTML_DEPTH {
            return Vec::new();
        }
        if let Some(tag) = stop_at {
            self.open.push(tag);
        }
        let mut blocks = Vec::new();
        let mut inline = String::new();

        let flush_inline = |buf: &mut String, blocks: &mut Vec<String>| {
            let cleaned = normalize_block_text(buf);
            buf.clear();
            if !cleaned.is_empty() {
                blocks.push(cleaned);
            }
        };

        while let Some(tok) = self.tokens.get(self.pos) {
            match tok {
                Token::End(name) => {
                    if stop_at == Some(name.as_str()) {
                        self.pos += 1;
                        break;
                    }
                    if self.closes_ancestor(name, stop_at) {
                        break;
                    }
                    self.pos += 1;
                }
                Token::Text(t) => {
                    append_collapsed(&mut inline, &decode_entities(t));
                    self.pos += 1;
                }
                Token::Start {
                    name,
                    attrs,
                    self_closing,
                } => {
                    if is_block_tag(name) {
                        flush_inline(&mut inline, &mut blocks);
                        self.pos += 1;
                        self.handle_block(name, attrs, *self_closing, depth, &mut blocks);
                    } else {
                        let rendered = self.render_inline_element(depth);
                        append_inline_fragment(&mut inline, &rendered);
                    }
                }
            }
        }
        flush_inline(&mut inline, &mut blocks);
        if stop_at.is_some() {
            self.open.pop();
        }
        blocks
    }

    fn handle_block(
        &mut self,
        name: &'a str,
        attrs: &[(String, String)],
        self_closing: bool,
        depth: usize,
        blocks: &mut Vec<String>,
    ) {
        if let Some(level) = heading_level(name) {
            if self_closing {
                return;
            }
            let text = self.render_inline_until(name, depth + 1);
            let single = collapse_newlines(&text);
            if !single.is_empty() {
                self.rich = true;
                blocks.push(format!("{} {single}", "#".repeat(level)));
            }
            return;
        }
        match name {
            "hr" => {
                self.rich = true;
                blocks.push("---".to_owned());
            }
            "pre" if !self_closing => {
                if let Some(block) = self.render_pre(attrs) {
                    self.rich = true;
                    blocks.push(block);
                }
            }
            "blockquote" if !self_closing => {
                let inner = join_blocks(self.render_blocks(Some("blockquote"), depth + 1));
                if !inner.is_empty() {
                    self.rich = true;
                    let quoted = inner
                        .lines()
                        .map(|line| {
                            if line.is_empty() {
                                ">".to_owned()
                            } else {
                                format!("> {line}")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    blocks.push(quoted);
                }
            }
            "ul" | "ol" if !self_closing => {
                let start = attr(attrs, "start")
                    .and_then(|s| s.trim().parse::<usize>().ok())
                    .unwrap_or(1);
                let list = self.render_list(name, name == "ol", start, depth + 1);
                if !list.is_empty() {
                    self.rich = true;
                    blocks.push(list);
                }
            }
            "table" if !self_closing => {
                let table = self.render_table(depth + 1);
                if !table.is_empty() {
                    self.rich = true;
                    blocks.push(table);
                }
            }
            "p" | "div" | "section" | "article" | "main" | "header" | "footer" | "aside"
            | "figure" | "figcaption" | "nav" | "li" | "thead" | "tbody" | "tfoot" | "tr"
            | "td" | "th"
                if !self_closing =>
            {
                blocks.extend(self.render_blocks(Some(name), depth + 1));
            }
            _ => {}
        }
    }

    fn render_inline_until(&mut self, stop_at: &'a str, depth: usize) -> String {
        if depth > MAX_HTML_DEPTH {
            return String::new();
        }
        self.open.push(stop_at);
        let mut out = String::new();
        while let Some(tok) = self.tokens.get(self.pos) {
            match tok {
                Token::End(name) if name == stop_at => {
                    self.pos += 1;
                    break;
                }
                Token::End(name) => {
                    if self.closes_ancestor(name, Some(stop_at)) {
                        break;
                    }
                    self.pos += 1;
                }
                Token::Text(t) => {
                    append_collapsed(&mut out, &decode_entities(t));
                    self.pos += 1;
                }
                Token::Start { name, .. } if is_block_tag(name) => {
                    if name == "br" {
                        out.push('\n');
                        self.pos += 1;
                    } else {
                        let rendered = self.render_inline_element(depth);
                        if !rendered.is_empty() && !out.is_empty() && !out.ends_with([' ', '\n']) {
                            out.push(' ');
                        }
                        out.push_str(&rendered);
                    }
                }
                Token::Start { .. } => {
                    let rendered = self.render_inline_element(depth);
                    append_inline_fragment(&mut out, &rendered);
                }
            }
        }
        self.open.pop();
        out
    }

    fn render_inline_element(&mut self, depth: usize) -> String {
        let Some(Token::Start {
            name,
            attrs,
            self_closing,
        }) = self.tokens.get(self.pos)
        else {
            return String::new();
        };
        let name = name.as_str();
        let self_closing = *self_closing;
        self.pos += 1;

        match name {
            "br" => return "\n".to_owned(),
            "img" => {
                let src = attr(attrs, "src").unwrap_or("").trim();
                if src.is_empty() || has_scheme_ignore_ascii_case(src, "data:") {
                    return String::new();
                }
                let alt = escape_link_label(attr(attrs, "alt").unwrap_or("").trim());
                self.rich = true;
                return format!("![{alt}]({})", format_link_dest(src));
            }
            "input" => {
                let is_checkbox =
                    attr(attrs, "type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox"));
                if is_checkbox {
                    let checked = attr(attrs, "checked").is_some()
                        || attr(attrs, "aria-checked")
                            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
                    self.rich = true;
                    return if checked { "[x] " } else { "[ ] " }.to_owned();
                }
                return String::new();
            }
            _ => {}
        }
        if self_closing || depth > MAX_HTML_DEPTH {
            return String::new();
        }
        // Google Docs wraps entire clipboard fragments in `<b style="font-weight:normal">`.
        let wrap_bold = is_bold(name, attrs);
        let wrap_italic = is_italic(name, attrs);
        let wrap_strike = is_strike(name, attrs);
        if name == "code" {
            let raw = self.collect_raw_text("code");
            if !raw.is_empty() {
                self.rich = true;
            }
            return format_inline_code(&raw);
        }
        if name == "a" {
            let href = attr(attrs, "href").unwrap_or("").trim();
            let inner = self.render_inline_until("a", depth + 1);
            let label = inner.trim();
            if href.is_empty() || has_scheme_ignore_ascii_case(href, "javascript:") {
                return inner;
            }
            self.rich = true;
            let text = escape_link_label(if label.is_empty() { href } else { label });
            return format!("[{text}]({})", format_link_dest(href));
        }

        // If a style wrapper encloses block elements, emit inner blocks directly.
        if (wrap_bold || wrap_italic || wrap_strike) && self.next_span_has_block(name) {
            return join_blocks(self.render_blocks(Some(name), depth + 1));
        }

        let mut inner = self.render_inline_until(name, depth + 1);
        if inner.trim().is_empty() {
            return inner;
        }
        if wrap_strike {
            self.rich = true;
            inner = wrap_marker("~~", &inner);
        }
        if wrap_italic {
            self.rich = true;
            inner = wrap_marker("*", &inner);
        }
        if wrap_bold {
            self.rich = true;
            inner = wrap_marker("**", &inner);
        }
        inner
    }

    fn next_span_has_block(&self, closing: &str) -> bool {
        let mut depth = 1usize;
        for tok in &self.tokens[self.pos..] {
            match tok {
                Token::Start {
                    name, self_closing, ..
                } => {
                    if is_block_tag(name) {
                        return true;
                    }
                    if name == closing && !self_closing {
                        depth += 1;
                    }
                }
                Token::End(name) if name == closing => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return false;
                    }
                }
                _ => {}
            }
        }
        false
    }

    fn collect_raw_text(&mut self, stop_at: &str) -> String {
        let mut out = String::new();
        while let Some(tok) = self.tokens.get(self.pos) {
            match tok {
                Token::End(name) if name == stop_at => {
                    self.pos += 1;
                    break;
                }
                Token::Text(t) => {
                    out.push_str(&decode_entities(t));
                    self.pos += 1;
                }
                Token::Start { name, .. } if name == "br" => {
                    out.push('\n');
                    self.pos += 1;
                }
                _ => self.pos += 1,
            }
        }
        out
    }

    fn render_pre(&mut self, pre_attrs: &[(String, String)]) -> Option<String> {
        let mut lang = extract_language(pre_attrs);
        let mut code = String::new();
        while let Some(tok) = self.tokens.get(self.pos) {
            match tok {
                Token::End(name) if name == "pre" => {
                    self.pos += 1;
                    break;
                }
                Token::Start { name, attrs, .. } if name == "code" => {
                    if lang.is_none() {
                        lang = extract_language(attrs);
                    }
                    self.pos += 1;
                }
                Token::Start { name, .. } if name == "br" => {
                    code.push('\n');
                    self.pos += 1;
                }
                Token::Text(t) => {
                    code.push_str(&decode_entities(t));
                    self.pos += 1;
                }
                _ => self.pos += 1,
            }
        }
        let body = code.trim_end_matches('\n');
        let fence_len = longest_run(body, b'`').max(2) + 1;
        let fence = "`".repeat(fence_len);
        let info = lang.unwrap_or_default();
        Some(format!("{fence}{info}\n{body}\n{fence}"))
    }

    fn render_list(
        &mut self,
        tag: &'a str,
        ordered: bool,
        mut index: usize,
        depth: usize,
    ) -> String {
        self.open.push(tag);
        let mut items = Vec::new();
        while let Some(tok) = self.tokens.get(self.pos) {
            match tok {
                Token::End(name) if name == tag => {
                    self.pos += 1;
                    break;
                }
                Token::End(name) if self.closes_ancestor(name, Some(tag)) => {
                    break;
                }
                Token::Start {
                    name, self_closing, ..
                } if name == "li" => {
                    self.pos += 1;
                    if *self_closing {
                        continue;
                    }
                    let blocks = self.render_blocks(Some("li"), depth + 1);
                    let marker = if ordered {
                        let m = format!("{index}. ");
                        index += 1;
                        m
                    } else {
                        "- ".to_owned()
                    };
                    let indent = " ".repeat(marker.len());
                    let body = join_list_blocks(blocks);
                    if body.is_empty() {
                        continue;
                    }
                    let mut lines = body.lines();
                    let first = lines.next().unwrap_or_default();
                    let mut item = format!("{marker}{first}");
                    for line in lines {
                        item.push('\n');
                        if !line.is_empty() {
                            item.push_str(&indent);
                            item.push_str(line);
                        }
                    }
                    items.push(item);
                }
                _ => self.pos += 1,
            }
        }
        self.open.pop();
        items.join("\n")
    }

    fn render_table(&mut self, depth: usize) -> String {
        self.open.push("table");
        let mut rows: Vec<Vec<String>> = Vec::new();
        while let Some(tok) = self.tokens.get(self.pos) {
            match tok {
                Token::End(name) if name == "table" => {
                    self.pos += 1;
                    break;
                }
                Token::End(name) if self.closes_ancestor(name, Some("table")) => {
                    break;
                }
                Token::Start {
                    name, self_closing, ..
                } if name == "tr" => {
                    self.pos += 1;
                    if *self_closing {
                        continue;
                    }
                    let row = self.render_table_row(depth + 1);
                    if !row.is_empty() {
                        rows.push(row);
                    }
                }
                _ => self.pos += 1,
            }
        }
        self.open.pop();
        let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
        if rows.is_empty() || cols == 0 {
            return String::new();
        }
        let fmt_row = |row: &[String]| {
            let cells = (0..cols)
                .map(|idx| row.get(idx).map(String::as_str).unwrap_or(""))
                .collect::<Vec<_>>();
            format!("| {} |", cells.join(" | "))
        };
        let mut out = vec![fmt_row(&rows[0])];
        let sep = vec!["---"; cols].join(" | ");
        out.push(format!("| {sep} |"));
        for row in &rows[1..] {
            out.push(fmt_row(row));
        }
        out.join("\n")
    }

    fn render_table_row(&mut self, depth: usize) -> Vec<String> {
        self.open.push("tr");
        let mut cells = Vec::new();
        while let Some(tok) = self.tokens.get(self.pos) {
            match tok {
                Token::End(name) if name == "tr" => {
                    self.pos += 1;
                    break;
                }
                Token::End(name) if self.closes_ancestor(name, Some("tr")) => {
                    break;
                }
                Token::Start {
                    name, self_closing, ..
                } if name == "th" || name == "td" => {
                    let close = name.as_str();
                    self.pos += 1;
                    if *self_closing {
                        cells.push(String::new());
                        continue;
                    }
                    let raw = self.render_inline_until(close, depth + 1);
                    cells.push(collapse_newlines(&raw).replace('|', "\\|"));
                }
                _ => self.pos += 1,
            }
        }
        self.open.pop();
        cells
    }
}

#[cfg(test)]
mod tests;
