use std::io::{Cursor, Read};

use lotype_core::Align;
use lotype_export::ir::{ExportBlock, ExportDoc, ExportInline, ExportSection, InlineStyle};
use lotype_export::{ExportOptions, export_docx};
use zip::ZipArchive;

#[test]
fn docx_export_builds_native_toc_and_embeds_svg_pngs() {
    let sample_svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="30" viewBox="0 0 80 30"><rect width="80" height="30" fill="#dbeafe"/><path d="M5 15 L75 15" stroke="#1d4ed8" stroke-width="2"/></svg>"##;

    let ir = ExportDoc {
        title: "Rich Export".into(),
        metadata: None,
        options: ExportOptions {
            include_toc: true,
            include_title: true,
            ..ExportOptions::default()
        },
        sections: vec![ExportSection {
            title: "Rich Export".into(),
            metadata: None,
            blocks: vec![
                ExportBlock::Heading {
                    level: 2,
                    align: Align::Left,
                    inlines: vec![ExportInline::Text {
                        text: "Equation Section".into(),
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
                            text: "Inline ".into(),
                            style: InlineStyle::default(),
                        },
                        ExportInline::Math {
                            tex: "x^2".into(),
                            svg: Some(sample_svg.into()),
                        },
                    ],
                },
                ExportBlock::Math {
                    tex: "E = mc^2".into(),
                    svg: Some(sample_svg.into()),
                },
                ExportBlock::Diagram {
                    source: "flowchart LR; A-->B".into(),
                    svg: Some(sample_svg.into()),
                },
                ExportBlock::Math {
                    tex: "\\fallback".into(),
                    svg: None,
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

    assert!(doc_xml.contains("w:pStyle w:val=\"Title\""));
    assert!(doc_xml.contains("TOC \\o &quot;1-5&quot;"));
    assert!(doc_xml.contains("w:anchor=\"_Toc1\""));
    assert!(doc_xml.contains("w:bookmarkStart w:id=\"1\" w:name=\"_Toc1\""));
    assert!(styles_xml.contains("w:styleId=\"Title\""));
    assert!(styles_xml.contains("w:styleId=\"ToC2\""));
    assert_eq!(doc_xml.matches("<w:drawing>").count(), 3);
    assert!(doc_xml.contains("$$ \\fallback $$"));
}

#[cfg(feature = "pdf")]
#[test]
fn pdf_export_includes_title_in_outline() {
    let ir = ExportDoc {
        title: "Outlined Page".into(),
        metadata: None,
        options: ExportOptions {
            include_title: true,
            include_toc: true,
            ..ExportOptions::default()
        },
        sections: vec![ExportSection {
            title: "Outlined Page".into(),
            metadata: None,
            blocks: Vec::new(),
        }],
    };
    let bytes = lotype_export::export_pdf(&ir).unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    let raw = String::from_utf8_lossy(&bytes);
    assert!(raw.contains("/Outlines") || raw.contains("Outlined Page"));
}
