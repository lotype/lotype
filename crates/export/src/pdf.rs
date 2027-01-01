//! Embedded Typst PDF backend using system fonts (plus minimal embedded
//! fallback when available) and an in-memory virtual [`World`].

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::OnceLock;

use lotype_core::Align;
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{LibraryExt, World};
use typst_kit::fonts::FontStore;
use typst_layout::PagedDocument;
use typst_pdf::PdfOptions;

use crate::ir::{
    ExportBlock, ExportDoc, ExportInline, ExportListKind, InlineStyle, is_safe_link_url,
    margins_mm, named_bg_hex, named_color_hex, page_size_mm,
};
use crate::{ExportError, ExportFont, Result};

fn fonts() -> &'static FontStore {
    static CACHE: OnceLock<FontStore> = OnceLock::new();
    CACHE.get_or_init(|| {
        let mut store = FontStore::new();
        store.extend(typst_kit::fonts::system());
        store
    })
}

fn project_file_id(path: &str) -> Option<FileId> {
    let vpath = VirtualPath::new(path).ok()?;
    Some(FileId::new(RootedPath::new(VirtualRoot::Project, vpath)))
}

struct MemoryWorld {
    library: LazyHash<typst::Library>,
    main_id: FileId,
    source: Source,
    files: HashMap<FileId, Bytes>,
}

impl MemoryWorld {
    fn new(markup: String, assets: HashMap<String, Vec<u8>>) -> Self {
        let main_id = project_file_id("main.typ").expect("valid virtual path");
        let source = Source::new(main_id, markup);
        let mut files = HashMap::new();
        for (path, bytes) in assets {
            if let Some(id) = project_file_id(&path) {
                files.insert(id, Bytes::new(bytes));
            }
        }
        Self {
            library: LazyHash::new(typst::Library::default()),
            main_id,
            source,
            files,
        }
    }
}

impl World for MemoryWorld {
    fn library(&self) -> &LazyHash<typst::Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        fonts().book()
    }

    fn font(&self, id: usize) -> Option<Font> {
        fonts().font(id)
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main_id {
            Ok(self.source.clone())
        } else {
            Err(FileError::NotFound(id.vpath().get_without_slash().into()))
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.files
            .get(&id)
            .cloned()
            .ok_or_else(|| FileError::NotFound(id.vpath().get_without_slash().into()))
    }

    fn main(&self) -> FileId {
        self.main_id
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        None
    }
}

/// Exports `doc` to PDF bytes via embedded Typst.
pub fn export_pdf(doc: &ExportDoc) -> Result<Vec<u8>> {
    let mut assets = HashMap::new();
    let markup = render_typst(doc, &mut assets);
    let world = MemoryWorld::new(markup, assets);
    let compiled = typst::compile::<PagedDocument>(&world);
    let document = compiled.output.map_err(|errors| {
        let joined = errors
            .iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        ExportError::Pdf(joined)
    })?;
    typst_pdf::pdf(&document, &PdfOptions::default()).map_err(|errors| {
        let joined = errors
            .iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
            .join("; ");
        ExportError::Pdf(joined)
    })
}

