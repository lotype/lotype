//! DOCX backend powered by `docx-rs`, rendering directly from [`ExportDoc`].

use std::io::Cursor;

use docx_rs::{
    AlignmentType, BreakType, Docx, Hyperlink, HyperlinkType, IndentLevel, Paragraph, Run,
    RunFonts, Shading, ShdType, Style, StyleType, Table, TableBorders, TableCell, TableCellBorders,
    TableRow, WidthType,
};
use lotype_core::Align;

use crate::ir::{
    ExportBlock, ExportDoc, ExportInline, ExportListKind, InlineStyle, font_family,
    is_safe_link_url, margins_mm, named_bg_hex, named_color_hex, page_size_mm,
};
use crate::{ExportError, Result};

fn heading_size(level: u8) -> usize {
    match level.clamp(1, 5) {
        1 => 40,
        2 => 32,
        3 => 28,
        4 => 24,
        _ => 22,
    }
}

/// Exports `doc` to `.docx` bytes.
pub fn export_docx(doc: &ExportDoc) -> Result<Vec<u8>> {
    let (w_mm, h_mm) = page_size_mm(doc.options.page_size);
    let margin_twips = mm_to_twips(margins_mm(doc.options.margins));
    let mut docx = Docx::new()
        .page_size(mm_to_twips(w_mm), mm_to_twips(h_mm))
        .page_margin(
            docx_rs::PageMargin::new()
                .top(margin_twips as i32)
                .bottom(margin_twips as i32)
                .left(margin_twips as i32)
                .right(margin_twips as i32),
        );

    let base_font = font_family(doc.options.font);
    for level in 1u8..=5 {
        let style = Style::new(format!("Heading{level}"), StyleType::Paragraph)
            .name(format!("heading {level}"))
            .based_on("Normal")
            .next("Normal")
            .outline_lvl(usize::from(level - 1))
            .size(heading_size(level))
            .bold()
            .fonts(RunFonts::new().ascii(base_font));
        docx = docx.add_style(style);
    }
    if doc.options.include_toc {
        docx = docx.add_paragraph(
            Paragraph::new().add_run(
                Run::new()
                    .add_text("Table of Contents")
                    .bold()
                    .size(28)
                    .fonts(RunFonts::new().ascii(base_font)),
            ),
        );
        for section in &doc.sections {
            for block in &section.blocks {
                if let ExportBlock::Heading { level, inlines, .. } = block {
                    let label = inlines_plain(inlines);
                    let indent = i32::from((*level).clamp(1, 5) - 1) * 240;
                    docx = docx.add_paragraph(
                        Paragraph::new()
                            .indent(Some(indent), None, None, None)
                            .add_run(
                                Run::new()
                                    .add_text(label)
                                    .size(20)
                                    .fonts(RunFonts::new().ascii(base_font)),
                            ),
                    );
                }
            }
        }
        docx = docx.add_paragraph(Paragraph::new().add_run(Run::new().add_break(BreakType::Page)));
    }

    for (idx, section) in doc.sections.iter().enumerate() {
        if idx > 0 {
            docx =
                docx.add_paragraph(Paragraph::new().add_run(Run::new().add_break(BreakType::Page)));
        }
        if doc.options.include_title {
            let mut p = Paragraph::new().add_run(
                Run::new()
                    .add_text(&section.title)
                    .bold()
                    .size(44)
                    .fonts(RunFonts::new().ascii(base_font)),
            );
            p = p.align(AlignmentType::Left);
            docx = docx.add_paragraph(p);
        }
        if doc.options.include_properties
            && let Some(meta) = &section.metadata
        {
            let mut bits = Vec::new();
            if !meta.tags.is_empty() {
                bits.push(format!("Tags: {}", meta.tags.join(", ")));
            }
            if let Some(updated) = &meta.updated_label {
                bits.push(format!("Updated: {updated}"));
            }
            if !bits.is_empty() {
                docx = docx.add_paragraph(
                    Paragraph::new().add_run(
                        Run::new()
                            .add_text(bits.join("  •  "))
                            .size(18)
                            .color("6B7280")
                            .fonts(RunFonts::new().ascii(base_font)),
                    ),
                );
            }
        }
        for block in &section.blocks {
            docx = append_block(docx, block, base_font);
        }
    }

    let mut buffer = Cursor::new(Vec::new());
    docx.build()
        .pack(&mut buffer)
        .map_err(|err| ExportError::Docx(err.to_string()))?;
    Ok(buffer.into_inner())
}

