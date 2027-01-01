//! Intermediate document tree built directly from [`lotype_core::Document`]
//! (never through lossy Markdown), preserving colors, underline, alignment,
//! inline atoms, tables, alerts, page breaks, Mermaid diagrams, and LaTeX math.

use lotype_core::{AlertKind, Align, Atom, BlockId, Document, Span, Value, attr, block, mark};

use crate::{ExportFont, ExportMetadata, ExportOptions, Margins, PageSize};

/// Callback mapping an asset reference (e.g. `lotype://asset/...`) to raw bytes and extension.
pub type AssetResolver<'a> = &'a dyn Fn(&str) -> Option<(Vec<u8>, String)>;

/// Callback resolving a `page_link` atom's `page_id` to its current display title.
pub type LinkResolver<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Complete exportable document ready for DOCX or PDF rendering.
#[derive(Debug, Clone)]
pub struct ExportDoc {
    /// Document title shown in header/properties.
    pub title: String,
    /// Optional metadata summary (tags, dates, icon).
    pub metadata: Option<ExportMetadata>,
    /// Ordered sequence of sections (one for single-page, multiple for subtree).
    pub sections: Vec<ExportSection>,
    /// Rendering options.
    pub options: ExportOptions,
}

/// One page inside an [`ExportDoc`].
#[derive(Debug, Clone)]
pub struct ExportSection {
    /// Page title.
    pub title: String,
    /// Optional metadata for this page.
    pub metadata: Option<ExportMetadata>,
    /// Ordered blocks in reading order with nesting depth.
    pub blocks: Vec<ExportBlock>,
}

/// One block in the intermediate representation.
#[derive(Debug, Clone)]
pub enum ExportBlock {
    /// Heading (`level` in 1..=5).
    Heading {
        /// Heading level (`1..=5`).
        level: u8,
        /// Horizontal alignment.
        align: Align,
        /// Rich inline runs.
        inlines: Vec<ExportInline>,
    },
    /// Standard text paragraph.
    Paragraph {
        /// Nesting indentation depth.
        depth: usize,
        /// Horizontal alignment.
        align: Align,
        /// Optional block text color name.
        text_color: Option<String>,
        /// Optional block background color name.
        bg_color: Option<String>,
        /// Rich inline runs.
        inlines: Vec<ExportInline>,
    },
    /// List item (bullet, numbered, checklist, or toggle).
    ListItem {
        /// Nesting depth.
        depth: usize,
        /// Marker flavor.
        kind: ExportListKind,
        /// Rich inline runs.
        inlines: Vec<ExportInline>,
    },
    /// Block quote.
    Quote {
        /// Nesting depth.
        depth: usize,
        /// Rich inline runs.
        inlines: Vec<ExportInline>,
    },
    /// GitHub-style alert callout.
    Alert {
        /// Alert category.
        kind: AlertKind,
        /// Body blocks inside the alert.
        children: Vec<ExportBlock>,
    },
    /// Code block with optional language tag.
    Code {
        /// Optional language identifier.
        language: Option<String>,
        /// Source code text.
        code: String,
    },
    /// Display LaTeX math block rendered to SVG alongside raw TeX fallback.
    Math {
        /// Raw LaTeX source.
        tex: String,
        /// Rendered SVG bytes when KaTeX succeeded.
        svg: Option<String>,
    },
    /// Mermaid diagram block rendered to SVG alongside raw source fallback.
    Diagram {
        /// Raw Mermaid source.
        source: String,
        /// Rendered SVG string when `bezel-mermaid` succeeded.
        svg: Option<String>,
    },
    /// Data table where row 0 is treated as the header row.
    Table {
        /// Table rows containing cell inline runs.
        rows: Vec<Vec<Vec<ExportInline>>>,
    },
    /// Horizontal rule.
    Divider,
    /// Explicit page break.
    PageBreak,
    /// Embedded or referenced image.
    Image {
        /// Caption text.
        caption: String,
        /// Original reference URL/URI.
        url: String,
        /// Resolved binary bytes and lowercase file extension.
        bytes: Option<(Vec<u8>, String)>,
    },
    /// File attachment link.
    File {
        /// Display name.
        name: String,
        /// URL or workspace reference.
        url: String,
    },
}

/// Marker flavor for an [`ExportBlock::ListItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportListKind {
    /// Unordered bullet item.
    Bullet,
    /// Ordered item with computed number.
    Numbered(i64),
    /// Task list item with checked state.
    Check(bool),
    /// Collapsible toggle list item.
    Toggle,
}