fn render_typst(doc: &ExportDoc, assets: &mut HashMap<String, Vec<u8>>) -> String {
    let (w_mm, h_mm) = page_size_mm(doc.options.page_size);
    let margin = margins_mm(doc.options.margins);
    let font_list = match doc.options.font {
        ExportFont::Sans => r#"("Helvetica Neue", "Helvetica", "Arial", "Inter", "DejaVu Sans")"#,
        ExportFont::Serif => {
            r#"("Georgia", "Times New Roman", "Liberation Serif", "DejaVu Serif")"#
        }
        ExportFont::Mono => r#"("SF Mono", "Menlo", "JetBrains Mono", "DejaVu Sans Mono")"#,
    };

    let mut out = format!(
        "#set page(width: {w_mm}mm, height: {h_mm}mm, margin: {margin}mm, numbering: \"1\")\n\
         #set text(font: {font_list}, size: 10.5pt, fill: rgb(\"#111827\"))\n\
         #set par(leading: 0.65em, spacing: 0.9em)\n\
         #set heading(outlined: true)\n\n"
    );

    if doc.options.include_toc {
        out.push_str("#outline(title: [Table of Contents], indent: 1.2em)\n#pagebreak()\n\n");
    }

    let mut asset_counter = 0usize;
    for (idx, section) in doc.sections.iter().enumerate() {
        if idx > 0 {
            out.push_str("#pagebreak()\n\n");
        }
        if doc.options.include_title {
            out.push_str(&format!(
                "#heading(level: 1, outlined: true)[#text(size: 20pt)[{}]]\n#v(0.3em)\n",
                escape_typst(&section.title)
            ));
        }
        if doc.options.include_properties
            && let Some(meta) = &section.metadata
        {
            let mut parts = Vec::new();
            if !meta.tags.is_empty() {
                parts.push(format!("Tags: {}", meta.tags.join(", ")));
            }
            if let Some(updated) = &meta.updated_label {
                parts.push(format!("Updated: {updated}"));
            }
            if !parts.is_empty() {
                out.push_str(&format!(
                    "#text(size: 8.5pt, fill: rgb(\"#6B7280\"))[{}]\n#v(0.6em)\n",
                    escape_typst(&parts.join("  •  "))
                ));
            }
        }
        for block in &section.blocks {
            write_block(&mut out, block, assets, &mut asset_counter);
        }
    }
    out
}