trait BlockSink {
    fn push_paragraph(self, p: Paragraph) -> Self;
    fn push_table(self, t: Table) -> Self;
}

impl BlockSink for Docx {
    fn push_paragraph(self, p: Paragraph) -> Self {
        self.add_paragraph(p)
    }

    fn push_table(self, t: Table) -> Self {
        self.add_table(t)
    }
}

impl BlockSink for TableCell {
    fn push_paragraph(self, p: Paragraph) -> Self {
        self.add_paragraph(p)
    }

    fn push_table(self, t: Table) -> Self {
        self.add_table(t)
    }
}

fn append_block<S: BlockSink>(mut sink: S, block: &ExportBlock, base_font: &str) -> S {
    match block {
        ExportBlock::Heading {
            level,
            align,
            inlines,
        } => {
            let lvl = (*level).clamp(1, 5);
            let size = heading_size(lvl);
            let style_id = format!("Heading{lvl}");
            let mut p = Paragraph::new()
                .style(&style_id)
                .outline_lvl(usize::from(lvl - 1))
                .align(map_align(*align));
            for item in inlines {
                p = add_inline(p, item, base_font, size, true, None);
            }
            sink.push_paragraph(p)
        }
        ExportBlock::Paragraph {
            depth,
            align,
            text_color,
            bg_color,
            inlines,
        } => {
            let mut p = Paragraph::new().align(map_align(*align)).indent(
                Some(((*depth) as i32) * 360),
                None,
                None,
                None,
            );
            if let Some(bg) = bg_color {
                p.property = p.property.shading(
                    Shading::new()
                        .shd_type(ShdType::Clear)
                        .fill(named_bg_hex(bg)),
                );
            }
            for item in inlines {
                p = add_inline(p, item, base_font, 22, false, text_color.as_deref());
            }
            sink.push_paragraph(p)
        }
        ExportBlock::ListItem {
            depth,
            kind,
            inlines,
        } => {
            let prefix = match kind {
                ExportListKind::Bullet => "• ".to_owned(),
                ExportListKind::Numbered(n) => format!("{n}. "),
                ExportListKind::Check(true) => "☑ ".to_owned(),
                ExportListKind::Check(false) => "☐ ".to_owned(),
                ExportListKind::Toggle => "▸ ".to_owned(),
            };
            let mut p = Paragraph::new()
                .indent(Some(((*depth + 1) as i32) * 360), None, None, None)
                .add_run(
                    Run::new()
                        .add_text(prefix)
                        .size(22)
                        .fonts(RunFonts::new().ascii(base_font)),
                );
            for item in inlines {
                p = add_inline(p, item, base_font, 22, false, None);
            }
            sink.push_paragraph(p)
        }
        ExportBlock::Quote { depth, inlines } => {
            let mut p =
                Paragraph::new().indent(Some(((*depth + 1) as i32) * 420), None, None, None);
            p.property = p
                .property
                .shading(Shading::new().shd_type(ShdType::Clear).fill("F9FAFB"));
            for item in inlines {
                p = add_inline(p, item, base_font, 22, false, Some("gray"));
            }
            sink.push_paragraph(p)
        }
        ExportBlock::Alert { kind, children } => {
            let label = kind.name().to_uppercase();
            let mut cell = TableCell::new()
                .shading(Shading::new().shd_type(ShdType::Clear).fill("EFF6FF"))
                .set_borders(TableCellBorders::new())
                .add_paragraph(
                    Paragraph::new().add_run(
                        Run::new()
                            .add_text(label)
                            .bold()
                            .size(20)
                            .color("1D4ED8")
                            .fonts(RunFonts::new().ascii(base_font)),
                    ),
                );
            for child in children {
                cell = append_block(cell, child, base_font);
            }
            let table = Table::new(vec![TableRow::new(vec![cell])])
                .set_borders(TableBorders::new())
                .width(9000, WidthType::Dxa);
            sink.push_table(table)
        }
        ExportBlock::Code { language, code } => {
            let mut cell =
                TableCell::new().shading(Shading::new().shd_type(ShdType::Clear).fill("F3F4F6"));
            if let Some(lang) = language {
                cell = cell.add_paragraph(
                    Paragraph::new().add_run(
                        Run::new()
                            .add_text(lang)
                            .size(16)
                            .color("6B7280")
                            .fonts(RunFonts::new().ascii("Courier New")),
                    ),
                );
            }
            for line in code.split('\n') {
                cell = cell.add_paragraph(
                    Paragraph::new().add_run(
                        Run::new()
                            .add_text(line)
                            .size(19)
                            .fonts(RunFonts::new().ascii("Courier New")),
                    ),
                );
            }
            let table = Table::new(vec![TableRow::new(vec![cell])]).width(9000, WidthType::Dxa);
            sink.push_table(table)
        }
        ExportBlock::Math { tex, .. } => {
            let mut p = Paragraph::new().align(AlignmentType::Center).add_run(
                Run::new()
                    .add_text(format!("$$ {tex} $$"))
                    .size(21)
                    .fonts(RunFonts::new().ascii("Courier New")),
            );
            p.property = p
                .property
                .shading(Shading::new().shd_type(ShdType::Clear).fill("F9FAFB"));
            sink.push_paragraph(p)
        }
        ExportBlock::Diagram { source, .. } => {
            let mut cell = TableCell::new()
                .shading(Shading::new().shd_type(ShdType::Clear).fill("F3F4F6"))
                .add_paragraph(
                    Paragraph::new().add_run(
                        Run::new()
                            .add_text("Mermaid Diagram")
                            .bold()
                            .size(18)
                            .color("4B5563")
                            .fonts(RunFonts::new().ascii(base_font)),
                    ),
                );
            for line in source.split('\n') {
                cell = cell.add_paragraph(
                    Paragraph::new().add_run(
                        Run::new()
                            .add_text(line)
                            .size(18)
                            .fonts(RunFonts::new().ascii("Courier New")),
                    ),
                );
            }
            sink.push_table(Table::new(vec![TableRow::new(vec![cell])]).width(9000, WidthType::Dxa))
        }
        ExportBlock::Table { rows } => {
            let table_rows = rows
                .iter()
                .enumerate()
                .map(|(r_idx, row)| {
                    let cells = row
                        .iter()
                        .map(|cell_inlines| {
                            let mut p = Paragraph::new();
                            for item in cell_inlines {
                                p = add_inline(p, item, base_font, 20, r_idx == 0, None);
                            }
                            let mut cell = TableCell::new().add_paragraph(p);
                            if r_idx == 0 {
                                cell = cell.shading(
                                    Shading::new().shd_type(ShdType::Clear).fill("F3F4F6"),
                                );
                            }
                            cell
                        })
                        .collect();
                    TableRow::new(cells)
                })
                .collect();
            sink.push_table(Table::new(table_rows).width(9000, WidthType::Dxa))
        }
        ExportBlock::Divider => sink.push_paragraph(
            Paragraph::new().add_run(
                Run::new()
                    .add_text("────────────────────────────────────────")
                    .color("D1D5DB")
                    .size(16),
            ),
        ),
        ExportBlock::PageBreak => {
            sink.push_paragraph(Paragraph::new().add_run(Run::new().add_break(BreakType::Page)))
        }
        ExportBlock::Image {
            caption,
            url,
            bytes,
        } => {
            let mut p = Paragraph::new().align(AlignmentType::Center);
            let pic = bytes.as_ref().and_then(|(data, _)| decode_docx_pic(data));
            let embedded = pic.is_some();
            if let Some(pic) = pic {
                p = p.add_run(Run::new().add_image(pic));
            } else {
                p = p.add_run(
                    Run::new()
                        .add_text(format!(
                            "[Image: {}]",
                            if caption.is_empty() { url } else { caption }
                        ))
                        .italic()
                        .color("6B7280")
                        .size(20),
                );
            }
            sink = sink.push_paragraph(p);
            if !caption.is_empty() && embedded {
                sink = sink.push_paragraph(
                    Paragraph::new().align(AlignmentType::Center).add_run(
                        Run::new()
                            .add_text(caption)
                            .italic()
                            .color("6B7280")
                            .size(18),
                    ),
                );
            }
            sink
        }
        ExportBlock::File { name, url } => {
            let label = if name.is_empty() { url } else { name };
            let trimmed = url.trim();
            let mut run = Run::new()
                .add_text(format!("📎 {label}"))
                .size(21)
                .color("2563EB")
                .fonts(RunFonts::new().ascii(base_font));
            let p = if is_safe_link_url(trimmed) {
                run = run.underline("single");
                Paragraph::new()
                    .add_hyperlink(Hyperlink::new(trimmed, HyperlinkType::External).add_run(run))
            } else {
                Paragraph::new().add_run(run)
            };
            sink.push_paragraph(p)
        }
    }
}

