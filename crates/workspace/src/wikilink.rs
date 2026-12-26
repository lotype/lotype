//! Wikilink inline atom (`page_link`) storing a stable `page_id` while
//! resolving display titles dynamically from the workspace manifest.

use lotype_core::{Atom, BlockId, Document, InlineSpec, Schema, Value};

/// Inline atom type name for page wikilinks.
pub const INLINE_TYPE: &str = "page_link";

/// Atom attribute storing the stable target [`crate::PageId`].
pub const PAGE_ID_ATTR: &str = "page_id";

/// Atom attribute storing a fallback display title (used before lookup or for dangling links).
pub const TITLE_ATTR: &str = "title";

/// A single wikilink extracted from a document block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedLink {
    /// Block containing the link atom.
    pub block_id: BlockId,
    /// Target page ID stored in the atom.
    pub target_page_id: String,
    /// Fallback title stored on the atom.
    pub fallback_title: String,
    /// Snippet of the surrounding block plain text.
    pub snippet: String,
}

/// [`InlineSpec`] for `page_link` atoms.
pub fn inline_spec() -> InlineSpec {
    InlineSpec::new(INLINE_TYPE, plain_text).with_hint("page wikilink (`[[Title]]`)")
}

/// Registers the `page_link` inline atom on `schema`.
pub fn extend_schema(schema: Schema) -> Schema {
    schema.inline(inline_spec())
}

/// Builds a `page_link` [`Atom`] pointing at `page_id` with a fallback `title`.
pub fn make_atom(page_id: &str, title: &str) -> Atom {
    Atom::new(INLINE_TYPE)
        .attr(PAGE_ID_ATTR, page_id)
        .attr(TITLE_ATTR, title)
}

/// Reads `(page_id, fallback_title)` from a `page_link` atom.
pub fn read_atom(atom: &Atom) -> Option<(String, String)> {
    if atom.name != INLINE_TYPE {
        return None;
    }
    let page_id = match atom.attrs.get(PAGE_ID_ATTR) {
        Some(Value::Str(id)) if !id.is_empty() => id.clone(),
        _ => return None,
    };
    let title = match atom.attrs.get(TITLE_ATTR) {
        Some(Value::Str(t)) => t.clone(),
        _ => String::new(),
    };
    Some((page_id, title))
}

/// Plain text representation used when no manifest lookup is available.
fn plain_text(atom: &Atom) -> String {
    match atom.attrs.get(TITLE_ATTR) {
        Some(Value::Str(title)) if !title.is_empty() => format!("[[{title}]]"),
        _ => String::new(),
    }
}

/// Returns every block holding inline content in reading order, expanding
/// table blocks into their row-major cells while skipping `TABLE_ROW` containers.
pub fn inline_content_blocks(doc: &Document) -> Vec<BlockId> {
    let mut out = Vec::new();
    for id in doc.blocks() {
        match doc.block_type(id).ok().as_deref() {
            Some(lotype_core::block::TABLE) => {
                let (Ok(rows), Ok(cols)) = (doc.children(Some(id)), doc.columns(id)) else {
                    continue;
                };
                for row_id in rows {
                    for col_id in &cols {
                        if let Ok(cell_id) = doc.cell(row_id, *col_id) {
                            out.push(cell_id);
                        }
                    }
                }
            }
            Some(lotype_core::block::TABLE_ROW) => {}
            _ => out.push(id),
        }
    }
    out
}

/// Extracts every `page_link` atom inside `doc` (including table cells).
pub fn extract_links(doc: &Document) -> Vec<ExtractedLink> {
    let mut out = Vec::new();
    for block_id in inline_content_blocks(doc) {
        let Ok(spans) = doc.spans(block_id) else {
            continue;
        };
        let snippet = doc
            .plain_text(block_id)
            .unwrap_or_default()
            .chars()
            .take(180)
            .collect::<String>();
        for span in spans {
            if let Some(atom) = &span.atom
                && let Some((target_page_id, fallback_title)) = read_atom(atom)
            {
                out.push(ExtractedLink {
                    block_id,
                    target_page_id,
                    fallback_title,
                    snippet: snippet.clone(),
                });
            }
        }
    }
    out
}

/// Formats a `page_link` atom as verbatim `[[Title]]` Markdown using `resolve_title`.
pub fn markdown_override(
    atom: &Atom,
    resolve_title: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let (page_id, fallback) = read_atom(atom)?;
    let title = resolve_title(&page_id)
        .filter(|t| !t.is_empty())
        .unwrap_or(fallback);
    if title.is_empty() {
        return Some(String::new());
    }
    let clean = title.replace(['\n', '\r'], " ").replace("]]", "] ]");
    Some(format!("[[{clean}]]"))
}
