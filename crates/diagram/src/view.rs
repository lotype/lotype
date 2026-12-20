//! GPUI block view for Mermaid diagrams (`diagram`).

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, CursorStyle, Entity, Focusable as _, FontWeight,
    MouseButton, MouseDownEvent, RenderImage, SharedString, Task, Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use lotype_core::{BlockId, Document, Pos, Selection};
use lotype_ui::{BlockContent, EditorView};

use crate::card::{
    DiagramCardProps, RenderedPreview, render_copy_button, render_diagram_card, render_error_banner,
};
use crate::engine::{DiagramError, DiagramOptions, detect_type, kind_label, render_svg_with};
use crate::host::{DEFAULT_MONO_FONT, DEFAULT_SANS_FONT, GpuiHost};
use crate::render::{CachedDiagram, diagram_element, rasterize_diagram, theme_colors};
use crate::{BLOCK_TYPE, allows_selection_toolbar, slash_item};

pub use crate::host::IconResolver;

const MAX_DIAGRAM_CACHE: usize = 128;
const MAX_RASTER_CACHE: usize = 256;
const ZOOM_STEPS: [u16; 6] = [50, 75, 100, 125, 150, 200];
const DEFAULT_ZOOM_PCT: u16 = 100;
const DEFAULT_SLASH_ICON: &[u8] = include_bytes!("../assets/icons/diagram.svg");

