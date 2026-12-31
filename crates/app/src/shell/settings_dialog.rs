//! Per-workspace & app settings modal dialog (AI base URL, OS Keychain API key,
//! dynamic `/models` refresh, editor font, reading width, `.md` mirror, Trash purge).

use gpui::{
    AnyElement, Context, Entity, MouseButton, Window, WindowAppearance, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme, Disableable, Sizable, StyledExt, h_flex, v_flex};

use super::AppWindow;
use crate::icons::{self, icon};
use crate::prefs::{EditorFontChoice, EditorSpacingChoice, ThemePreference};

/// Interactive state for the settings dialog.
pub struct SettingsDialogState {
    pub open: bool,
    pub base_url_input: Entity<InputState>,
    pub api_key_input: Entity<InputState>,
    pub model_input: Entity<InputState>,
    pub available_models: Vec<String>,
    pub loading_models: bool,
    pub status: Option<String>,
}

impl SettingsDialogState {
    pub fn new(window: &mut Window, cx: &mut Context<AppWindow>) -> Self {
        let base_url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://api.openai.com/v1"));
        let api_key_input = cx.new(|cx| {
            let mut state =
                InputState::new(window, cx).placeholder("Stored securely in OS Keychain");
            state.set_masked(true, window, cx);
            state
        });
        let model_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Select or type model ID"));
        for entity in [&base_url_input, &api_key_input, &model_input] {
            cx.subscribe_in(entity, window, |_, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        Self {
            open: false,
            base_url_input,
            api_key_input,
            model_input,
            available_models: Vec::new(),
            loading_models: false,
            status: None,
        }
    }
}

/// Renders the settings modal overlay when open.
pub fn render_settings_dialog(
    view: &AppWindow,
    _window: &mut Window,
    cx: &mut Context<AppWindow>,
) -> Option<AnyElement> {
    if !view.settings_dialog.open {
        return None;
    }
    let border = cx.theme().border;
    let bg = cx.theme().popover;
    let muted = cx.theme().muted_foreground;
    let auto_mirror = view.auto_mirror_enabled();
    let purge_days = view.trash_purge_days();
    let current_font = view.prefs.editor_font;
    let current_spacing = view.prefs.editor_spacing;
    let current_theme = view.prefs.theme_preference;
    let models = view.settings_dialog.available_models.clone();
    let loading = view.settings_dialog.loading_models;
    let status = view.settings_dialog.status.clone();

    let theme_row = h_flex().gap_2().children(
        [
            ThemePreference::System,
            ThemePreference::Light,
            ThemePreference::Dark,
        ]
        .into_iter()
        .map(|pref| {
            let active = pref == current_theme;
            let btn = Button::new(("set-theme", pref as usize))
                .small()
                .label(pref.label())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_theme_preference(pref, window, cx);
                }));
            if active { btn.outline() } else { btn.ghost() }
        }),
    );

    let font_row = h_flex().gap_2().children(
        [
            EditorFontChoice::Sans,
            EditorFontChoice::Serif,
            EditorFontChoice::Mono,
        ]
        .into_iter()
        .map(|font| {
            let active = font == current_font;
            let btn = Button::new(("set-font", font as usize))
                .small()
                .label(font.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_editor_font(font, cx);
                }));
            if active { btn.outline() } else { btn.ghost() }
        }),
    );

    let spacing_row = h_flex().gap_2().children(
        [
            EditorSpacingChoice::Compact,
            EditorSpacingChoice::Comfortable,
            EditorSpacingChoice::Relaxed,
        ]
        .into_iter()
        .map(|choice| {
            let active = choice == current_spacing;
            let btn = Button::new(("set-spacing", choice as usize))
                .small()
                .label(choice.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.prefs.editor_spacing = choice;
                    let _ = this.prefs.save();
                    let spacing = choice.to_spacing();
                    for editor in this.save_state.cache.editors() {
                        editor.update(cx, |ed, cx| ed.set_spacing(spacing, cx));
                    }
                    cx.notify();
                }));
            if active { btn.outline() } else { btn.ghost() }
        }),
    );

    let mirror_row = h_flex()
        .gap_2()
        .items_center()
        .child({
            let btn = Button::new("set-auto-mirror")
                .small()
                .label(if auto_mirror {
                    "Auto Mirror: ON"
                } else {
                    "Auto Mirror: OFF"
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_auto_mirror(cx);
                }));
            if auto_mirror {
                btn.outline()
            } else {
                btn.ghost()
            }
        })
        .child(
            Button::new("set-mirror-now")
                .small()
                .outline()
                .label("Mirror Now")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.mirror_all_markdown(window, cx);
                })),
        );

    let purge_row = h_flex().gap_2().children(
        [(None, "Never"), (Some(7), "7 days"), (Some(30), "30 days")]
            .into_iter()
            .enumerate()
            .map(|(i, (days, label))| {
                let btn = Button::new(("set-purge", i))
                    .small()
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_trash_purge_days(days, cx);
                    }));
                if purge_days == days {
                    btn.outline()
                } else {
                    btn.ghost()
                }
            }),
    );

    let model_chips = (!models.is_empty()).then(|| {
        let mut list = h_flex()
            .gap_1()
            .flex_wrap()
            .max_h(px(96.))
            .overflow_hidden();
        for (idx, model) in models.iter().take(12).enumerate() {
            let m = model.clone();
            list = list.child(
                Button::new(("pick-model", idx))
                    .xsmall()
                    .ghost()
                    .label(model.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings_dialog
                            .model_input
                            .update(cx, |input, cx| input.set_value(m.clone(), window, cx));
                        cx.notify();
                    })),
            );
        }
        list
    });

    Some(
        div()
            .id("settings-backdrop")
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
                    this.settings_dialog.open = false;
                    this.restore_editor_focus(window, cx);
                    cx.notify();
                    cx.stop_propagation();
                }),
            )
            .child(
                v_flex()
                    .w(px(520.))
                    .max_h(px(640.))
                    .rounded_lg()
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        h_flex()
                            .px_5()
                            .py_3p5()
                            .flex_none()
                            .justify_between()
                            .items_center()
                            .border_b_1()
                            .border_color(border)
                            .child(div().text_base().font_bold().child("Settings"))
                            .child(
                                Button::new("set-close-x")
                                    .xsmall()
                                    .ghost()
                                    .icon(icon(icons::X).with_size(px(16.)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.settings_dialog.open = false;
                                        this.restore_editor_focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("settings-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .gap_4()
                            .p_5()
                            .child(
                                v_flex()
                                    .gap_2()
                                    .pb_3()
                                    .border_b_1()
                                    .border_color(border)
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("AI (OPENAI-COMPATIBLE)"),
                                    )
                                    .child(div().text_xs().text_color(muted).child("Base URL"))
                                    .child(Input::new(&view.settings_dialog.base_url_input))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child("API Key (OS Keychain)"),
                                    )
                                    .child(
                                        Input::new(&view.settings_dialog.api_key_input)
                                            .mask_toggle(),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .child(div().flex_1().child(Input::new(
                                                &view.settings_dialog.model_input,
                                            )))
                                            .child(
                                                Button::new("set-refresh-models")
                                                    .small()
                                                    .outline()
                                                    .disabled(loading)
                                                    .tooltip("Refresh models")
                                                    .icon(
                                                        icon(icons::REFRESH_CW).with_size(px(14.)),
                                                    )
                                                    .on_click(cx.listener(
                                                        |this, _, window, cx| {
                                                            this.refresh_ai_models(window, cx);
                                                        },
                                                    )),
                                            ),
                                    )
                                    .children(model_chips)
                                    .child(
                                        h_flex().justify_end().child(
                                            Button::new("set-save-ai")
                                                .small()
                                                .primary()
                                                .label("Save AI Settings")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.save_ai_settings(window, cx);
                                                })),
                                        ),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .gap_2()
                                    .pb_3()
                                    .border_b_1()
                                    .border_color(border)
                                    .child(div().text_xs().text_color(muted).child("THEME"))
                                    .child(theme_row),
                            )
                            .child(
                                v_flex()
                                    .gap_2()
                                    .pb_3()
                                    .border_b_1()
                                    .border_color(border)
                                    .child(div().text_xs().text_color(muted).child("EDITOR FONT"))
                                    .child(font_row),
                            )
                            .child(
                                v_flex()
                                    .gap_2()
                                    .pb_3()
                                    .border_b_1()
                                    .border_color(border)
                                    .child(div().text_xs().text_color(muted).child("BLOCK SPACING"))
                                    .child(spacing_row),
                            )
                            .child(
                                v_flex()
                                    .gap_2()
                                    .pb_3()
                                    .border_b_1()
                                    .border_color(border)
                                    .child(
                                        v_flex()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child("MARKDOWN MIRROR"),
                                            )
                                            .child(
                                                div().text_xs().text_color(muted).child(
                                                    "One-way backup to <workspace>/markdown/. External edits are not synced back.",
                                                ),
                                            ),
                                    )
                                    .child(mirror_row),
                            )
                            .child(
                                v_flex()
                                    .gap_2()
                                    .child(
                                        div().text_xs().text_color(muted).child("TRASH AUTO-PURGE"),
                                    )
                                    .child(purge_row),
                            )
                            .child(super::updater_panel::render_updates_section(view, cx)),
                    )
                    .child(
                        h_flex()
                            .px_5()
                            .py_3()
                            .flex_none()
                            .gap_2()
                            .justify_between()
                            .items_center()
                            .border_t_1()
                            .border_color(border)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .children(status),
                            )
                            .child(
                                Button::new("set-close")
                                    .small()
                                    .outline()
                                    .label("Done")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.settings_dialog.open = false;
                                        this.restore_editor_focus(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

impl AppWindow {
    pub(crate) fn apply_theme_preference(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.prefs.theme_preference {
            ThemePreference::System => {
                // Clear any forced NSApplication/native appearance so macOS tracks
                // the system setting for native controls (including traffic lights).
                cx.set_window_appearance(None);
                gpui_component::Theme::sync_system_appearance(Some(window), cx);
            }
            ThemePreference::Light => {
                cx.set_window_appearance(Some(WindowAppearance::Light));
                gpui_component::Theme::change(gpui_component::ThemeMode::Light, Some(window), cx);
            }
            ThemePreference::Dark => {
                cx.set_window_appearance(Some(WindowAppearance::Dark));
                gpui_component::Theme::change(gpui_component::ThemeMode::Dark, Some(window), cx);
            }
        }
        Self::apply_accent_colors(cx);
    }

    pub(crate) fn sync_system_theme(&self, window: &mut Window, cx: &mut Context<Self>) {
        gpui_component::Theme::sync_system_appearance(Some(window), cx);
        Self::apply_accent_colors(cx);
    }

    fn apply_accent_colors(cx: &mut Context<Self>) {
        // Override gpui-component's default monochrome shadcn primary with a
        // crisp native blue accent so primary CTAs stand out in Light and Dark mode.
        gpui_component::Theme::update(cx, |theme| {
            let (base, hover, active) = if theme.mode.is_dark() {
                (
                    gpui::rgb(0x3b82f6).into(),
                    gpui::rgb(0x2563eb).into(),
                    gpui::rgb(0x1d4ed8).into(),
                )
            } else {
                (
                    gpui::rgb(0x2563eb).into(),
                    gpui::rgb(0x1d4ed8).into(),
                    gpui::rgb(0x1e40af).into(),
                )
            };
            let fg: gpui::Hsla = gpui::white();
            theme.colors.primary = base;
            theme.colors.primary_hover = hover;
            theme.colors.primary_active = active;
            theme.colors.primary_foreground = fg;
            theme.colors.button_primary = base;
            theme.colors.button_primary_hover = hover;
            theme.colors.button_primary_active = active;
            theme.colors.button_primary_foreground = fg;
        });
    }

    pub(crate) fn set_theme_preference(
        &mut self,
        pref: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prefs.theme_preference = pref;
        let _ = self.prefs.save();
        self.apply_theme_preference(window, cx);
        cx.notify();
    }
}