/// Inline content inside a paragraph, heading, list item, quote, or table cell.
#[derive(Debug, Clone)]
pub enum ExportInline {
    /// Styled text run.
    Text {
        /// Text content.
        text: String,
        /// Formatting flags & colors.
        style: InlineStyle,
    },
    /// Inline LaTeX equation with optional SVG output.
    Math {
        /// Raw LaTeX source.
        tex: String,
        /// Rendered SVG markup when typesetting succeeded.
        svg: Option<String>,
    },
    /// Soft/hard line break inside a block.
    LineBreak,
}

/// Character formatting attached to an [`ExportInline::Text`] run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineStyle {
    /// Bold weight.
    pub bold: bool,
    /// Italic slant.
    pub italic: bool,
    /// Underline decoration.
    pub underline: bool,
    /// Strikethrough decoration.
    pub strike: bool,
    /// Inline monospace code.
    pub code: bool,
    /// Hyperlink URL.
    pub link: Option<String>,
    /// Named Lotype text color (e.g. `"red"`, `"blue"`).
    pub text_color: Option<String>,
    /// Named Lotype highlight color.
    pub bg_color: Option<String>,
}

/// Builds an [`ExportDoc`] from a single [`Document`].
pub fn build_single(
    title: impl Into<String>,
    doc: &Document,
    metadata: Option<ExportMetadata>,
    options: ExportOptions,
    resolve_asset: AssetResolver<'_>,
    resolve_link: LinkResolver<'_>,
) -> ExportDoc {
    let title = title.into();
    let section = build_section(
        title.clone(),
        doc,
        metadata.clone(),
        resolve_asset,
        resolve_link,
    );
    ExportDoc {
        title,
        metadata,
        sections: vec![section],
        options,
    }
}

/// Builds an [`ExportSection`] directly from `doc`.
pub fn build_section(
    title: String,
    doc: &Document,
    metadata: Option<ExportMetadata>,
    resolve_asset: AssetResolver<'_>,
    resolve_link: LinkResolver<'_>,
) -> ExportSection {
    let mut blocks = Vec::new();
    collect_children(doc, None, 0, &mut blocks, resolve_asset, resolve_link);
    ExportSection {
        title,
        metadata,
        blocks,
    }
}