fn elem_id(prefix: &str, block: BlockId) -> SharedString {
    SharedString::from(format!("{prefix}-{block}"))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DiagramCacheKey {
    source: String,
    colors: mermaid::Colors,
    max_width_bucket: u32,
}

/// Builder that configures and installs Mermaid diagram blocks on an [`EditorView`].
#[derive(Clone, Default)]
pub struct DiagramBlocks {
    options: DiagramOptions,
    icons: Option<IconResolver>,
    slash_icon: Option<Arc<[u8]>>,
}

impl DiagramBlocks {
    /// Creates a new configuration with default Mermaid rendering options.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the base [`DiagramOptions`] used for rendering.
    pub fn with_options(mut self, options: DiagramOptions) -> Self {
        self.options = options;
        self
    }

    /// Registers a custom SVG icon resolver for Mermaid `icon` references.
    pub fn with_icon_resolver(mut self, resolver: IconResolver) -> Self {
        self.icons = Some(resolver);
        self
    }

    /// Overrides the SVG icon shown for the `/diagram` (`/mermaid`) slash menu entry.
    pub fn with_slash_icon(mut self, svg: impl AsRef<[u8]>) -> Self {
        self.slash_icon = Some(Arc::from(svg.as_ref()));
        self
    }

    /// Installs the `diagram` block view, toolbar filter, and `/diagram`
    /// (`/mermaid`) slash menu entry onto `editor`.
    pub fn install(self, editor: EditorView, cx: &mut App) -> EditorView {
        let state = cx.new(|_| DiagramState::new(self.options, self.icons));
        let editor = match self.slash_icon {
            Some(svg) => editor.with_entry_icon(BLOCK_TYPE, svg),
            None => editor.with_default_entry_icon(BLOCK_TYPE, DEFAULT_SLASH_ICON),
        };
        editor
            .with_extra_slash_items([slash_item()])
            .with_toolbar_filter(allows_selection_toolbar)
            .with_block_view(BLOCK_TYPE, move |content, window, cx| {
                state.update(cx, |state, cx| state.render_block(content, window, cx))
            })
    }
}

/// Convenience installer for [`DiagramBlocks::new()`].
pub fn install(editor: EditorView, cx: &mut App) -> EditorView {
    DiagramBlocks::new().install(editor, cx)
}

pub(crate) struct DiagramState {
    options: DiagramOptions,
    icons: Option<IconResolver>,
    next_id: u64,
    diagrams: HashMap<DiagramCacheKey, Result<Arc<CachedDiagram>, DiagramError>>,
    rasters: HashMap<(u64, u16), Arc<RenderImage>>,
    last_valid: HashMap<BlockId, Arc<CachedDiagram>>,
    zoom_pct: HashMap<BlockId, u16>,
    pub(crate) copied: Option<(SharedString, Task<()>)>,
}

impl DiagramState {
    fn new(options: DiagramOptions, icons: Option<IconResolver>) -> Self {
        Self {
            options,
            icons,
            next_id: 1,
            diagrams: HashMap::new(),
            rasters: HashMap::new(),
            last_valid: HashMap::new(),
            zoom_pct: HashMap::new(),
            copied: None,
        }
    }

    fn prune_blocks(&mut self, doc: &Document) {
        let alive = |block: &BlockId| doc.block_type(*block).ok().as_deref() == Some(BLOCK_TYPE);
        self.last_valid.retain(|block, _| alive(block));
        self.zoom_pct.retain(|block, _| alive(block));
    }

    fn zoom_for(&self, block: BlockId) -> u16 {
        self.zoom_pct
            .get(&block)
            .copied()
            .unwrap_or(DEFAULT_ZOOM_PCT)
    }

    fn step_zoom(&mut self, block: BlockId, delta: isize) {
        let current = self.zoom_for(block);
        let idx = ZOOM_STEPS
            .iter()
            .position(|&step| step == current)
            .unwrap_or(2);
        let next = (idx as isize + delta).clamp(0, (ZOOM_STEPS.len() - 1) as isize) as usize;
        self.zoom_pct.insert(block, ZOOM_STEPS[next]);
    }

    fn reset_zoom(&mut self, block: BlockId) {
        self.zoom_pct.insert(block, DEFAULT_ZOOM_PCT);
    }

    fn diagram_cached(
        &mut self,
        source: &str,
        window: &Window,
        cx: &gpui::Context<Self>,
    ) -> Result<Arc<CachedDiagram>, DiagramError> {
        let colors = theme_colors(cx.theme());
        let viewport_w = f32::from(window.viewport_size().width);
        let max_width = (viewport_w - 80.0).clamp(320.0, 1280.0);
        let max_width_bucket = ((max_width / 64.0).round() as u32) * 64;
        let key = DiagramCacheKey {
            source: source.to_owned(),
            colors: colors.clone(),
            max_width_bucket,
        };
        if let Some(entry) = self.diagrams.get(&key) {
            return entry.clone();
        }
        if self.diagrams.len() >= MAX_DIAGRAM_CACHE {
            self.diagrams.clear();
            self.rasters.clear();
        }

        let sans = self
            .options
            .as_raw()
            .font_family
            .as_deref()
            .unwrap_or(DEFAULT_SANS_FONT);
        let mono = self
            .options
            .as_raw()
            .font_family_mono
            .as_deref()
            .unwrap_or(DEFAULT_MONO_FONT);
        let mut opts = self
            .options
            .clone()
            .with_font_family(sans)
            .with_font_family_mono(mono)
            .with_colors(Some(colors));
        if opts.as_raw().max_width.is_none() {
            opts = opts.with_max_width(Some(f64::from(max_width_bucket)));
        }

        let host = GpuiHost::new(window.text_system(), sans, mono, self.icons.as_ref());
        let font_size = opts.as_raw().font_size;
        let svg_renderer = cx.svg_renderer();
        let result = render_svg_with(source, &opts, &host).and_then(|drawing| {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1);
            CachedDiagram::from_drawing(id, drawing, sans, font_size, &svg_renderer)
                .map(Arc::new)
                .map_err(|message| DiagramError {
                    message,
                    code: mermaid::Code::Semantic,
                    kind: None,
                    line: 0,
                    column: 0,
                    snippet: String::new(),
                })
        });
        self.diagrams.insert(key, result.clone());
        result
    }

    fn raster_cached(
        &mut self,
        diagram: &CachedDiagram,
        zoom_pct: u16,
        cx: &gpui::Context<Self>,
    ) -> Result<RenderedPreview, DiagramError> {
        let key = (diagram.id, zoom_pct);
        if let Some(image) = self.rasters.get(&key) {
            return Ok(RenderedPreview {
                image: image.clone(),
                width: diagram.width,
                height: diagram.height,
            });
        }
        if self.rasters.len() >= MAX_RASTER_CACHE {
            self.rasters.clear();
        }
        let zoom = f32::from(zoom_pct) / 100.0;
        let svg_renderer = cx.svg_renderer();
        let image =
            rasterize_diagram(&svg_renderer, diagram, zoom).map_err(|message| DiagramError {
                message,
                code: mermaid::Code::Semantic,
                kind: Some(diagram.kind),
                line: 0,
                column: 0,
                snippet: String::new(),
            })?;
        self.rasters.insert(key, image.clone());
        Ok(RenderedPreview {
            image,
            width: diagram.width,
            height: diagram.height,
        })
    }

    fn render_block(
        &mut self,
        content: BlockContent,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> AnyElement {
        let block = content.block;
        let editable = content.is_editable();
        let editing = editable && content.is_editing();
        let editor_view = content.view().clone();
        let source_text = content.document.plain_text(block).unwrap_or_default();
        let trimmed = source_text.trim();
        let zoom_pct = self.zoom_for(block);
        let zoom = f32::from(zoom_pct) / 100.0;

        self.prune_blocks(content.document);

        let diagram_result = if trimmed.is_empty() {
            self.last_valid.remove(&block);
            None
        } else {
            let parsed = self.diagram_cached(trimmed, window, cx);
            if let Ok(diagram) = &parsed {
                self.last_valid.insert(block, diagram.clone());
            }
            Some(parsed)
        };

        let detected_kind = diagram_result
            .as_ref()
            .and_then(|res| res.as_ref().ok().map(|d| d.kind))
            .or_else(|| detect_type(trimmed));
        let title = match detected_kind {
            Some(kind) => format!("Mermaid · {}", kind_label(kind)),
            None => "Mermaid".to_owned(),
        };

        let rendered_preview = diagram_result
            .map(|res| res.and_then(|diagram| self.raster_cached(&diagram, zoom_pct, cx)));

        if !editing {
            return self.render_preview_block(
                block,
                editable,
                editor_view,
                title,
                source_text,
                rendered_preview,
                zoom_pct,
                zoom,
                cx,
            );
        }

        let stale_preview = self
            .last_valid
            .get(&block)
            .cloned()
            .and_then(|stale| self.raster_cached(&stale, zoom_pct, cx).ok());
        let source = div().w_full().children(content.text).into_any_element();
        let editor_for_done = editor_view.clone();

        render_diagram_card(
            self,
            editor_view,
            DiagramCardProps {
                title,
                hint: "Esc to preview",
                empty_placeholder: "Type Mermaid syntax, e.g. flowchart LR\\n  A --> B",
                source_text,
                copy_key: elem_id("diagram-copy", block),
                preview: rendered_preview,
                stale_preview,
                zoom,
                source,
                done_id: elem_id("diagram-done", block),
                on_done: Box::new(move |_, window, cx| {
                    editor_for_done.update(cx, |view, cx| {
                        view.update_editor(cx, |editor| {
                            let _ = editor.set_selection(Some(Selection::Blocks(vec![block])));
                        });
                        let focus = view.focus_handle(cx);
                        window.focus(&focus, cx);
                    });
                }),
            },
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_preview_block(
        &self,
        block: BlockId,
        editable: bool,
        editor_view: Entity<EditorView>,
        title: String,
        source_text: String,
        rendered_preview: Option<Result<RenderedPreview, DiagramError>>,
        zoom_pct: u16,
        zoom: f32,
        cx: &gpui::Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted_fg = theme.muted_foreground;
        let border = theme.border;
        let muted_bg = theme.muted;
        let danger = theme.danger;
        let has_diagram = matches!(rendered_preview, Some(Ok(_)));

        let header = h_flex()
            .w_full()
            .justify_between()
            .items_center()
            .gap_2()
            .px_2p5()
            .py_1()
            .border_b_1()
            .border_color(border.opacity(0.6))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted_fg)
                    .child(title),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .when(has_diagram, |row| {
                        row.child(self.render_zoom_controls(
                            block,
                            zoom_pct,
                            editor_view.clone(),
                            cx,
                        ))
                    })
                    .child(render_copy_button(
                        self,
                        elem_id("diagram-copy", block),
                        source_text.clone(),
                        editor_view.clone(),
                        cx,
                    )),
            );

        let body = match rendered_preview {
            None => div()
                .w_full()
                .py_4()
                .flex()
                .justify_center()
                .text_sm()
                .text_color(muted_fg)
                .child("Click to write a Mermaid diagram")
                .into_any_element(),
            Some(Ok(rendered)) => div()
                .w_full()
                .px_4()
                .py_3()
                .child(diagram_element(
                    rendered.image,
                    rendered.width,
                    rendered.height,
                    zoom,
                ))
                .overflow_x_scrollbar()
                .id(elem_id("diagram-scroll", block))
                .into_any_element(),
            Some(Err(err)) => v_flex()
                .w_full()
                .px_3()
                .py_2()
                .gap_1p5()
                .child(render_error_banner(&err, danger))
                .child(
                    div()
                        .text_xs()
                        .font_family(DEFAULT_MONO_FONT)
                        .text_color(muted_fg)
                        .child(source_text.clone()),
                )
                .into_any_element(),
        };

        let end_offset = source_text.len();
        let editor_for_click = editor_view;
        v_flex()
            .id(elem_id("diagram-block", block))
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(border.opacity(0.75))
            .bg(muted_bg.opacity(0.35))
            .when(editable, |el| {
                el.cursor(CursorStyle::PointingHand)
                    .hover(|style| style.bg(muted_bg.opacity(0.55)).border_color(border))
                    .on_mouse_down(
                        MouseButton::Left,
                        move |event: &MouseDownEvent, window, cx| {
                            if event.modifiers.shift {
                                return;
                            }
                            cx.stop_propagation();
                            editor_for_click.update(cx, |view, cx| {
                                let focus = view.focus_handle(cx);
                                window.focus(&focus, cx);
                                view.update_editor(cx, |editor| {
                                    let _ = editor.set_selection(Some(Selection::caret(Pos::new(
                                        block, end_offset,
                                    ))));
                                });
                            });
                        },
                    )
            })
            .debug_selector(|| "diagram-block".to_owned())
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_zoom_controls(
        &self,
        block: BlockId,
        zoom_pct: u16,
        editor_view: Entity<EditorView>,
        cx: &gpui::Context<Self>,
    ) -> AnyElement {
        let state_out = cx.entity();
        let state_reset = cx.entity();
        let state_in = cx.entity();
        let ed_out = editor_view.clone();
        let ed_reset = editor_view.clone();
        let ed_in = editor_view;

        h_flex()
            .gap_0p5()
            .items_center()
            .child(
                Button::new(elem_id("diagram-zoom-out", block))
                    .ghost()
                    .xsmall()
                    .label("−")
                    .tooltip("Zoom out")
                    .disabled(zoom_pct <= ZOOM_STEPS[0])
                    .debug_selector(|| "diagram-zoom-out".to_owned())
                    .on_click(move |_: &ClickEvent, _, cx| {
                        state_out.update(cx, |state, cx| {
                            state.step_zoom(block, -1);
                            cx.notify();
                        });
                        ed_out.update(cx, |_, cx| cx.notify());
                    }),
            )
            .child(
                Button::new(elem_id("diagram-zoom-reset", block))
                    .ghost()
                    .xsmall()
                    .label(format!("{zoom_pct}%"))
                    .tooltip("Reset zoom")
                    .debug_selector(|| "diagram-zoom-reset".to_owned())
                    .on_click(move |_: &ClickEvent, _, cx| {
                        state_reset.update(cx, |state, cx| {
                            state.reset_zoom(block);
                            cx.notify();
                        });
                        ed_reset.update(cx, |_, cx| cx.notify());
                    }),
            )
            .child(
                Button::new(elem_id("diagram-zoom-in", block))
                    .ghost()
                    .xsmall()
                    .label("+")
                    .tooltip("Zoom in")
                    .disabled(zoom_pct >= *ZOOM_STEPS.last().unwrap_or(&200))
                    .debug_selector(|| "diagram-zoom-in".to_owned())
                    .on_click(move |_: &ClickEvent, _, cx| {
                        state_in.update(cx, |state, cx| {
                            state.step_zoom(block, 1);
                            cx.notify();
                        });
                        ed_in.update(cx, |_, cx| cx.notify());
                    }),
            )
            .into_any_element()
    }
}