fn add_inline(
    p: Paragraph,
    item: &ExportInline,
    base_font: &str,
    size: usize,
    force_bold: bool,
    fallback_color: Option<&str>,
) -> Paragraph {
    match item {
        ExportInline::LineBreak => p.add_run(Run::new().add_break(BreakType::TextWrapping)),
        ExportInline::Math { tex, .. } => p.add_run(
            Run::new()
                .add_text(format!("${tex}$"))
                .size(size)
                .fonts(RunFonts::new().ascii("Courier New")),
        ),
        ExportInline::Text { text, style } => {
            let safe_url = style
                .link
                .as_deref()
                .map(str::trim)
                .filter(|url| is_safe_link_url(url));
            let run = build_run(
                text,
                style,
                base_font,
                size,
                force_bold,
                fallback_color,
                safe_url.is_some(),
            );
            if let Some(url) = safe_url {
                p.add_hyperlink(Hyperlink::new(url, HyperlinkType::External).add_run(run))
            } else {
                p.add_run(run)
            }
        }
    }
}

fn build_run(
    text: &str,
    style: &InlineStyle,
    base_font: &str,
    size: usize,
    force_bold: bool,
    fallback_color: Option<&str>,
    has_safe_link: bool,
) -> Run {
    let font = if style.code { "Courier New" } else { base_font };
    let mut run = Run::new()
        .add_text(text)
        .size(size)
        .fonts(RunFonts::new().ascii(font));
    if style.bold || force_bold {
        run = run.bold();
    }
    if style.italic {
        run = run.italic();
    }
    if style.underline || has_safe_link {
        run = run.underline("single");
    }
    if style.strike {
        run = run.strike();
    }
    if let Some(color) = style.text_color.as_deref().or(fallback_color) {
        run = run.color(named_color_hex(color));
    } else if has_safe_link {
        run = run.color("2563EB");
    }
    if let Some(bg) = &style.bg_color {
        run = run.shading(
            Shading::new()
                .shd_type(ShdType::Clear)
                .fill(named_bg_hex(bg)),
        );
    } else if style.code {
        run = run.shading(Shading::new().shd_type(ShdType::Clear).fill("F3F4F6"));
    }
    run
}

