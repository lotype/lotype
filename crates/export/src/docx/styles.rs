//! DOCX paragraph style registration and native OOXML Table of Contents builder.

use docx_rs::{
    BreakType, Docx, InstrToC, Paragraph, Run, RunFonts, Style, StyleType, TableOfContents,
    TableOfContentsItem,
};

use crate::ir::{ExportBlock, ExportDoc, ExportInline};

pub(super) fn heading_size(level: u8) -> usize {
    match level.clamp(1, 5) {
        1 => 40,
        2 => 32,
        3 => 28,
        4 => 24,
        _ => 22,
    }
}

pub(super) fn register_styles(mut docx: Docx, base_font: &str) -> Docx {
    docx = docx.add_style(
        Style::new("Title", StyleType::Paragraph)
            .name("Title")
            .based_on("Normal")
            .next("Normal")
            .size(44)
            .bold()
            .fonts(RunFonts::new().ascii(base_font)),
    );
    for level in 1u8..=5 {
        docx = docx.add_style(
            Style::new(format!("Heading{level}"), StyleType::Paragraph)
                .name(format!("heading {level}"))
                .based_on("Normal")
                .next("Normal")
                .outline_lvl(usize::from(level - 1))
                .size(heading_size(level))
                .bold()
                .fonts(RunFonts::new().ascii(base_font)),
        );
        docx = docx.add_style(
            Style::new(format!("ToC{level}"), StyleType::Paragraph)
                .name(format!("toc {level}"))
                .based_on("Normal")
                .indent(Some(i32::from(level - 1) * 240), None, None, None)
                .size(20)
                .fonts(RunFonts::new().ascii(base_font)),
        );
    }
    docx
}

pub(super) fn add_toc(mut docx: Docx, doc: &ExportDoc, base_font: &str) -> Docx {
    docx = docx.add_paragraph(
        Paragraph::new().add_run(
            Run::new()
                .add_text("Table of Contents")
                .bold()
                .size(28)
                .fonts(RunFonts::new().ascii(base_font)),
        ),
    );
    let instr = InstrToC::new().heading_styles_range(1, 5).hyperlink();
    let mut toc = TableOfContents::new()
        .heading_styles_range(1, 5)
        .hyperlink()
        .dirty();
    let mut bookmark_id = 1usize;
    for section in &doc.sections {
        for block in &section.blocks {
            if let ExportBlock::Heading { level, inlines, .. } = block {
                let mut item = TableOfContentsItem::new()
                    .instr(instr.clone())
                    .level(usize::from((*level).clamp(1, 5)))
                    .text(inlines_plain(inlines))
                    .toc_key(format!("_Toc{bookmark_id}"));
                item.dirty = true;
                toc = toc.add_item(item);
                bookmark_id += 1;
            }
        }
    }
    docx.add_table_of_contents(toc)
        .add_paragraph(Paragraph::new().add_run(Run::new().add_break(BreakType::Page)))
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
