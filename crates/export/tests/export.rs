use std::io::{Cursor, Read};

use lotype_core::{Document, Schema, block};
use lotype_export::{ExportMetadata, ExportOptions, build_single, export_docx};
use zip::ZipArchive;

fn rich_document() -> Document {
    let schema = lotype_math::extend_schema(lotype_diagram::extend_schema(Schema::builtin()));
    let mut doc = Document::new(schema);
    doc.insert_markdown(
        None,
        0,
        "# Export Test\n\nParagraph with **bold** and *italic*.\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n\n<!-- page-break -->\n\nSecond page text.\n",
    )
    .unwrap();
    let p = doc.insert_block(None, 2, block::PARAGRAPH).unwrap();
    doc.insert_text(p, 0, "Underlined text").unwrap();
    doc.mark(p, 0..10, "underline", true).unwrap();
    doc.mark(p, 0..10, "text_color", "red").unwrap();
    doc
}

#[test]
fn docx_export_preserves_rich_marks_tables_and_page_breaks() {
    let doc = rich_document();
    let ir = build_single(
        "Export Test",
        &doc,
        Some(ExportMetadata {
            tags: vec!["spec".into(), "m7".into()],
            updated_label: Some("2026-12-21".into()),
        }),
        ExportOptions::default(),
        &|_| None,
        &|_| None,
    );
    let bytes = export_docx(&ir).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("Underlined"));
    assert!(xml.contains("w:u"));
    assert!(xml.contains("DC2626"));
    assert!(xml.contains("w:tbl"));
    assert!(xml.contains("w:br"));
}

#[cfg(feature = "pdf")]
#[test]
fn pdf_export_produces_valid_pdf_header() {
    let doc = rich_document();
    let ir = build_single(
        "Export Test",
        &doc,
        None,
        ExportOptions::default(),
        &|_| None,
        &|_| None,
    );
    let bytes = lotype_export::export_pdf(&ir).unwrap();
    assert!(bytes.starts_with(b"%PDF-"), "expected PDF header");
}
