//! Export modal dialog for DOCX and embedded Typst PDF output.

use gpui::{AnyElement, Context, MouseButton, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::{ActiveTheme, Disableable, Sizable, StyledExt, h_flex, v_flex};
use lotype_export::{ExportFont, ExportOptions, ExportScope, Margins, PageSize};

use super::AppWindow;

/// Export format selected in the export dialog.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExportFormat {
    /// Embedded Typst PDF.
    #[default]
    Pdf,
    /// `docx-rs` Word document.
    Docx,
}

/// Interactive state for the export modal.
#[derive(Debug, Clone, Default)]
pub struct ExportDialogState {
    /// Whether the modal is open.
    pub open: bool,
    /// Selected output format.
    pub format: ExportFormat,
    /// Whether the dialog displays an explicit PDF / DOCX format selector.
    pub show_format_picker: bool,
    /// Shared formatting options.
    pub options: ExportOptions,
    /// Last status or error message.
    pub status: Option<String>,
}

/// Renders the export modal overlay when open.
pub fn render_export_dialog(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> Option<AnyElement> {
    if !view.export_dialog.open {
        return None;
    }
    let state = view.export_dialog.clone();
    let has_active_page = view.active_page_id.is_some();
    let border = cx.theme().border;
    let bg = cx.theme().popover;
    let muted = cx.theme().muted_foreground;
    let modal_title = if state.show_format_picker {
        "Export Document"
    } else {
        match state.format {
            ExportFormat::Pdf => "Export to PDF",
            ExportFormat::Docx => "Export to DOCX",
        }
    };

    let format_row = state.show_format_picker.then(|| {
        h_flex()
            .gap_2()
            .child(exp_toggle(
                "PDF",
                state.format == ExportFormat::Pdf,
                "exp-fmt-pdf",
                cx.listener(|this, _, _, cx| {
                    this.export_dialog.format = ExportFormat::Pdf;
                    cx.notify();
                }),
            ))
            .child(exp_toggle(
                "DOCX",
                state.format == ExportFormat::Docx,
                "exp-fmt-docx",
                cx.listener(|this, _, _, cx| {
                    this.export_dialog.format = ExportFormat::Docx;
                    cx.notify();
                }),
            ))
    });

    let scope_row = h_flex()
        .gap_2()
        .child(exp_toggle(
            "Single Page",
            state.options.scope == ExportScope::SinglePage,
            "exp-scope-single",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.scope = ExportScope::SinglePage;
                cx.notify();
            }),
        ))
        .child(exp_toggle(
            "Page + Subtree",
            state.options.scope == ExportScope::Subtree,
            "exp-scope-subtree",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.scope = ExportScope::Subtree;
                cx.notify();
            }),
        ));

    let size_row = h_flex()
        .gap_2()
        .child(exp_toggle(
            "A4",
            state.options.page_size == PageSize::A4,
            "exp-size-a4",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.page_size = PageSize::A4;
                cx.notify();
            }),
        ))
        .child(exp_toggle(
            "Letter",
            state.options.page_size == PageSize::Letter,
            "exp-size-letter",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.page_size = PageSize::Letter;
                cx.notify();
            }),
        ));

    let margin_row = h_flex()
        .gap_2()
        .child(exp_toggle(
            "Narrow",
            state.options.margins == Margins::Narrow,
            "exp-margin-narrow",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.margins = Margins::Narrow;
                cx.notify();
            }),
        ))
        .child(exp_toggle(
            "Normal",
            state.options.margins == Margins::Normal,
            "exp-margin-normal",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.margins = Margins::Normal;
                cx.notify();
            }),
        ))
        .child(exp_toggle(
            "Wide",
            state.options.margins == Margins::Wide,
            "exp-margin-wide",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.margins = Margins::Wide;
                cx.notify();
            }),
        ));

    let font_row = h_flex()
        .gap_2()
        .child(exp_toggle(
            "Sans",
            state.options.font == ExportFont::Sans,
            "exp-font-sans",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.font = ExportFont::Sans;
                cx.notify();
            }),
        ))
        .child(exp_toggle(
            "Serif",
            state.options.font == ExportFont::Serif,
            "exp-font-serif",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.font = ExportFont::Serif;
                cx.notify();
            }),
        ))
        .child(exp_toggle(
            "Mono",
            state.options.font == ExportFont::Mono,
            "exp-font-mono",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.font = ExportFont::Mono;
                cx.notify();
            }),
        ));

    let include_row = h_flex()
        .gap_2()
        .child(exp_toggle(
            "Title",
            state.options.include_title,
            "exp-inc-title",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.include_title =
                    !this.export_dialog.options.include_title;
                cx.notify();
            }),
        ))
        .child(exp_toggle(
            "Properties",
            state.options.include_properties,
            "exp-inc-props",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.include_properties =
                    !this.export_dialog.options.include_properties;
                cx.notify();
            }),
        ))
        .child(exp_toggle(
            "TOC",
            state.options.include_toc,
            "exp-inc-toc",
            cx.listener(|this, _, _, cx| {
                this.export_dialog.options.include_toc = !this.export_dialog.options.include_toc;
                cx.notify();
            }),
        ));

    let field = |label: &'static str, row: gpui::Div| {
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(label))
            .child(row)
    };

    Some(
        div()
            .id("export-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(gpui::hsla(0., 0., 0., 0.35))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.export_dialog.open = false;
                    this.restore_editor_focus(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(
                v_flex()
                    .w(px(440.))
                    .gap_4()
                    .p_5()
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().text_base().font_bold().child(modal_title))
                    .children(format_row.map(|row| field("FORMAT", row)))
                    .child(field("SCOPE", scope_row))
                    .child(field("PAGE SIZE", size_row))
                    .child(field("MARGINS", margin_row))
                    .child(field("FONT", font_row))
                    .child(field("INCLUDE", include_row))
                    .children(
                        state
                            .status
                            .or_else(|| (!has_active_page).then(|| "Open a page to export.".into()))
                            .map(|msg| div().text_xs().text_color(muted).child(msg)),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .pt_2()
                            .child(Button::new("exp-cancel").ghost().label("Cancel").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.export_dialog.open = false;
                                    this.restore_editor_focus(window, cx);
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new("exp-run")
                                    .primary()
                                    .disabled(!has_active_page)
                                    .label("Export…")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.run_export(window, cx);
                                    })),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

fn exp_toggle(
    label: &'static str,
    active: bool,
    id: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Button {
    let btn = Button::new(id).small().label(label).on_click(on_click);
    if active { btn.outline() } else { btn.ghost() }
}
