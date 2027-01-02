//! Style inspection and Markdown text formatting helpers for HTML conversion.

use super::parse::attr;

fn style_prop<'a>(attrs: &'a [(String, String)], prop: &str) -> Option<&'a str> {
    let style = attr(attrs, "style")?;
    style.split(';').find_map(|decl| {
        let (k, v) = decl.split_once(':')?;
        k.trim().eq_ignore_ascii_case(prop).then_some(v.trim())
    })
}

pub(super) fn is_bold(name: &str, attrs: &[(String, String)]) -> bool {
    if let Some(w) = style_prop(attrs, "font-weight").map(str::to_ascii_lowercase) {
        if matches!(w.as_str(), "bold" | "bolder") || w.parse::<u16>().is_ok_and(|n| n >= 600) {
            return true;
        }
        if matches!(w.as_str(), "normal" | "lighter") || w.parse::<u16>().is_ok_and(|n| n < 600) {
            return false;
        }
    }
    matches!(name, "strong" | "b")
}

pub(super) fn is_italic(name: &str, attrs: &[(String, String)]) -> bool {
    if let Some(s) = style_prop(attrs, "font-style") {
        let s = s.to_ascii_lowercase();
        if s == "italic" || s == "oblique" {
            return true;
        }
        if s == "normal" {
            return false;
        }
    }
    matches!(name, "em" | "i")
}

pub(super) fn is_strike(name: &str, attrs: &[(String, String)]) -> bool {
    if let Some(d) =
        style_prop(attrs, "text-decoration").or_else(|| style_prop(attrs, "text-decoration-line"))
    {
        let d = d.to_ascii_lowercase();
        if d.contains("line-through") {
            return true;
        }
        if d == "none" {
            return false;
        }
    }
    matches!(name, "s" | "del" | "strike")
}

pub(super) fn extract_language(attrs: &[(String, String)]) -> Option<String> {
    if let Some(lang) = attr(attrs, "data-language").or_else(|| attr(attrs, "data-lang")) {
        let trimmed = lang.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    let class = attr(attrs, "class")?;
    for token in class.split_whitespace() {
        if let Some(lang) = token
            .strip_prefix("language-")
            .or_else(|| token.strip_prefix("lang-"))
            && !lang.is_empty()
        {
            return Some(lang.to_owned());
        }
    }
    None
}

pub(super) fn wrap_marker(marker: &str, inner: &str) -> String {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return inner.to_owned();
    }
    let lead_end = inner.find(trimmed).unwrap_or(0);
    let trail_start = lead_end + trimmed.len();
    format!(
        "{}{marker}{trimmed}{marker}{}",
        &inner[..lead_end],
        &inner[trail_start..]
    )
}

pub(super) fn format_inline_code(code: &str) -> String {
    if code.is_empty() {
        return String::new();
    }
    let fence = "`".repeat(longest_run(code, b'`') + 1);
    let needs_pad = code.starts_with('`')
        || code.ends_with('`')
        || (code.starts_with(' ') && code.ends_with(' ') && code.chars().any(|c| c != ' '));
    if needs_pad {
        format!("{fence} {code} {fence}")
    } else {
        format!("{fence}{code}{fence}")
    }
}

pub(super) fn format_link_dest(dest: &str) -> String {
    let clean: String = dest.chars().filter(|c| !c.is_control()).collect();
    if clean.contains([' ', '(', ')', '<', '>']) {
        let escaped = clean.replace('<', "%3C").replace('>', "%3E");
        format!("<{escaped}>")
    } else {
        clean
    }
}

pub(super) fn escape_link_label(label: &str) -> String {
    label
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

pub(super) fn has_scheme_ignore_ascii_case(url: &str, scheme: &str) -> bool {
    let stripped: String = url
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
        .collect();
    stripped
        .get(..scheme.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
}

pub(super) fn longest_run(s: &str, needle: u8) -> usize {
    let (mut best, mut cur) = (0, 0);
    for &b in s.as_bytes() {
        if b == needle {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

pub(super) fn append_collapsed(out: &mut String, text: &str) {
    let mut prev_space = out.ends_with([' ', '\n']);
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0c') {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
}

pub(super) fn append_inline_fragment(out: &mut String, fragment: &str) {
    if fragment.is_empty() {
        return;
    }
    if fragment.starts_with(' ') && out.ends_with(' ') {
        out.push_str(fragment.trim_start_matches(' '));
    } else {
        out.push_str(fragment);
    }
}

pub(super) fn normalize_block_text(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches('\n')
        .to_owned()
}

pub(super) fn collapse_newlines(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn join_blocks(blocks: Vec<String>) -> String {
    blocks
        .into_iter()
        .filter(|b| !b.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn join_list_blocks(blocks: Vec<String>) -> String {
    let mut out = String::new();
    for block in blocks.into_iter().filter(|b| !b.is_empty()) {
        if !out.is_empty() {
            if is_list_block(&block) {
                out.push('\n');
            } else {
                out.push_str("\n\n");
            }
        }
        out.push_str(&block);
    }
    out
}

fn is_list_block(block: &str) -> bool {
    if block.starts_with("- ") {
        return true;
    }
    let digits = block.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && block[digits..].starts_with(". ")
}
