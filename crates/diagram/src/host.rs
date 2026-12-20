//! GPUI text-measurement host for `bezel-mermaid`.
//!
//! Measures label advances with GPUI's [`TextSystem`] using concrete font
//! families that `usvg::fontdb` resolves identically when rasterizing the
//! produced SVG, avoiding label clipping or CSS keyword fallbacks.

use std::sync::Arc;

use gpui::{Font, FontStyle, FontWeight, SharedString, TextRun, WindowTextSystem, black, px};
use mermaid::Host;
use mermaid::text::Style;

/// Concrete sans-serif font family present in both macOS CoreText and `usvg::fontdb`.
pub(crate) const DEFAULT_SANS_FONT: &str = "Helvetica Neue";

/// Concrete monospace font family present in both macOS CoreText and `usvg::fontdb`.
pub(crate) const DEFAULT_MONO_FONT: &str = "Menlo";

/// Optional callback that supplies raw SVG markup inside a 24×24 viewBox for
/// Mermaid icon names (such as architecture/flowchart icons).
pub type IconResolver = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// [`Host`] implementation backed by GPUI's [`WindowTextSystem`].
pub(crate) struct GpuiHost<'a> {
    text_system: &'a WindowTextSystem,
    sans_family: SharedString,
    mono_family: SharedString,
    icons: Option<&'a IconResolver>,
}

impl<'a> GpuiHost<'a> {
    pub(crate) fn new(
        text_system: &'a WindowTextSystem,
        sans_family: &str,
        mono_family: &str,
        icons: Option<&'a IconResolver>,
    ) -> Self {
        Self {
            text_system,
            sans_family: SharedString::from(sans_family.to_owned()),
            mono_family: SharedString::from(mono_family.to_owned()),
            icons,
        }
    }
}

impl Host for GpuiHost<'_> {
    fn width(&self, text: &str, size: f64, style: u8) -> f64 {
        if text.is_empty() || size <= 0.0 {
            return 0.0;
        }
        let family = if style & Style::MONO != 0 {
            self.mono_family.clone()
        } else {
            self.sans_family.clone()
        };
        let weight = if style & Style::BOLD != 0 {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        let font_style = if style & Style::ITALIC != 0 {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        };
        let font = Font {
            family,
            weight,
            style: font_style,
            ..Default::default()
        };
        let run = TextRun {
            len: text.len(),
            font,
            color: black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self.text_system.shape_line(
            SharedString::from(text.to_owned()),
            px(size as f32),
            &[run],
            None,
        );
        f64::from(f32::from(line.width))
    }

    fn icon(&self, name: &str) -> Option<String> {
        self.icons.and_then(|resolver| resolver(name))
    }
}
