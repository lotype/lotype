//! Mermaid diagram blocks for lotype documents, rendered natively via
//! `bezel-mermaid` with an optional GPUI preview and live-edit card.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod engine;

#[cfg(feature = "gpui")]
mod card;
#[cfg(feature = "gpui")]
mod fullscreen;
#[cfg(feature = "gpui")]
mod host;
#[cfg(feature = "gpui")]
mod render;
#[cfg(feature = "gpui")]
mod view;

use lotype_core::{BlockId, BlockSpec, Content, Document, Pos, Role, Schema, SlashItem};

pub use engine::{
    Code, Colors, DiagramError, DiagramOptions, Drawing, Host, Kind, Link, Metrics, Rgba, Style,
    detect_type, kind_label, render_svg, render_svg_with, supports, validate, validate_with,
};

#[cfg(feature = "gpui")]
pub use view::{DiagramBlocks, IconResolver, install};

/// Block type name for Mermaid diagrams.
pub const BLOCK_TYPE: &str = "diagram";

/// Markdown fenced-code tag used for Mermaid diagrams (` ```mermaid `).
pub const FENCE_TAG: &str = "mermaid";

/// [`BlockSpec`] for Mermaid diagrams: stores source text in `LoroText` with
/// [`Role::Code`], no block styling, and ` ```mermaid ` Markdown round-trip.
pub fn block_spec() -> BlockSpec {
    BlockSpec::new(BLOCK_TYPE, Content::Inline)
        .with_role(Role::Code)
        .without_style()
        .written_as_fence(FENCE_TAG)
        .with_hint("Mermaid diagrams")
}

/// Registers [`block_spec`] on `schema`.
pub fn extend_schema(schema: Schema) -> Schema {
    schema.block(block_spec())
}

/// Slash menu entry that inserts a Mermaid diagram block (`/mermaid`, `/diagram`).
pub fn slash_item() -> SlashItem {
    SlashItem {
        key: BLOCK_TYPE.to_owned(),
        title: "Diagram".to_owned(),
        subtext: "Mermaid diagram block".to_owned(),
        group: "Advanced".to_owned(),
        aliases: vec![
            "mermaid".to_owned(),
            "flowchart".to_owned(),
            "sequence".to_owned(),
            "erd".to_owned(),
            "gantt".to_owned(),
            "state".to_owned(),
            "chart".to_owned(),
        ],
        block_type: BLOCK_TYPE.to_owned(),
        attrs: Vec::new(),
    }
}

/// Reads the Mermaid source of a `diagram` block from `doc`, or `None` for other blocks.
pub fn block_source(doc: &Document, block: BlockId) -> Option<String> {
    if doc.block_type(block).ok().as_deref() != Some(BLOCK_TYPE) {
        return None;
    }
    doc.plain_text(block).ok()
}

/// Formats `source` as a valid CommonMark ` ```mermaid ` fenced block, choosing
/// a backtick fence longer than any backtick run inside `source`.
pub fn format_fenced_mermaid(source: &str) -> String {
    let ticks = longest_backtick_run(source).max(2) + 1;
    let fence = "`".repeat(ticks);
    let trimmed = source.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        format!("{fence}{FENCE_TAG}\n{fence}")
    } else {
        format!("{fence}{FENCE_TAG}\n{trimmed}\n{fence}")
    }
}

/// Returns `true` when the ordered text selection `(from, to)` lies solely
/// within `diagram` blocks.
pub fn is_diagram_selection(doc: &Document, from: Pos, to: Pos) -> bool {
    let is_diagram = |id: BlockId| doc.block_type(id).ok().as_deref() == Some(BLOCK_TYPE);
    let Ok(segments) = doc.segments(from, to) else {
        return false;
    };
    if segments.is_empty() {
        return is_diagram(from.block) && is_diagram(to.block);
    }
    segments.iter().all(|(block, _)| is_diagram(*block))
}

/// Selection formatting toolbar policy: returns `false` inside `diagram` blocks.
pub fn allows_selection_toolbar(doc: &Document, from: Pos, to: Pos) -> bool {
    !is_diagram_selection(doc, from, to)
}

fn longest_backtick_run(text: &str) -> usize {
    let mut best = 0usize;
    let mut current = 0usize;
    for byte in text.bytes() {
        if byte == b'`' {
            current += 1;
            if current > best {
                best = current;
            }
        } else {
            current = 0;
        }
    }
    best
}
