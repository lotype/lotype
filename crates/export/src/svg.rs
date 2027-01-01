//! SVG-to-PNG rasterizer for embedding KaTeX math and Mermaid diagrams in DOCX.

use std::sync::{Arc, OnceLock};

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Tree, fontdb};

const RENDER_SCALE: f32 = 2.0;
const MAX_PIXEL_DIM: f32 = 2048.0;

fn fontdb() -> Arc<fontdb::Database> {
    static DB: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
    Arc::clone(DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    }))
}

/// Rasterizes `svg` into PNG bytes plus logical display dimensions `(width, height)`
/// scaled to fit within `(max_w, max_h)` while preserving aspect ratio.
pub(crate) fn rasterize_display(svg: &str, max_w: f32, max_h: f32) -> Option<(Vec<u8>, u32, u32)> {
    let tree = parse_svg(svg)?;
    let size = tree.size();
    let (raw_w, raw_h) = (size.width(), size.height());
    if raw_w <= 0.0 || raw_h <= 0.0 {
        return None;
    }
    let display_scale = (max_w / raw_w).min(max_h / raw_h).min(1.0);
    let disp_w = (raw_w * display_scale).round().max(1.0) as u32;
    let disp_h = (raw_h * display_scale).round().max(1.0) as u32;
    let png = render_png(&tree, raw_w, raw_h, RENDER_SCALE)?;
    Some((png, disp_w, disp_h))
}

/// Rasterizes an inline equation SVG into PNG bytes sized to `target_h` points tall.
pub(crate) fn rasterize_inline(svg: &str, target_h: f32) -> Option<(Vec<u8>, u32, u32)> {
    let tree = parse_svg(svg)?;
    let size = tree.size();
    let (raw_w, raw_h) = (size.width(), size.height());
    if raw_w <= 0.0 || raw_h <= 0.0 {
        return None;
    }
    let scale = target_h / raw_h;
    let disp_w = (raw_w * scale).round().max(1.0) as u32;
    let disp_h = target_h.round().max(1.0) as u32;
    let png = render_png(&tree, raw_w, raw_h, scale.max(1.0) * RENDER_SCALE)?;
    Some((png, disp_w, disp_h))
}

fn parse_svg(svg: &str) -> Option<Tree> {
    let opts = Options {
        fontdb: fontdb(),
        ..Options::default()
    };
    Tree::from_str(svg, &opts).ok()
}

fn render_png(tree: &Tree, raw_w: f32, raw_h: f32, desired_scale: f32) -> Option<Vec<u8>> {
    let cap_scale = (MAX_PIXEL_DIM / raw_w).min(MAX_PIXEL_DIM / raw_h);
    let scale = desired_scale.min(cap_scale).max(0.1);
    let px_w = (raw_w * scale).ceil().max(1.0) as u32;
    let px_h = (raw_h * scale).ceil().max(1.0) as u32;
    let mut pixmap = Pixmap::new(px_w, px_h)?;
    let transform = Transform::from_scale(scale, scale);
    resvg::render(tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}