fn write_block(
    out: &mut String,
    block: &ExportBlock,
    assets: &mut HashMap<String, Vec<u8>>,
    counter: &mut usize,
) {
    match block {
        ExportBlock::Heading {
            level,
            align,
            inlines,
        } => {
            let eq = "=".repeat((*level).clamp(1, 5) as usize);
            let content = render_inlines(inlines, assets, counter);
            let line = format!("{eq} {content}\n\n");
            out.push_str(&wrap_align(*align, &line));
        }
        ExportBlock::Paragraph {
            depth,
            align,
            text_color,
            bg_color,
            inlines,
        } => {
            let mut body = render_inlines(inlines, assets, counter);
            if let Some(color) = text_color {
                body = format!("#text(fill: rgb(\"#{}\"))[{body}]", named_color_hex(color));
            }
            if let Some(bg) = bg_color {
                body = format!(
                    "#block(fill: rgb(\"#{}\"), inset: 6pt, radius: 4pt, width: 100%)[{body}]",
                    named_bg_hex(bg)
                );
            }
            if *depth > 0 {
                body = format!("#pad(left: {}em)[{body}]", (*depth as f32) * 1.4);
            }
            out.push_str(&wrap_align(*align, &format!("{body}\n\n")));
        }
        ExportBlock::ListItem {
            depth,
            kind,
            inlines,
        } => {
            let indent = "  ".repeat(*depth);
            let content = render_inlines(inlines, assets, counter);
            match kind {
                ExportListKind::Bullet => out.push_str(&format!("{indent}- {content}\n")),
                ExportListKind::Numbered(n) => out.push_str(&format!("{indent}{n}. {content}\n")),
                ExportListKind::Check(true) => out.push_str(&format!("{indent}- ☑ {content}\n")),
                ExportListKind::Check(false) => out.push_str(&format!("{indent}- ☐ {content}\n")),
                ExportListKind::Toggle => out.push_str(&format!("{indent}- ▸ {content}\n")),
            }
        }
        ExportBlock::Quote { depth, inlines } => {
            let content = render_inlines(inlines, assets, counter);
            let pad = (*depth as f32) * 1.2;
            out.push_str(&format!(
                "#pad(left: {pad}em)[#block(stroke: (left: 2.5pt + rgb(\"#D1D5DB\")), inset: (left: 10pt, y: 4pt))[#emph[{content}]]]\n\n"
            ));
        }
        ExportBlock::Alert { kind, children } => {
            let title = kind.name().to_uppercase();
            let mut inner = format!("#text(weight: \"bold\", fill: rgb(\"#1D4ED8\"))[{title}]\n\n");
            for child in children {
                write_block(&mut inner, child, assets, counter);
            }
            out.push_str(&format!(
                "#block(fill: rgb(\"#EFF6FF\"), stroke: (left: 3pt + rgb(\"#2563EB\")), inset: 10pt, radius: 4pt, width: 100%)[\n{inner}\n]\n\n"
            ));
        }
        ExportBlock::Code { language, code } => {
            let raw_call = match language.as_deref().filter(|s| !s.is_empty()) {
                Some(lang) => format!(
                    "#raw(\"{}\", block: true, lang: \"{}\")",
                    escape_string(code),
                    escape_string(lang)
                ),
                None => format!("#raw(\"{}\", block: true)", escape_string(code)),
            };
            out.push_str(&format!(
                "#block(fill: rgb(\"#F3F4F6\"), inset: 8pt, radius: 4pt, width: 100%)[{raw_call}]\n\n"
            ));
        }
        ExportBlock::Math { tex, svg } => {
            if let Some(svg_str) = svg {
                let path = mount_asset(assets, counter, "svg", svg_str.as_bytes().to_vec());
                out.push_str(&format!(
                    "#align(center)[#image(\"{}\", width: auto)]\n\n",
                    escape_string(&path)
                ));
            } else {
                out.push_str(&format!(
                    "#block(fill: rgb(\"#F9FAFB\"), inset: 8pt, width: 100%)[#raw(\"{}\")]\n\n",
                    escape_string(tex)
                ));
            }
        }
        ExportBlock::Diagram { source, svg } => {
            if let Some(svg_str) = svg {
                let path = mount_asset(assets, counter, "svg", svg_str.as_bytes().to_vec());
                out.push_str(&format!(
                    "#align(center)[#image(\"{}\", width: 95%)]\n\n",
                    escape_string(&path)
                ));
            } else {
                out.push_str(&format!(
                    "#block(fill: rgb(\"#F3F4F6\"), inset: 8pt, width: 100%)[#raw(\"{}\", block: true, lang: \"mermaid\")]\n\n",
                    escape_string(source)
                ));
            }
        }
        ExportBlock::Table { rows } => {
            let Some(first) = rows.first() else {
                return;
            };
            let cols = first.len().max(1);
            out.push_str(&format!(
                "#table(columns: {cols}, stroke: 0.5pt + rgb(\"#D1D5DB\"), inset: 6pt,\n"
            ));
            for (r_idx, row) in rows.iter().enumerate() {
                for cell in row {
                    let content = render_inlines(cell, assets, counter);
                    if r_idx == 0 {
                        out.push_str(&format!(
                            "  table.cell(fill: rgb(\"#F3F4F6\"))[#strong[{content}]],\n"
                        ));
                    } else {
                        out.push_str(&format!("  [{content}],\n"));
                    }
                }
            }
            out.push_str(")\n\n");
        }
        ExportBlock::Divider => {
            out.push_str("#line(length: 100%, stroke: 0.6pt + rgb(\"#D1D5DB\"))\n\n");
        }
        ExportBlock::PageBreak => {
            out.push_str("#pagebreak()\n\n");
        }
        ExportBlock::Image {
            caption,
            url,
            bytes,
        } => {
            if let Some((data, ext)) = bytes
                .as_ref()
                .and_then(|(data, _)| prepare_typst_image(data))
            {
                let path = mount_asset(assets, counter, ext, data);
                out.push_str(&format!(
                    "#align(center)[#image(\"{}\", width: 85%)]\n",
                    escape_string(&path)
                ));
                if !caption.is_empty() {
                    out.push_str(&format!(
                        "#align(center)[#text(size: 9pt, fill: rgb(\"#6B7280\"))[#emph[{}]]]\n\n",
                        escape_typst(caption)
                    ));
                } else {
                    out.push('\n');
                }
            } else {
                let label = if caption.is_empty() { url } else { caption };
                out.push_str(&format!(
                    "#text(fill: rgb(\"#6B7280\"))[#emph[\\[Image: {}\\]]]\n\n",
                    escape_typst(label)
                ));
            }
        }
        ExportBlock::File { name, url } => {
            let label = if name.is_empty() { url } else { name };
            let trimmed = url.trim();
            if is_safe_link_url(trimmed) {
                out.push_str(&format!(
                    "#link(\"{}\")[#text(fill: rgb(\"#2563EB\"))[#underline[📎 {}]]]\n\n",
                    escape_string(trimmed),
                    escape_typst(label)
                ));
            } else {
                out.push_str(&format!(
                    "#text(fill: rgb(\"#2563EB\"))[📎 {}]\n\n",
                    escape_typst(label)
                ));
            }
        }
    }
}

