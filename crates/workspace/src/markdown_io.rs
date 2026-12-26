//! One-way Markdown vault mirror/export (with YAML frontmatter and dynamic
//! `[[Title]]` resolution) and manual `.md` file import into a new page.

use std::fs;
use std::path::{Path, PathBuf};

use lotype_core::Document;

use crate::{Manifest, PageMeta, Result, wikilink};

/// Parsed YAML frontmatter subset produced by [`parse_frontmatter`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedFrontmatter {
    /// Optional title from frontmatter.
    pub title: Option<String>,
    /// Optional icon string.
    pub icon: Option<String>,
    /// Parsed tags list.
    pub tags: Vec<String>,
    /// Favorite flag.
    pub favorite: bool,
}

/// Formats built-in [`PageMeta`] as a YAML frontmatter header block.
pub fn format_frontmatter(meta: &PageMeta) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("id: {}\n", yaml_quote(meta.id.as_str())));
    out.push_str(&format!("title: {}\n", yaml_quote(&meta.title)));
    if let Some(icon) = &meta.icon {
        out.push_str(&format!("icon: {}\n", yaml_quote(icon)));
    }
    if meta.tags.is_empty() {
        out.push_str("tags: []\n");
    } else {
        let items: Vec<String> = meta.tags.iter().map(|t| yaml_quote(t)).collect();
        out.push_str(&format!("tags: [{}]\n", items.join(", ")));
    }
    out.push_str(&format!("favorite: {}\n", meta.favorite));
    out.push_str(&format!("created_at: {}\n", meta.created_at));
    out.push_str(&format!("updated_at: {}\n", meta.updated_at));
    out.push_str("---\n\n");
    out
}

/// Parses a minimal YAML frontmatter header from Markdown content, returning
/// the extracted metadata and the remaining Markdown body.
pub fn parse_frontmatter(raw: &str) -> (ParsedFrontmatter, &str) {
    let Some(after_open) = raw
        .strip_prefix("---\n")
        .or_else(|| raw.strip_prefix("---\r\n"))
    else {
        return (ParsedFrontmatter::default(), raw);
    };
    if let Some(rest) = after_open
        .strip_prefix("---\n")
        .or_else(|| after_open.strip_prefix("---\r\n"))
    {
        return (
            ParsedFrontmatter::default(),
            rest.trim_start_matches(['\r', '\n']),
        );
    }
    if after_open == "---" {
        return (ParsedFrontmatter::default(), "");
    }
    let end_marker = after_open
        .find("\n---\n")
        .map(|i| (i, 5))
        .or_else(|| after_open.find("\n---\r\n").map(|i| (i, 6)))
        .or_else(|| {
            after_open
                .strip_suffix("\n---")
                .map(|prefix| (prefix.len(), 4))
        });
    let Some((header_end, marker_len)) = end_marker else {
        return (ParsedFrontmatter::default(), raw);
    };
    let header = &after_open[..header_end];
    let body = after_open[header_end + marker_len..].trim_start_matches(['\r', '\n']);

    let mut fm = ParsedFrontmatter::default();
    let mut in_tags_list = false;
    for line in header.lines() {
        let trimmed = line.trim();
        if in_tags_list {
            if let Some(item) = trimmed.strip_prefix("- ") {
                let tag = yaml_unquote(item.trim());
                if !tag.is_empty() {
                    fm.tags.push(tag);
                }
                continue;
            }
            in_tags_list = false;
        }
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "title" => fm.title = Some(yaml_unquote(value)).filter(|s| !s.is_empty()),
            "icon" => fm.icon = Some(yaml_unquote(value)).filter(|s| !s.is_empty()),
            "favorite" => fm.favorite = matches!(value, "true" | "yes" | "1"),
            "tags" => {
                if value.is_empty() {
                    in_tags_list = true;
                } else if let Some(inner) =
                    value.strip_prefix('[').and_then(|v| v.strip_suffix(']'))
                {
                    for part in split_inline_array(inner) {
                        let tag = yaml_unquote(part.trim());
                        if !tag.is_empty() {
                            fm.tags.push(tag);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (fm, body)
}

/// Renders one page as Markdown with YAML frontmatter and dynamic wikilink titles.
pub fn render_page_markdown(meta: &PageMeta, doc: &Document, manifest: &Manifest) -> String {
    let front = format_frontmatter(meta);
    let body = doc.to_markdown_with(|atom| {
        wikilink::markdown_override(atom, |page_id| {
            manifest.page(&crate::PageId::new(page_id)).map(|p| p.title)
        })
    });
    format!("{front}{body}")
}

/// Writes pre-rendered Markdown for `meta` into `vault_dir` and returns its path.
pub fn write_mirrored_markdown(
    vault_dir: &Path,
    meta: &PageMeta,
    markdown: &str,
) -> Result<PathBuf> {
    fs::create_dir_all(vault_dir)?;
    let filename = mirror_filename(meta);
    let path = vault_dir.join(filename);
    fs::write(&path, markdown)?;
    Ok(path)
}

/// Writes one mirrored `.md` file for `meta` into `vault_dir` and returns its path.
pub fn write_mirrored_page(
    vault_dir: &Path,
    meta: &PageMeta,
    doc: &Document,
    manifest: &Manifest,
) -> Result<PathBuf> {
    let markdown = render_page_markdown(meta, doc, manifest);
    write_mirrored_markdown(vault_dir, meta, &markdown)
}

/// Computes a deterministic, cross-platform filename for a mirrored page.
pub fn mirror_filename(meta: &PageMeta) -> String {
    let slug = slugify(&meta.title);
    format!("{slug}-{}.md", meta.id.short())
}

/// Removes stale mirrored `.md` files belonging to `page_id` after a rename or deletion.
pub fn remove_mirrored_page(vault_dir: &Path, page_id: &crate::PageId) -> Result<()> {
    if !vault_dir.exists() {
        return Ok(());
    }
    let suffix = format!("-{}.md", page_id.short());
    for entry in fs::read_dir(vault_dir)? {
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str()
            && name.ends_with(&suffix)
        {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Reads a `.md` file from disk, returning parsed frontmatter, fallback title, and body.
pub fn read_markdown_file(path: &Path) -> Result<(ParsedFrontmatter, String, String)> {
    let raw = fs::read_to_string(path)?;
    let (fm, body) = parse_frontmatter(&raw);
    let fallback_title = fm
        .title
        .clone()
        .or_else(|| path.file_stem().and_then(|s| s.to_str()).map(str::to_owned))
        .unwrap_or_else(|| "Untitled".to_owned());
    Ok((fm, fallback_title, body.to_owned()))
}

fn slugify(title: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.trim().chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                slug.push(lower);
            }
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let trimmed = slug.trim_end_matches('-');
    if trimmed.is_empty() {
        "untitled".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn split_inline_array(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut quote: Option<char> = None;
    let mut chars = inner.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        match quote {
            Some('"') => {
                if ch == '\\' {
                    chars.next();
                } else if ch == '"' {
                    quote = None;
                }
            }
            Some('\'') if ch == '\'' => {
                if matches!(chars.peek(), Some((_, '\''))) {
                    chars.next();
                } else {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                ',' => {
                    parts.push(&inner[start..idx]);
                    start = idx + 1;
                }
                _ => {}
            },
            _ => {}
        }
    }
    parts.push(&inner[start..]);
    parts
}

fn yaml_quote(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ => escaped.push(ch),
        }
    }
    format!("\"{escaped}\"")
}

fn yaml_unquote(value: &str) -> String {
    let value = value.trim();
    if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return inner.replace("''", "'");
    }
    value.to_owned()
}
