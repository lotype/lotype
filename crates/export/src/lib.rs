//! Lossless IR-based DOCX and PDF export for Lotype documents, with native
//! Mermaid diagram and LaTeX equation SVG rendering.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod docx;
pub mod ir;
#[cfg(feature = "pdf")]
mod pdf;
mod svg;

use std::fmt;

use serde::{Deserialize, Serialize};

pub use docx::export_docx;
pub use ir::{AssetResolver, ExportDoc, ExportSection, LinkResolver, build_section, build_single};
#[cfg(feature = "pdf")]
pub use pdf::export_pdf;

/// Result alias for export operations.
pub type Result<T> = std::result::Result<T, ExportError>;

/// Errors returned by `lotype-export`.
#[derive(Debug)]
pub enum ExportError {
    /// DOCX generation failure.
    Docx(String),
    /// Typst PDF compilation failure.
    Pdf(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Docx(msg) => write!(f, "DOCX export failed: {msg}"),
            Self::Pdf(msg) => write!(f, "PDF export failed: {msg}"),
        }
    }
}

impl std::error::Error for ExportError {}

/// Target paper size for PDF and DOCX export.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageSize {
    /// ISO A4 (210 × 297 mm).
    #[default]
    A4,
    /// US Letter (8.5 × 11 in).
    Letter,
}

/// Page margin presets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Margins {
    /// 12.7 mm (0.5 in).
    Narrow,
    /// 20 mm.
    #[default]
    Normal,
    /// 28 mm.
    Wide,
}

/// Base body font choice for exported documents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportFont {
    /// Sans-serif system font.
    #[default]
    Sans,
    /// Serif system font.
    Serif,
    /// Monospace system font.
    Mono,
}

/// Scope of an export operation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportScope {
    /// Export only the active page.
    #[default]
    SinglePage,
    /// Export the active page together with its descendants.
    Subtree,
}

/// Formatting options shared by DOCX and PDF backends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportOptions {
    /// Paper size.
    pub page_size: PageSize,
    /// Page margins.
    pub margins: Margins,
    /// Body font family.
    pub font: ExportFont,
    /// Include the page title heading at the top.
    pub include_title: bool,
    /// Include built-in properties (tags, updated timestamp).
    pub include_properties: bool,
    /// Include a table of contents page/block.
    pub include_toc: bool,
    /// Single page vs subtree scope.
    pub scope: ExportScope,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            page_size: PageSize::A4,
            margins: Margins::Normal,
            font: ExportFont::Sans,
            include_title: true,
            include_properties: true,
            include_toc: false,
            scope: ExportScope::SinglePage,
        }
    }
}

/// Optional page metadata shown when `include_properties` is enabled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportMetadata {
    /// Page tags.
    pub tags: Vec<String>,
    /// Formatted updated timestamp string.
    pub updated_label: Option<String>,
}