fn render_inlines(
    inlines: &[ExportInline],
    assets: &mut HashMap<String, Vec<u8>>,
    counter: &mut usize,
) -> String {
    let mut out = String::new();
    for item in inlines {
        match item {
            ExportInline::LineBreak => out.push_str("#linebreak();"),
            ExportInline::Math { tex, svg } => {
                if let Some(svg_str) = svg {
                    let path = mount_asset(assets, counter, "svg", svg_str.as_bytes().to_vec());
                    out.push_str(&format!(
                        "#box(baseline: 20%)[#image(\"{}\", height: 1.1em)]",
                        escape_string(&path)
                    ));
                } else {
                    out.push_str(&format!("#raw(\"{}\")", escape_string(tex)));
                }
            }
            ExportInline::Text { text, style } => {
                out.push_str(&style_inline(text, style));
            }
        }
    }
    out
}

fn style_inline(text: &str, style: &InlineStyle) -> String {
    let mut body = if style.code {
        format!("#raw(\"{}\")", escape_string(text))
    } else {
        escape_typst(text)
    };
    if style.bold {
        body = format!("#strong[{body}]");
    }
    if style.italic {
        body = format!("#emph[{body}]");
    }
    if style.underline {
        body = format!("#underline[{body}]");
    }
    if style.strike {
        body = format!("#strike[{body}]");
    }
    if let Some(color) = &style.text_color {
        body = format!("#text(fill: rgb(\"#{}\"))[{body}]", named_color_hex(color));
    }
    if let Some(bg) = &style.bg_color {
        body = format!("#highlight(fill: rgb(\"#{}\"))[{body}]", named_bg_hex(bg));
    }
    if let Some(url) = style
        .link
        .as_deref()
        .map(str::trim)
        .filter(|url| is_safe_link_url(url))
    {
        if !style.underline {
            body = format!("#underline[{body}]");
        }
        if style.text_color.is_none() {
            body = format!("#text(fill: rgb(\"#2563EB\"))[{body}]");
        }
        body = format!("#link(\"{}\")[{body}]", escape_string(url));
    }
    body
}

fn wrap_align(align: Align, content: &str) -> String {
    match align {
        Align::Left => content.to_owned(),
        Align::Center => format!("#align(center)[\n{content}\n]\n"),
        Align::Right => format!("#align(right)[\n{content}\n]\n"),
    }
}

fn mount_asset(
    assets: &mut HashMap<String, Vec<u8>>,
    counter: &mut usize,
    ext: &str,
    bytes: Vec<u8>,
) -> String {
    let id = *counter;
    *counter += 1;
    let clean_ext: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let ext = if clean_ext.is_empty() {
        "bin"
    } else {
        clean_ext.as_str()
    };
    let path = format!("assets/item_{id}.{ext}");
    assets.insert(path.clone(), bytes);
    path
}

fn prepare_typst_image(data: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    if let Ok(format) = image::guess_format(data) {
        let img = image::load_from_memory(data).ok()?;
        if img.width() == 0 || img.height() == 0 {
            return None;
        }
        return match format {
            image::ImageFormat::Png => Some((data.to_vec(), "png")),
            image::ImageFormat::Jpeg => Some((data.to_vec(), "jpg")),
            image::ImageFormat::Gif => Some((data.to_vec(), "gif")),
            _ => {
                let mut png = Vec::new();
                img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
                    .ok()?;
                Some((png, "png"))
            }
        };
    }
    if let Ok(img) = image::load_from_memory(data) {
        if img.width() == 0 || img.height() == 0 {
            return None;
        }
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        return Some((png, "png"));
    }
    if let Ok(text) = std::str::from_utf8(data) {
        let trimmed = text.trim();
        if trimmed.contains("<svg") && trimmed.contains("</svg>") {
            return Some((data.to_vec(), "svg"));
        }
    }
    None
}

fn escape_typst(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(
            ch,
            '\\' | '#'
                | '['
                | ']'
                | '*'
                | '_'
                | '`'
                | '$'
                | '<'
                | '>'
                | '@'
                | '~'
                | '/'
                | '='
                | '-'
                | '+'
                | '.'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_string(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}