fn map_align(align: Align) -> AlignmentType {
    match align {
        Align::Left => AlignmentType::Left,
        Align::Center => AlignmentType::Center,
        Align::Right => AlignmentType::Right,
    }
}

fn inlines_plain(inlines: &[ExportInline]) -> String {
    let mut out = String::new();
    for item in inlines {
        match item {
            ExportInline::Text { text, .. } => out.push_str(text),
            ExportInline::Math { tex, .. } => out.push_str(tex),
            ExportInline::LineBreak => out.push(' '),
        }
    }
    out
}

fn decode_docx_pic(data: &[u8]) -> Option<docx_rs::Pic> {
    const MAX_W: f32 = 460.0;
    const MAX_H: f32 = 520.0;

    let img = image::load_from_memory(data).ok()?;
    let (raw_w, raw_h) = (img.width(), img.height());
    if raw_w == 0 || raw_h == 0 {
        return None;
    }
    let png_bytes = if matches!(image::guess_format(data), Ok(image::ImageFormat::Png)) {
        data.to_vec()
    } else {
        let mut out = Vec::new();
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
            .ok()?;
        out
    };
    let scale = (MAX_W / raw_w as f32).min(MAX_H / raw_h as f32).min(1.0);
    let w = ((raw_w as f32 * scale).round() as u32).max(1);
    let h = ((raw_h as f32 * scale).round() as u32).max(1);
    Some(docx_rs::Pic::new_with_dimensions(png_bytes, w, h))
}

fn mm_to_twips(mm: f32) -> u32 {
    ((mm / 25.4) * 1440.0).round() as u32
}

#[allow(dead_code)]
fn _keep_indent_level(_: IndentLevel) {}