fn collect_children(
    doc: &Document,
    parent: Option<BlockId>,
    depth: usize,
    out: &mut Vec<ExportBlock>,
    resolve_asset: AssetResolver<'_>,
    resolve_link: LinkResolver<'_>,
) {
    let Ok(children) = doc.children(parent) else {
        return;
    };
    let mut list_num = None;
    for id in children {
        let Ok(kind) = doc.block_type(id) else {
            continue;
        };
        list_num = doc.list_number(id, list_num);
        let align = doc.alignment(id);
        let text_color = read_str_attr(doc, id, attr::TEXT_COLOR);
        let bg_color = read_str_attr(doc, id, attr::BACKGROUND_COLOR);
        let inlines = doc
            .spans(id)
            .map(|spans| convert_spans(doc, &spans, resolve_link))
            .unwrap_or_default();

        match kind.as_str() {
            block::HEADING => {
                let level = doc.heading_level(id).clamp(1, 5) as u8;
                out.push(ExportBlock::Heading {
                    level,
                    align,
                    inlines,
                });
            }
            block::PARAGRAPH => {
                out.push(ExportBlock::Paragraph {
                    depth,
                    align,
                    text_color,
                    bg_color,
                    inlines,
                });
                collect_children(doc, Some(id), depth + 1, out, resolve_asset, resolve_link);
            }
            block::BULLET_LIST_ITEM => {
                out.push(ExportBlock::ListItem {
                    depth,
                    kind: ExportListKind::Bullet,
                    inlines,
                });
                collect_children(doc, Some(id), depth + 1, out, resolve_asset, resolve_link);
            }
            block::NUMBERED_LIST_ITEM => {
                out.push(ExportBlock::ListItem {
                    depth,
                    kind: ExportListKind::Numbered(list_num.unwrap_or(1)),
                    inlines,
                });
                collect_children(doc, Some(id), depth + 1, out, resolve_asset, resolve_link);
            }
            block::CHECK_LIST_ITEM => {
                out.push(ExportBlock::ListItem {
                    depth,
                    kind: ExportListKind::Check(doc.is_checked(id)),
                    inlines,
                });
                collect_children(doc, Some(id), depth + 1, out, resolve_asset, resolve_link);
            }
            block::TOGGLE_LIST_ITEM => {
                out.push(ExportBlock::ListItem {
                    depth,
                    kind: ExportListKind::Toggle,
                    inlines,
                });
                collect_children(doc, Some(id), depth + 1, out, resolve_asset, resolve_link);
            }
            block::QUOTE => {
                out.push(ExportBlock::Quote { depth, inlines });
                collect_children(doc, Some(id), depth + 1, out, resolve_asset, resolve_link);
            }
            block::ALERT => {
                let mut alert_children = Vec::new();
                collect_children(
                    doc,
                    Some(id),
                    0,
                    &mut alert_children,
                    resolve_asset,
                    resolve_link,
                );
                out.push(ExportBlock::Alert {
                    kind: doc.alert_kind(id),
                    children: alert_children,
                });
            }
            block::CODE_BLOCK => {
                out.push(ExportBlock::Code {
                    language: read_str_attr(doc, id, attr::LANGUAGE).filter(|s| !s.is_empty()),
                    code: doc.plain_text(id).unwrap_or_default(),
                });
            }
            block::DIVIDER => out.push(ExportBlock::Divider),
            block::PAGE_BREAK => out.push(ExportBlock::PageBreak),
            block::IMAGE => {
                let url = read_str_attr(doc, id, attr::URL).unwrap_or_default();
                let caption = read_str_attr(doc, id, attr::CAPTION).unwrap_or_default();
                let bytes = resolve_asset(&url);
                out.push(ExportBlock::Image {
                    caption,
                    url,
                    bytes,
                });
            }
            block::FILE => {
                out.push(ExportBlock::File {
                    name: read_str_attr(doc, id, attr::NAME).unwrap_or_default(),
                    url: read_str_attr(doc, id, attr::URL).unwrap_or_default(),
                });
            }
            block::TABLE => {
                let rows = collect_table(doc, id, resolve_link);
                if !rows.is_empty() {
                    out.push(ExportBlock::Table { rows });
                }
            }
            other if other == lotype_math::BLOCK_TYPE => {
                let tex = doc.plain_text(id).unwrap_or_default();
                let svg = lotype_math::to_svg_display(&tex, 16.0, "#111827", 40.0).ok();
                out.push(ExportBlock::Math { tex, svg });
            }
            other if other == lotype_diagram::BLOCK_TYPE => {
                let source = doc.plain_text(id).unwrap_or_default();
                let opts = lotype_diagram::DiagramOptions::default();
                let svg = lotype_diagram::render_svg_with(&source, &opts, &lotype_diagram::Metrics)
                    .ok()
                    .map(|drawing| drawing.svg);
                out.push(ExportBlock::Diagram { source, svg });
            }
            _ => {
                if !inlines.is_empty() {
                    out.push(ExportBlock::Paragraph {
                        depth,
                        align,
                        text_color,
                        bg_color,
                        inlines,
                    });
                }
                collect_children(doc, Some(id), depth + 1, out, resolve_asset, resolve_link);
            }
        }
    }
}

fn collect_table(
    doc: &Document,
    table_id: BlockId,
    resolve_link: LinkResolver<'_>,
) -> Vec<Vec<Vec<ExportInline>>> {
    let (Ok(rows), Ok(cols)) = (doc.children(Some(table_id)), doc.columns(table_id)) else {
        return Vec::new();
    };
    if cols.is_empty() {
        return Vec::new();
    }
    rows.into_iter()
        .map(|row_id| {
            cols.iter()
                .map(|col_id| {
                    doc.cell(row_id, *col_id)
                        .and_then(|cell| doc.spans(cell))
                        .map(|spans| convert_spans(doc, &spans, resolve_link))
                        .unwrap_or_default()
                })
                .collect()
        })
        .collect()
}

fn convert_spans(
    doc: &Document,
    spans: &[Span],
    resolve_link: LinkResolver<'_>,
) -> Vec<ExportInline> {
    let mut out = Vec::new();
    for span in spans {
        let style = style_from_span(span);
        if let Some(atom) = &span.atom {
            out.push(convert_atom(doc, atom, style, resolve_link));
            continue;
        }
        let mut parts = span.text.split('\n').peekable();
        while let Some(part) = parts.next() {
            if !part.is_empty() {
                out.push(ExportInline::Text {
                    text: part.to_owned(),
                    style: style.clone(),
                });
            }
            if parts.peek().is_some() {
                out.push(ExportInline::LineBreak);
            }
        }
    }
    out
}

