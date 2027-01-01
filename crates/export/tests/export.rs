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

#[test]
fn docx_export_falls_back_on_unsupported_or_corrupt_images() {
    let mut doc = Document::new(Schema::builtin());
    let svg_img = doc.insert_block(None, 0, block::IMAGE).unwrap();
    doc.set_attr(svg_img, "url", "lotype://asset/diagram.svg")
        .unwrap();
    doc.set_attr(svg_img, "caption", "Vector diagram").unwrap();

    let bad_img = doc.insert_block(None, 1, block::IMAGE).unwrap();
    doc.set_attr(bad_img, "url", "lotype://asset/corrupt.png")
        .unwrap();
    doc.set_attr(bad_img, "caption", "Corrupt image").unwrap();

    let ir = build_single(
        "Image Fallbacks",
        &doc,
        None,
        ExportOptions::default(),
        &|url| match url {
            "lotype://asset/diagram.svg" => Some((
                b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
                "svg".into(),
            )),
            "lotype://asset/corrupt.png" => Some((b"not a real png".to_vec(), "png".into())),
            _ => None,
        },
        &|_| None,
    );
    let bytes = export_docx(&ir).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("[Image: Vector diagram]"));
    assert!(xml.contains("[Image: Corrupt image]"));
}

#[test]
fn docx_export_preserves_image_aspect_ratio() {
    let mut png = Vec::new();
    image::RgbaImage::new(200, 50)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();

    let mut doc = Document::new(Schema::builtin());
    let img = doc.insert_block(None, 0, block::IMAGE).unwrap();
    doc.set_attr(img, "url", "lotype://asset/wide.png").unwrap();

    let ir = build_single(
        "Wide Image",
        &doc,
        None,
        ExportOptions::default(),
        &|_| Some((png.clone(), "png".into())),
        &|_| None,
    );
    let bytes = export_docx(&ir).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();

    let extent = xml
        .split("<wp:extent ")
        .nth(1)
        .and_then(|rest| rest.split("/>").next())
        .expect("missing wp:extent");
    let cx: u64 = extent
        .split("cx=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap()
        .parse()
        .unwrap();
    let cy: u64 = extent
        .split("cy=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(cx, cy * 4, "expected 4:1 ratio, got cx={cx} cy={cy}");
}

#[cfg(feature = "pdf")]
#[test]
fn pdf_export_handles_special_code_languages_and_fence_breakout_inputs() {
    let mut doc = Document::new(Schema::builtin());
    let samples = [
        ("c++", "int main() { return 0; }"),
        ("c#", "Console.WriteLine(\"hi\");"),
        ("markdown", "```rust\nfn demo() {}\n```"),
        ("rs```\n#panic()", "let x = 1;"),
    ];
    for (idx, (lang, code)) in samples.into_iter().enumerate() {
        let blk = doc.insert_block(None, idx, block::CODE_BLOCK).unwrap();
        doc.set_attr(blk, "language", lang).unwrap();
        doc.insert_text(blk, 0, code).unwrap();
    }
    let ir = build_single(
        "Code Fence Safety",
        &doc,
        None,
        ExportOptions::default(),
        &|_| None,
        &|_| None,
    );
    let bytes = lotype_export::export_pdf(&ir).unwrap();
    assert!(bytes.starts_with(b"%PDF-"), "expected PDF header");
}

#[test]
fn docx_export_handles_zero_level_toc_run_shading_and_rich_alerts() {
    use lotype_core::{AlertKind, Align};
    use lotype_export::ir::{
        ExportBlock, ExportDoc, ExportInline, ExportListKind, ExportSection, InlineStyle,
    };

    let ir = ExportDoc {
        title: "Alert & Shading".into(),
        metadata: None,
        options: ExportOptions {
            include_toc: true,
            ..ExportOptions::default()
        },
        sections: vec![ExportSection {
            title: "Alert & Shading".into(),
            metadata: None,
            blocks: vec![
                ExportBlock::Heading {
                    level: 0,
                    align: Align::Left,
                    inlines: vec![ExportInline::Text {
                        text: "Zero Level".into(),
                        style: InlineStyle::default(),
                    }],
                },
                ExportBlock::Paragraph {
                    depth: 0,
                    align: Align::Left,
                    text_color: None,
                    bg_color: None,
                    inlines: vec![ExportInline::Text {
                        text: "Highlighted".into(),
                        style: InlineStyle {
                            bg_color: Some("yellow".into()),
                            ..InlineStyle::default()
                        },
                    }],
                },
                ExportBlock::Alert {
                    kind: AlertKind::Note,
                    children: vec![
                        ExportBlock::Paragraph {
                            depth: 0,
                            align: Align::Left,
                            text_color: None,
                            bg_color: None,
                            inlines: vec![ExportInline::Text {
                                text: "Bold Link".into(),
                                style: InlineStyle {
                                    bold: true,
                                    link: Some("https://example.com".into()),
                                    ..InlineStyle::default()
                                },
                            }],
                        },
                        ExportBlock::ListItem {
                            depth: 0,
                            kind: ExportListKind::Bullet,
                            inlines: vec![ExportInline::Text {
                                text: "Alert item".into(),
                                style: InlineStyle::default(),
                            }],
                        },
                    ],
                },
            ],
        }],
    };
    let bytes = export_docx(&ir).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();

    assert!(
        xml.contains("w:shd") && xml.contains("FEF9C3"),
        "expected yellow run shading"
    );
    assert!(
        !xml.contains("<w:highlight"),
        "expected no invalid OOXML w:highlight hex tag"
    );
    assert!(xml.contains("Bold Link"), "expected alert paragraph text");
    assert!(xml.contains("w:hyperlink"), "expected hyperlink in alert");
    assert!(xml.contains("<w:b"), "expected bold run inside alert");
    assert!(xml.contains("Alert item"), "expected alert list item");
}

#[cfg(feature = "pdf")]
#[test]
fn pdf_export_handles_linebreaks_leading_markers_bmp_and_corrupt_images() {
    use lotype_core::Align;
    use lotype_export::ir::{
        ExportBlock, ExportDoc, ExportInline, ExportListKind, ExportSection, InlineStyle,
    };

    let mut bmp = Vec::new();
    image::RgbImage::new(16, 12)
        .write_to(&mut Cursor::new(&mut bmp), image::ImageFormat::Bmp)
        .unwrap();

    let ir = ExportDoc {
        title: "PDF Edge Cases".into(),
        metadata: None,
        options: ExportOptions::default(),
        sections: vec![ExportSection {
            title: "PDF Edge Cases".into(),
            metadata: None,
            blocks: vec![
                ExportBlock::Heading {
                    level: 2,
                    align: Align::Left,
                    inlines: vec![
                        ExportInline::Text {
                            text: "Title".into(),
                            style: InlineStyle::default(),
                        },
                        ExportInline::LineBreak,
                        ExportInline::Text {
                            text: ";subtitle".into(),
                            style: InlineStyle::default(),
                        },
                    ],
                },
                ExportBlock::ListItem {
                    depth: 2,
                    kind: ExportListKind::Bullet,
                    inlines: vec![
                        ExportInline::Text {
                            text: "Line one".into(),
                            style: InlineStyle::default(),
                        },
                        ExportInline::LineBreak,
                        ExportInline::Text {
                            text: "Line two".into(),
                            style: InlineStyle::default(),
                        },
                    ],
                },
                ExportBlock::Paragraph {
                    depth: 0,
                    align: Align::Left,
                    text_color: None,
                    bg_color: None,
                    inlines: vec![ExportInline::Text {
                        text: "= Not a heading".into(),
                        style: InlineStyle::default(),
                    }],
                },
                ExportBlock::Paragraph {
                    depth: 0,
                    align: Align::Left,
                    text_color: None,
                    bg_color: None,
                    inlines: vec![ExportInline::Text {
                        text: "- Not a list".into(),
                        style: InlineStyle::default(),
                    }],
                },
                ExportBlock::Paragraph {
                    depth: 0,
                    align: Align::Left,
                    text_color: None,
                    bg_color: None,
                    inlines: vec![ExportInline::Text {
                        text: "+ Not a list".into(),
                        style: InlineStyle::default(),
                    }],
                },
                ExportBlock::Paragraph {
                    depth: 0,
                    align: Align::Left,
                    text_color: None,
                    bg_color: None,
                    inlines: vec![ExportInline::Text {
                        text: "1. Not an enum".into(),
                        style: InlineStyle::default(),
                    }],
                },
                ExportBlock::Image {
                    caption: "BMP photo".into(),
                    url: "lotype://asset/photo.bmp".into(),
                    bytes: Some((bmp, "bmp".into())),
                },
                ExportBlock::Image {
                    caption: "Bad bytes".into(),
                    url: "lotype://asset/../../evil.png".into(),
                    bytes: Some((b"not-an-image".to_vec(), "../png".into())),
                },
            ],
        }],
    };
    let bytes = lotype_export::export_pdf(&ir).unwrap();
    assert!(bytes.starts_with(b"%PDF-"), "expected PDF header");
}

#[test]
fn docx_export_uses_heading_styles_clickable_files_and_validates_links() {
    use lotype_core::Align;
    use lotype_export::ir::{
        ExportBlock, ExportDoc, ExportInline, ExportSection, InlineStyle, is_safe_link_url,
    };

    assert!(is_safe_link_url("https://lotype.dev/docs"));
    assert!(is_safe_link_url("http://example.com"));
    assert!(is_safe_link_url("mailto:hi@lotype.dev"));
    assert!(!is_safe_link_url("javascript:alert(1)"));
    assert!(!is_safe_link_url("data:text/html,<script>"));
    assert!(!is_safe_link_url("https://example.com\nfoo"));

    let ir = ExportDoc {
        title: "Semantics & Links".into(),
        metadata: None,
        options: ExportOptions::default(),
        sections: vec![ExportSection {
            title: "Semantics & Links".into(),
            metadata: None,
            blocks: vec![
                ExportBlock::Heading {
                    level: 2,
                    align: Align::Left,
                    inlines: vec![ExportInline::Text {
                        text: "Section Two".into(),
                        style: InlineStyle::default(),
                    }],
                },
                ExportBlock::Paragraph {
                    depth: 0,
                    align: Align::Left,
                    text_color: None,
                    bg_color: None,
                    inlines: vec![
                        ExportInline::Text {
                            text: "Safe".into(),
                            style: InlineStyle {
                                link: Some("https://lotype.dev".into()),
                                ..InlineStyle::default()
                            },
                        },
                        ExportInline::Text {
                            text: "Bad".into(),
                            style: InlineStyle {
                                link: Some("javascript:alert(1)".into()),
                                ..InlineStyle::default()
                            },
                        },
                    ],
                },
                ExportBlock::File {
                    name: "Spec PDF".into(),
                    url: "https://lotype.dev/spec.pdf".into(),
                },
                ExportBlock::File {
                    name: "Blocked".into(),
                    url: "javascript:void(0)".into(),
                },
            ],
        }],
    };
    let bytes = export_docx(&ir).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut doc_xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut doc_xml)
        .unwrap();
    let mut styles_xml = String::new();
    zip.by_name("word/styles.xml")
        .unwrap()
        .read_to_string(&mut styles_xml)
        .unwrap();
    let mut rels_xml = String::new();
    zip.by_name("word/_rels/document.xml.rels")
        .unwrap()
        .read_to_string(&mut rels_xml)
        .unwrap();

    assert!(doc_xml.contains("w:pStyle w:val=\"Heading2\""));
    assert!(doc_xml.contains("w:outlineLvl w:val=\"1\""));
    assert!(styles_xml.contains("w:styleId=\"Heading2\""));
    assert!(styles_xml.contains("w:styleId=\"Heading5\""));
    assert!(rels_xml.contains("https://lotype.dev"));
    assert!(rels_xml.contains("https://lotype.dev/spec.pdf"));
    assert!(!rels_xml.contains("javascript:"));
    assert_eq!(doc_xml.matches("w:hyperlink").count(), 4);
}

#[cfg(feature = "pdf")]
#[test]
fn pdf_export_links_files_and_rejects_unsafe_schemes() {
    use lotype_core::Align;
    use lotype_export::ir::{ExportBlock, ExportDoc, ExportInline, ExportSection, InlineStyle};

    let ir = ExportDoc {
        title: "PDF Links".into(),
        metadata: None,
        options: ExportOptions::default(),
        sections: vec![ExportSection {
            title: "PDF Links".into(),
            metadata: None,
            blocks: vec![
                ExportBlock::Heading {
                    level: 2,
                    align: Align::Left,
                    inlines: vec![ExportInline::Text {
                        text: "Links".into(),
                        style: InlineStyle::default(),
                    }],
                },
                ExportBlock::Paragraph {
                    depth: 0,
                    align: Align::Left,
                    text_color: None,
                    bg_color: None,
                    inlines: vec![
                        ExportInline::Text {
                            text: "Website".into(),
                            style: InlineStyle {
                                link: Some("https://lotype.dev".into()),
                                ..InlineStyle::default()
                            },
                        },
                        ExportInline::Text {
                            text: "Unsafe".into(),
                            style: InlineStyle {
                                link: Some("javascript:alert(1)".into()),
                                ..InlineStyle::default()
                            },
                        },
                    ],
                },
                ExportBlock::File {
                    name: "Spec PDF".into(),
                    url: "https://lotype.dev/spec.pdf".into(),
                },
                ExportBlock::File {
                    name: "Blocked".into(),
                    url: "file:///etc/passwd".into(),
                },
            ],
        }],
    };
    let bytes = lotype_export::export_pdf(&ir).unwrap();
    assert!(bytes.starts_with(b"%PDF-"), "expected PDF header");
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("https://lotype.dev"));
    assert!(raw.contains("https://lotype.dev/spec.pdf"));
    assert!(!raw.contains("javascript:"));
    assert!(!raw.contains("file:///etc/passwd"));
}
