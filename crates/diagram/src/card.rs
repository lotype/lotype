//! Diagram preview header, live-edit card, error banner, and single-button Copy.

use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Entity, FontWeight, MouseButton, RenderImage, SharedString,
    Window, div, prelude::*,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use lotype_ui::{CopyButton, EditorView, copy_button};

use crate::engine::DiagramError;
use crate::format_fenced_mermaid;
use crate::host::DEFAULT_MONO_FONT;
use crate::render::diagram_element;
use crate::view::DiagramState;

pub(crate) type ActionHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Ready-to-display diagram bitmap with its logical SVG dimensions.
#[derive(Clone)]
pub(crate) struct RenderedPreview {
    pub(crate) image: Arc<RenderImage>,
    pub(crate) width: f32,
    pub(crate) height: f32,
}

pub(crate) struct DiagramCardProps {
    pub(crate) title: String,
    pub(crate) hint: &'static str,
    pub(crate) empty_placeholder: &'static str,
    pub(crate) source_text: String,
    pub(crate) copy_key: SharedString,
    pub(crate) preview: Option<Result<RenderedPreview, DiagramError>>,
    pub(crate) stale_preview: Option<RenderedPreview>,
    pub(crate) zoom: f32,
    pub(crate) source: AnyElement,
    pub(crate) done_id: SharedString,
    pub(crate) on_done: ActionHandler,
}

/// Renders the live-edit card shown while the caret is inside a `diagram` block.
pub(crate) fn render_diagram_card(
    state: &DiagramState,
    editor_view: Entity<EditorView>,
    props: DiagramCardProps,
    cx: &gpui::Context<DiagramState>,
) -> AnyElement {
    let theme = cx.theme();
    let fg = theme.foreground;
    let muted_fg = theme.muted_foreground;
    let border = theme.border;
    let muted_bg = theme.muted;
    let bg = theme.background;
    let danger = theme.danger;
    let accent = theme.primary.opacity(0.6);

    let preview_scroll_id =
        SharedString::from(format!("diagram-preview-scroll-{}", props.copy_key));
    let stale_scroll_id = SharedString::from(format!("diagram-stale-scroll-{}", props.copy_key));
    let copy_button = render_copy_button(state, props.copy_key, props.source_text, editor_view, cx);
    let done_button = render_done_button(props.done_id, props.on_done, cx);

    let header = h_flex()
        .w_full()
        .rounded_t_md()
        .justify_between()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .border_b_1()
        .border_color(border)
        .bg(bg.opacity(0.6))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(props.title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted_fg)
                        .truncate()
                        .child(props.hint),
                ),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .flex_none()
                .child(copy_button)
                .child(done_button),
        );

    let preview = match props.preview {
        None => div()
            .w_full()
            .py_4()
            .px_3()
            .flex()
            .justify_center()
            .text_xs()
            .text_color(muted_fg)
            .child(props.empty_placeholder)
            .into_any_element(),
        Some(Ok(rendered)) => div()
            .w_full()
            .px_4()
            .py_3()
            .child(diagram_element(
                rendered.image,
                rendered.width,
                rendered.height,
                props.zoom,
            ))
            .overflow_x_scrollbar()
            .id(preview_scroll_id)
            .into_any_element(),
        Some(Err(err)) => v_flex()
            .w_full()
            .px_3()
            .py_2()
            .gap_1p5()
            .children(props.stale_preview.map(|stale| {
                div()
                    .w_full()
                    .opacity(0.45)
                    .debug_selector(|| "diagram-stale-preview".to_owned())
                    .child(diagram_element(
                        stale.image,
                        stale.width,
                        stale.height,
                        props.zoom,
                    ))
                    .overflow_x_scrollbar()
                    .id(stale_scroll_id)
            }))
            .child(render_error_banner(&err, danger))
            .into_any_element(),
    };

    let source = div()
        .w_full()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(border)
        .bg(bg.opacity(0.4))
        .rounded_b_md()
        .font_family(DEFAULT_MONO_FONT)
        .text_sm()
        .debug_selector(|| "diagram-source".to_owned())
        .child(props.source);

    v_flex()
        .w_full()
        .rounded_md()
        .border_1()
        .border_color(accent)
        .bg(muted_bg)
        .debug_selector(|| "diagram-block-editing".to_owned())
        .child(header)
        .child(preview)
        .child(source)
        .into_any_element()
}

/// Renders the error banner showing headline and optional caret snippet.
pub(crate) fn render_error_banner(err: &DiagramError, danger: gpui::Hsla) -> AnyElement {
    let snippet = err.snippet.trim_end().to_owned();
    v_flex()
        .w_full()
        .px_2p5()
        .py_1p5()
        .gap_1()
        .rounded_sm()
        .bg(danger.opacity(0.1))
        .debug_selector(|| "diagram-error".to_owned())
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(danger)
                .child(err.headline()),
        )
        .when(!snippet.is_empty(), |box_el| {
            box_el.child(
                div()
                    .text_xs()
                    .font_family(DEFAULT_MONO_FONT)
                    .text_color(danger.opacity(0.9))
                    .child(snippet),
            )
        })
        .into_any_element()
}

/// Renders the single Copy button that copies a fenced `` ```mermaid `` block
/// so pasting back into the editor restores the Mermaid diagram block.
pub(crate) fn render_copy_button(
    state: &DiagramState,
    copy_key: SharedString,
    source_text: String,
    editor_view: Entity<EditorView>,
    cx: &gpui::Context<DiagramState>,
) -> AnyElement {
    copy_button(
        &state.copied,
        CopyButton {
            id: copy_key,
            tooltip: "Copy Mermaid",
            debug_id: "diagram-copy",
            editor_view,
        },
        |state: &mut DiagramState| &mut state.copied,
        move || format_fenced_mermaid(&source_text),
        cx,
    )
}

fn render_done_button(id: SharedString, on_done: ActionHandler, cx: &App) -> AnyElement {
    let accent = cx.theme().blue;
    let style = ButtonCustomVariant::new(cx)
        .color(accent)
        .foreground(cx.theme().background)
        .hover(accent.opacity(0.9))
        .active(accent.opacity(0.8));
    Button::new(id)
        .xsmall()
        .custom(style)
        .bg(accent)
        .label("Done")
        .debug_selector(|| "diagram-done".to_owned())
        .on_click(move |event: &ClickEvent, window, cx| on_done(event, window, cx))
        .into_any_element()
}