fn convert_atom(
    doc: &Document,
    atom: &Atom,
    mut style: InlineStyle,
    resolve_link: LinkResolver<'_>,
) -> ExportInline {
    if atom.name == lotype_math::INLINE_TYPE
        && let Some(Value::Str(tex)) = atom.attrs.get(lotype_math::TEX_ATTR)
    {
        let svg = lotype_math::to_svg(tex, false, 16.0, "#111827").ok();
        return ExportInline::Math {
            tex: tex.clone(),
            svg,
        };
    }
    if atom.name == "page_link" {
        let id = match atom.attrs.get("page_id") {
            Some(Value::Str(s)) => s.as_str(),
            _ => "",
        };
        let fallback = match atom.attrs.get("title") {
            Some(Value::Str(s)) => s.clone(),
            _ => String::new(),
        };
        let title = resolve_link(id)
            .filter(|t| !t.is_empty())
            .unwrap_or(fallback);
        style.underline = true;
        style.text_color = Some("blue".to_owned());
        return ExportInline::Text { text: title, style };
    }
    let text = doc
        .schema()
        .inline_spec(&atom.name)
        .map(|spec| spec.text(atom))
        .unwrap_or_default();
    ExportInline::Text { text, style }
}

fn style_from_span(span: &Span) -> InlineStyle {
    let on = |name: &str| {
        span.marks
            .get(name)
            .is_some_and(|v| *v != Value::Bool(false))
    };
    let str_val = |name: &str| match span.marks.get(name) {
        Some(Value::Str(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    };
    InlineStyle {
        bold: on(mark::BOLD),
        italic: on(mark::ITALIC),
        underline: on(mark::UNDERLINE),
        strike: on(mark::STRIKE),
        code: on(mark::CODE),
        link: str_val(mark::LINK),
        text_color: str_val(mark::TEXT_COLOR),
        bg_color: str_val(mark::BACKGROUND_COLOR),
    }
}

fn read_str_attr(doc: &Document, block: BlockId, key: &str) -> Option<String> {
    match doc.attr(block, key) {
        Ok(Some(Value::Str(s))) => Some(s),
        _ => None,
    }
}

/// Resolves a named Lotype color into an RGB hex string (without leading `#`).
pub fn named_color_hex(name: &str) -> &'static str {
    match name {
        "gray" | "grey" => "6B7280",
        "brown" => "92400E",
        "red" => "DC2626",
        "orange" => "EA580C",
        "yellow" => "CA8A04",
        "green" => "16A34A",
        "blue" => "2563EB",
        "purple" => "9333EA",
        "pink" => "DB2777",
        _ => "1F2937",
    }
}

/// Resolves a named Lotype background color into a soft tint RGB hex string.
pub fn named_bg_hex(name: &str) -> &'static str {
    match name {
        "gray" | "grey" => "F3F4F6",
        "brown" => "FEF3C7",
        "red" => "FEE2E2",
        "orange" => "FFEDD5",
        "yellow" => "FEF9C3",
        "green" => "DCFCE7",
        "blue" => "DBEAFE",
        "purple" => "F3E8FF",
        "pink" => "FCE7F3",
        _ => "F3F4F6",
    }
}

/// Returns paper dimensions `(width_mm, height_mm)`.
pub fn page_size_mm(size: PageSize) -> (f32, f32) {
    match size {
        PageSize::A4 => (210.0, 297.0),
        PageSize::Letter => (215.9, 279.4),
    }
}

/// Returns margin values in typographic points for a preset.
pub fn margins_mm(margins: Margins) -> f32 {
    match margins {
        Margins::Narrow => 12.7,
        Margins::Normal => 20.0,
        Margins::Wide => 28.0,
    }
}

/// Returns a font family label suited for DOCX and Typst.
pub fn font_family(font: ExportFont) -> &'static str {
    match font {
        ExportFont::Sans => "Helvetica",
        ExportFont::Serif => "Georgia",
        ExportFont::Mono => "Menlo",
    }
}

/// Returns whether `url` uses an allowed external hyperlink scheme
/// (`http://`, `https://`, or `mailto:`) without control characters.
pub fn is_safe_link_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}
