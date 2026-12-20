//! Theme color mapping, parsed SVG caching, and Retina-aware rasterization.

use std::sync::Arc;

use gpui::{
    AnyElement, Hsla, ParsedSvg, RenderImage, SvgRenderer, SvgSize, div, img, prelude::*, px,
};
use gpui_component::Theme;
use mermaid::{Colors, Drawing, Kind, Link, Rgba};

/// Maximum pixel dimension allowed by GPUI's `resvg` rasterizer (`8192px`),
/// leaving headroom below `SMOOTH_SVG_SCALE_FACTOR` (2×).
const MAX_RASTER_DIM: f32 = 4096.0;

/// Cached parsed Mermaid SVG, ready to be rasterized at any zoom level without
/// re-running Mermaid layout or `usvg` parsing.
#[derive(Clone)]
pub(crate) struct CachedDiagram {
    pub(crate) id: u64,
    pub(crate) kind: Kind,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) parsed: Arc<ParsedSvg>,
    #[allow(dead_code)]
    pub(crate) links: Vec<Link>,
}

impl CachedDiagram {
    pub(crate) fn from_drawing(
        id: u64,
        drawing: Drawing,
        font_family: &str,
        font_size: f64,
        svg_renderer: &SvgRenderer,
    ) -> Result<Self, String> {
        let svg = with_root_font_attrs(&drawing.svg, font_family, font_size);
        let parsed = svg_renderer
            .parse_svg(svg.as_bytes())
            .map_err(|err| format!("SVG parse error: {err}"))?;
        Ok(Self {
            id,
            kind: drawing.kind,
            width: (drawing.width as f32).max(1.0),
            height: (drawing.height as f32).max(1.0),
            parsed: Arc::new(parsed),
            links: drawing.links,
        })
    }
}

/// Injects explicit `font-family` and `font-size` SVG presentation attributes
/// onto the root `<svg>` element so `usvg` inherits the measured sans-serif
/// font instead of falling back to its default serif font when `bezel-mermaid`
/// emits CSS `font:` shorthand and `--_*` custom properties in `style`.
fn with_root_font_attrs(svg: &str, font_family: &str, font_size: f64) -> String {
    let Some(rest) = svg.strip_prefix("<svg ") else {
        return svg.to_owned();
    };
    let escaped_family = font_family
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!("<svg font-family=\"{escaped_family}, sans-serif\" font-size=\"{font_size}px\" {rest}")
}

/// Converts a GPUI [`Hsla`] color into an sRGB `[r, g, b, a]` byte array.
pub(crate) fn hsla_to_rgba(color: Hsla) -> Rgba {
    let rgba = gpui::Rgba::from(color);
    let to_u8 = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    [to_u8(rgba.r), to_u8(rgba.g), to_u8(rgba.b), to_u8(rgba.a)]
}

/// Maps the active GPUI [`Theme`] (light or dark) into static [`Colors`] so
/// `bezel-mermaid` resolves every `--bezel-*` variable and `color-mix()` to
/// concrete hex values understood by `resvg`.
pub(crate) fn theme_colors(theme: &Theme) -> Colors {
    let dark = theme.is_dark();
    let fg = hsla_to_rgba(theme.foreground);
    let bg = hsla_to_rgba(theme.background);
    let muted = hsla_to_rgba(theme.muted_foreground);
    let line = if dark {
        blend_rgba(fg, bg, 0.82)
    } else {
        blend_rgba(fg, bg, 0.85)
    };
    let surface = if dark {
        blend_rgba(hsla_to_rgba(theme.secondary), bg, 0.85)
    } else {
        hsla_to_rgba(theme.muted)
    };
    let surface_alt = if dark {
        blend_rgba(fg, bg, 0.14)
    } else {
        blend_rgba(fg, bg, 0.08)
    };
    let border = if dark {
        blend_rgba(fg, bg, 0.32)
    } else {
        blend_rgba(fg, bg, 0.35)
    };
    let accent = hsla_to_rgba(theme.blue);
    let critical = hsla_to_rgba(theme.danger);
    let series = [
        hsla_to_rgba(theme.chart_1),
        hsla_to_rgba(theme.chart_2),
        hsla_to_rgba(theme.chart_3),
        hsla_to_rgba(theme.chart_4),
        hsla_to_rgba(theme.chart_5),
        hsla_to_rgba(theme.blue),
        hsla_to_rgba(theme.green),
        hsla_to_rgba(theme.yellow),
    ];
    Colors {
        bg,
        fg,
        muted,
        line,
        surface,
        surface_alt,
        border,
        accent,
        critical,
        series,
    }
}

/// Rasterizes a cached [`ParsedSvg`] at `scale`, clamped so the output stays
/// within GPUI's texture limits.
pub(crate) fn rasterize_diagram(
    svg_renderer: &SvgRenderer,
    diagram: &CachedDiagram,
    zoom: f32,
) -> Result<Arc<RenderImage>, String> {
    let max_dim = diagram.width.max(diagram.height).max(1.0);
    let clamped_scale = zoom
        .clamp(0.25, 4.0)
        .min(MAX_RASTER_DIM / max_dim)
        .max(0.25);
    svg_renderer
        .render_parsed(&diagram.parsed, SvgSize::ScaleFactor(clamped_scale))
        .map_err(|err| format!("SVG rasterization error: {err}"))
}

/// Builds the GPUI element displaying a rasterized diagram centered inside its block.
pub(crate) fn diagram_element(
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
    zoom: f32,
) -> AnyElement {
    let display_w = (width * zoom).max(1.0);
    let display_h = (height * zoom).max(1.0);
    div()
        .w_full()
        .flex()
        .justify_center()
        .child(img(image).flex_none().w(px(display_w)).h(px(display_h)))
        .into_any_element()
}

fn blend_rgba(a: Rgba, b: Rgba, weight_a: f32) -> Rgba {
    let w = weight_a.clamp(0.0, 1.0);
    let inv = 1.0 - w;
    let mix = |ca: u8, cb: u8| (f32::from(ca) * w + f32::from(cb) * inv).round() as u8;
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), 255]
}

#[cfg(test)]
mod tests {
    use super::with_root_font_attrs;

    #[test]
    fn with_root_font_attrs_escapes_all_xml_attribute_metacharacters() {
        let out = with_root_font_attrs(
            "<svg viewBox=\"0 0 10 10\"></svg>",
            "Font & \"Quote\" <Tag>",
            16.0,
        );
        assert!(out.starts_with(
            "<svg font-family=\"Font &amp; &quot;Quote&quot; &lt;Tag&gt;, sans-serif\" font-size=\"16px\" viewBox="
        ));
    }
}
