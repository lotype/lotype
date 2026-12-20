//! Headless Mermaid parsing, validation, and SVG rendering via `bezel-mermaid`.

use std::fmt;

pub use mermaid::text::Style;
pub use mermaid::{Code, Colors, Drawing, Host, Kind, Link, Metrics, Rgba};

/// Rendering and safety options passed to `bezel-mermaid`.
#[derive(Clone, Default)]
pub struct DiagramOptions {
    inner: mermaid::Options,
}

impl DiagramOptions {
    /// Creates default Mermaid rendering options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the primary sans-serif font family used for diagram labels.
    pub fn with_font_family(mut self, family: impl Into<String>) -> Self {
        self.inner.font_family = Some(family.into());
        self
    }

    /// Sets the monospace font family used for code/label runs.
    pub fn with_font_family_mono(mut self, family: impl Into<String>) -> Self {
        self.inner.font_family_mono = Some(family.into());
        self
    }

    /// Sets the base label font size in pixels (default: `16.0`).
    pub fn with_font_size(mut self, size: f64) -> Self {
        self.inner.font_size = size;
        self
    }

    /// Sets the target container width in pixels for responsive layout.
    pub fn with_max_width(mut self, width: Option<f64>) -> Self {
        self.inner.max_width = width;
        self
    }

    /// Enables or disables automatic LR→TD direction switching below the breakpoint.
    pub fn with_auto_direction(mut self, enabled: bool) -> Self {
        self.inner.auto_direction = enabled;
        self
    }

    /// Sets the width breakpoint (in px) under which horizontal diagrams flip vertically.
    pub fn with_direction_breakpoint(mut self, width: f64) -> Self {
        self.inner.direction_breakpoint = width;
        self
    }

    /// Overrides the outer padding around the rendered diagram in pixels.
    pub fn with_padding(mut self, padding: Option<f64>) -> Self {
        self.inner.padding = padding;
        self
    }

    /// Sets static RGBA theme colors so CSS custom properties and `color-mix()`
    /// are resolved into literal hex values for non-browser SVG renderers.
    pub fn with_colors(mut self, colors: Option<Colors>) -> Self {
        self.inner.colors = colors;
        self
    }

    /// Sets the maximum source length in UTF-16 code units.
    pub fn with_source_limit(mut self, limit: usize) -> Self {
        self.inner.limit = limit;
        self
    }

    /// Sets the maximum SVG output length in UTF-16 code units.
    pub fn with_output_limit(mut self, limit: usize) -> Self {
        self.inner.output_limit = limit;
        self
    }

    /// Sets the maximum number of edges permitted in a single diagram.
    pub fn with_max_edges(mut self, max_edges: usize) -> Self {
        self.inner.max_edges = max_edges;
        self
    }

    /// Returns the underlying `bezel-mermaid` [`mermaid::Options`].
    pub fn as_raw(&self) -> &mermaid::Options {
        &self.inner
    }
}

/// Structured error returned when Mermaid source fails to parse or render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiagramError {
    /// Human-readable error description.
    pub message: String,
    /// Machine-readable error category (`Syntax`, `Semantic`, `Limit`, `UnsupportedDiagram`).
    pub code: Code,
    /// Detected diagram kind, when known before the failure.
    pub kind: Option<Kind>,
    /// 1-based line number in the source (`0` when unavailable).
    pub line: usize,
    /// 1-based column in UTF-16 code units (`0` when unavailable).
    pub column: usize,
    /// Source excerpt with a caret pointing at the failing token, if available.
    pub snippet: String,
}

impl DiagramError {
    fn from_raw(err: mermaid::Error) -> Self {
        Self {
            message: err.message,
            code: err.code,
            kind: err.kind,
            line: err.line,
            column: err.column,
            snippet: err.snippet,
        }
    }

    /// Formats a concise headline for UI error banners, including line/column when present.
    pub fn headline(&self) -> String {
        let first_line = self
            .message
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or(&self.message)
            .trim();
        if self.line > 0 && !first_line.contains(&format!("line {}", self.line)) {
            if self.column > 0 {
                format!("Line {}:{}: {first_line}", self.line, self.column)
            } else {
                format!("Line {}: {first_line}", self.line)
            }
        } else {
            first_line.to_owned()
        }
    }
}

impl fmt::Display for DiagramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DiagramError {}

/// Detects the Mermaid diagram [`Kind`] named by `source`, if any.
pub fn detect_type(source: &str) -> Option<Kind> {
    mermaid::detect_type(source)
}

/// Returns `true` when `source` names a diagram type supported by this build.
pub fn supports(source: &str) -> bool {
    mermaid::supports(source)
}

/// Validates `source` with default [`DiagramOptions`], returning its detected [`Kind`].
pub fn validate(source: &str) -> Result<Kind, DiagramError> {
    validate_with(source, &DiagramOptions::default())
}

/// Validates `source` with explicit `options`, returning its detected [`Kind`].
pub fn validate_with(source: &str, options: &DiagramOptions) -> Result<Kind, DiagramError> {
    mermaid::parse(source, options.as_raw())
        .map(|parsed| parsed.kind)
        .map_err(DiagramError::from_raw)
}

/// Renders `source` to an SVG [`Drawing`] using default options and [`Metrics`].
pub fn render_svg(source: &str) -> Result<Drawing, DiagramError> {
    render_svg_with(source, &DiagramOptions::default(), &Metrics)
}

/// Renders `source` to an SVG [`Drawing`] using explicit `options` and text-measurement `host`.
pub fn render_svg_with(
    source: &str,
    options: &DiagramOptions,
    host: &impl Host,
) -> Result<Drawing, DiagramError> {
    mermaid::render(source, options.as_raw(), host).map_err(DiagramError::from_raw)
}

/// Returns a human-friendly title for a Mermaid [`Kind`], suitable for UI headers.
pub fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Flowchart => "Flowchart",
        Kind::Sequence => "Sequence",
        Kind::Class => "Class",
        Kind::State => "State",
        Kind::Er => "ER Diagram",
        Kind::Pie => "Pie Chart",
        Kind::Gantt => "Gantt",
        Kind::GitGraph => "Git Graph",
        Kind::Mindmap => "Mindmap",
        Kind::Timeline => "Timeline",
        Kind::Journey => "User Journey",
        Kind::XyChart => "XY Chart",
        Kind::QuadrantChart => "Quadrant",
        Kind::Requirement => "Requirement",
        Kind::C4 => "C4 Diagram",
        Kind::Sankey => "Sankey",
        Kind::Block => "Block",
        Kind::Packet => "Packet",
        Kind::Kanban => "Kanban",
        Kind::Architecture => "Architecture",
        Kind::Radar => "Radar",
        Kind::Treemap => "Treemap",
        Kind::Info => "Info",
        Kind::Agentflow => "Agentflow",
        Kind::Usecase => "Use Case",
        Kind::Railroad => "Railroad",
        Kind::TreeView => "Tree View",
        Kind::Venn => "Venn",
        Kind::Cynefin => "Cynefin",
        Kind::Wardley => "Wardley",
        Kind::Swimlane => "Swimlane",
        Kind::Ishikawa => "Ishikawa",
        Kind::Eventmodeling => "Event Modeling",
    }
}
