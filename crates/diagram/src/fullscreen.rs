//! Fullscreen diagram viewer overlay with drag-to-pan, mouse-wheel zoom,
//! toolbar zoom controls, and keyboard shortcuts (`Esc`, `+`, `-`, `0`).

use std::time::Duration;

use gpui::{
    Anchor, AnyElement, ClickEvent, CursorStyle, Entity, FocusHandle, FontWeight, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, Window,
    anchored, black, deferred, div, img, point, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use lotype_core::BlockId;
use lotype_ui::EditorView;

use crate::BLOCK_TYPE;
use crate::card::RenderedPreview;
use crate::engine::validate_with;
use crate::view::{DEFAULT_ZOOM_PCT, DiagramState, MAX_ZOOM_PCT, MIN_ZOOM_PCT, elem_id};

const ZOOM_STEPS: [u16; 10] = [25, 50, 75, 100, 125, 150, 200, 250, 300, 400];

pub(crate) struct FullscreenState {
    pub(crate) block: BlockId,
    pub(crate) focus: FocusHandle,
    pub(crate) pan: Point<f32>,
    pub(crate) drag_origin: Option<(Point<Pixels>, Point<f32>)>,
}

impl DiagramState {
    pub(crate) fn zoom_for(&self, block: BlockId) -> u16 {
        self.zoom_pct
            .get(&block)
            .copied()
            .unwrap_or(DEFAULT_ZOOM_PCT)
    }

    fn set_zoom(&mut self, block: BlockId, next_pct: u16) {
        let prev = self.zoom_for(block);
        let clamped = next_pct.clamp(MIN_ZOOM_PCT, MAX_ZOOM_PCT);
        if clamped == prev {
            return;
        }
        self.zoom_pct.insert(block, clamped);
        if let Some(fs) = self.fullscreen.as_mut().filter(|fs| fs.block == block) {
            let ratio = f32::from(clamped) / f32::from(prev);
            fs.pan = point(fs.pan.x * ratio, fs.pan.y * ratio);
        }
    }

    pub(crate) fn step_zoom(&mut self, block: BlockId, delta: isize) {
        let current = self.zoom_for(block);
        let next = if delta > 0 {
            ZOOM_STEPS
                .iter()
                .copied()
                .find(|&step| step > current)
                .unwrap_or(MAX_ZOOM_PCT)
        } else {
            ZOOM_STEPS
                .iter()
                .rev()
                .copied()
                .find(|&step| step < current)
                .unwrap_or(MIN_ZOOM_PCT)
        };
        self.set_zoom(block, next);
    }

    pub(crate) fn wheel_zoom(&mut self, block: BlockId, delta_y: f32) {
        let current = f32::from(self.zoom_for(block));
        let factor = (1.0 + delta_y * 0.0025).clamp(0.75, 1.35);
        let mut next = (current * factor).round() as u16;
        if next == self.zoom_for(block) {
            next = if delta_y > 0.0 {
                next.saturating_add(5)
            } else {
                next.saturating_sub(5)
            };
        }
        self.set_zoom(block, next);
    }

    pub(crate) fn reset_view(&mut self, block: BlockId) {
        self.zoom_pct.insert(block, DEFAULT_ZOOM_PCT);
        if let Some(fs) = self.fullscreen.as_mut().filter(|fs| fs.block == block) {
            fs.pan = point(0.0, 0.0);
            fs.drag_origin = None;
        }
    }

    pub(crate) fn begin_pan(&mut self, position: Point<Pixels>) {
        if let Some(fs) = self.fullscreen.as_mut() {
            fs.drag_origin = Some((position, fs.pan));
        }
    }

    pub(crate) fn update_pan(&mut self, position: Point<Pixels>) -> bool {
        let Some(fs) = self.fullscreen.as_mut() else {
            return false;
        };
        let Some((origin, start_pan)) = fs.drag_origin else {
            return false;
        };
        let dx = f32::from(position.x - origin.x);
        let dy = f32::from(position.y - origin.y);
        fs.pan = point(start_pan.x + dx, start_pan.y + dy);
        true
    }

    pub(crate) fn end_pan(&mut self) -> bool {
        let Some(fs) = self.fullscreen.as_mut() else {
            return false;
        };
        fs.drag_origin.take().is_some()
    }

    pub(crate) fn open_fullscreen(
        &mut self,
        block: BlockId,
        editor_view: &Entity<EditorView>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.ensure_observer(editor_view, window, cx);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.fullscreen_painted = true;
        self.fullscreen = Some(FullscreenState {
            block,
            focus,
            pan: point(0.0, 0.0),
            drag_origin: None,
        });
    }

    pub(crate) fn dismiss_fullscreen(&mut self, window: &mut Window, cx: &mut gpui::App) -> bool {
        let Some(fs) = self.fullscreen.take() else {
            return false;
        };
        self.fullscreen_painted = false;
        if fs.focus.is_focused(window) || window.focused(cx).is_none() {
            window.focus(&self.editor_focus, cx);
        }
        true
    }

    fn ensure_observer(
        &mut self,
        editor_view: &Entity<EditorView>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.observer.is_some() {
            return;
        }
        let sub = cx.observe_in(editor_view, window, |state, editor_view, window, cx| {
            state.schedule_reconcile(editor_view, window, cx);
        });
        self.observer = Some(sub);
    }

    fn schedule_reconcile(
        &mut self,
        editor_view: Entity<EditorView>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.fullscreen.is_none() {
            return;
        }
        if self.reconcile_fullscreen_doc(&editor_view, window, cx) {
            editor_view.update(cx, |_, cx| cx.notify());
            return;
        }
        if self.reconcile_scheduled {
            return;
        }
        self.reconcile_scheduled = true;
        self.fullscreen_painted = false;
        let state = cx.entity();
        window.on_next_frame(move |window, _cx| {
            // Let this frame paint `render_block` (setting `fullscreen_painted = true`
            // if the row is still in the virtualized viewport), then verify on the
            // following tick that the fullscreen row was actually rendered.
            window.on_next_frame(move |window, cx| {
                let dismissed = state.update(cx, |state, cx| {
                    state.reconcile_scheduled = false;
                    if state.fullscreen.is_some() && !state.fullscreen_painted {
                        state.dismiss_fullscreen(window, cx)
                    } else {
                        false
                    }
                });
                if dismissed {
                    editor_view.update(cx, |_, cx| cx.notify());
                }
            });
        });
    }

    fn reconcile_fullscreen_doc(
        &mut self,
        editor_view: &Entity<EditorView>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> bool {
        let Some(block) = self.fullscreen.as_ref().map(|fs| fs.block) else {
            return false;
        };
        let valid = {
            let view = editor_view.read(cx);
            let doc = view.editor().document();
            let is_diagram = doc.block_type(block).ok().as_deref() == Some(BLOCK_TYPE);
            let not_editing = !matches!(
                view.editor().selection(),
                Some(lotype_core::Selection::Text { anchor, head })
                    if anchor.block == block || head.block == block
            );
            is_diagram
                && not_editing
                && doc
                    .plain_text(block)
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .is_some_and(|s| !s.is_empty() && validate_with(&s, &self.options).is_ok())
        };
        if !valid {
            return self.dismiss_fullscreen(window, cx);
        }
        false
    }
}

pub(crate) struct FullscreenProps {
    pub(crate) block: BlockId,
    pub(crate) title: String,
    pub(crate) preview: RenderedPreview,
    pub(crate) zoom_pct: u16,
    pub(crate) pan: Point<f32>,
    pub(crate) dragging: bool,
    pub(crate) focus: FocusHandle,
}

/// Renders the full-viewport Mermaid viewer overlay with drag-to-pan and wheel zoom.
pub(crate) fn render_fullscreen_modal(
    editor_view: Entity<EditorView>,
    props: FullscreenProps,
    window: &Window,
    cx: &gpui::Context<DiagramState>,
) -> AnyElement {
    let theme = cx.theme();
    let bg = theme.background;
    let fg = theme.foreground;
    let border = theme.border;
    let muted_bg = theme.muted;
    let viewport = window.viewport_size();
    let block = props.block;
    let zoom_pct = props.zoom_pct;
    let zoom = f32::from(zoom_pct) / 100.0;

    let state_backdrop = cx.entity();
    let editor_backdrop = editor_view.clone();
    let state_close = cx.entity();
    let editor_close = editor_view.clone();
    let state_key = cx.entity();
    let editor_key = editor_view.clone();
    let state_move = cx.entity();
    let editor_move = editor_view.clone();
    let state_up = cx.entity();
    let editor_up = editor_view.clone();
    let state_up_out = cx.entity();
    let editor_up_out = editor_view.clone();

    let close_button = Button::new(elem_id("diagram-fullscreen-close", block))
        .ghost()
        .xsmall()
        .icon(Icon::default().data(include_bytes!("../assets/icons/x.svg")))
        .tooltip("Exit fullscreen (Esc)")
        .tooltip_show_delay(Duration::from_millis(250))
        .accessibility_label("Exit fullscreen")
        .debug_selector(|| "diagram-fullscreen-close".to_owned())
        .on_click(move |_: &ClickEvent, window, cx| {
            close_fullscreen(&state_close, &editor_close, window, cx);
        });

    let header = h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .gap_2()
        .px_4()
        .py_2p5()
        .border_b_1()
        .border_color(border)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child(props.title),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(render_zoom_controls(
                    block,
                    zoom_pct,
                    editor_view.clone(),
                    cx,
                ))
                .child(close_button),
        );

    let state_drag_start = cx.entity();
    let editor_drag_start = editor_view.clone();
    let state_wheel = cx.entity();
    let editor_wheel = editor_view;
    let display_w = (props.preview.width * zoom).max(1.0);
    let display_h = (props.preview.height * zoom).max(1.0);

    let canvas = div()
        .id(elem_id("diagram-fullscreen-canvas", block))
        .flex_1()
        .w_full()
        .min_h_0()
        .overflow_hidden()
        .bg(muted_bg.opacity(0.25))
        .flex()
        .items_center()
        .justify_center()
        .cursor(if props.dragging {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        })
        .debug_selector(|| "diagram-fullscreen-canvas".to_owned())
        .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if event.click_count >= 2 {
                state_drag_start.update(cx, |state, cx| {
                    state.reset_view(block);
                    cx.notify();
                });
            } else {
                state_drag_start.update(cx, |state, cx| {
                    state.begin_pan(event.position);
                    cx.notify();
                });
            }
            editor_drag_start.update(cx, |_, cx| cx.notify());
        })
        .on_scroll(move |event: &ScrollEvent, _, cx| {
            cx.stop_propagation();
            let dy = f32::from(event.delta.pixel_delta(px(24.0)).y);
            if dy.abs() < f32::EPSILON {
                return;
            }
            state_wheel.update(cx, |state, cx| {
                state.wheel_zoom(block, dy);
                cx.notify();
            });
            editor_wheel.update(cx, |_, cx| cx.notify());
        })
        .child(
            div()
                .relative()
                .left(px(props.pan.x))
                .top(px(props.pan.y))
                .flex_none()
                .debug_selector(|| "diagram-fullscreen-surface".to_owned())
                .child(
                    img(props.preview.image)
                        .flex_none()
                        .w(px(display_w))
                        .h(px(display_h)),
                ),
        );

    let modal = v_flex()
        .size_full()
        .rounded_lg()
        .border_1()
        .border_color(border)
        .bg(bg)
        .shadow_lg()
        .overflow_hidden()
        .debug_selector(|| "diagram-fullscreen-modal".to_owned())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(canvas);

    let overlay = div()
        .id(elem_id("diagram-fullscreen-overlay", block))
        .track_focus(&props.focus)
        .w(viewport.width)
        .h(viewport.height)
        .p_6()
        .bg(black().opacity(0.55))
        .occlude()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            close_fullscreen(&state_backdrop, &editor_backdrop, window, cx);
        })
        .on_mouse_move(move |event: &MouseMoveEvent, _, cx| {
            let moved = state_move.update(cx, |state, cx| {
                if state.update_pan(event.position) {
                    cx.notify();
                    true
                } else {
                    false
                }
            });
            if moved {
                cx.stop_propagation();
                editor_move.update(cx, |_, cx| cx.notify());
            }
        })
        .on_mouse_up(MouseButton::Left, move |_: &MouseUpEvent, _, cx| {
            let ended = state_up.update(cx, |state, cx| {
                if state.end_pan() {
                    cx.notify();
                    true
                } else {
                    false
                }
            });
            if ended {
                cx.stop_propagation();
                editor_up.update(cx, |_, cx| cx.notify());
            }
        })
        .on_mouse_up_out(MouseButton::Left, move |_: &MouseUpEvent, _, cx| {
            let ended = state_up_out.update(cx, |state, cx| {
                if state.end_pan() {
                    cx.notify();
                    true
                } else {
                    false
                }
            });
            if ended {
                editor_up_out.update(cx, |_, cx| cx.notify());
            }
        })
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_key_down(
            move |event: &KeyDownEvent, window, cx| match event.keystroke.key.as_str() {
                "escape" => {
                    cx.stop_propagation();
                    close_fullscreen(&state_key, &editor_key, window, cx);
                }
                "+" | "=" => {
                    cx.stop_propagation();
                    state_key.update(cx, |state, cx| {
                        state.step_zoom(block, 1);
                        cx.notify();
                    });
                    editor_key.update(cx, |_, cx| cx.notify());
                }
                "-" => {
                    cx.stop_propagation();
                    state_key.update(cx, |state, cx| {
                        state.step_zoom(block, -1);
                        cx.notify();
                    });
                    editor_key.update(cx, |_, cx| cx.notify());
                }
                "0" => {
                    cx.stop_propagation();
                    state_key.update(cx, |state, cx| {
                        state.reset_view(block);
                        cx.notify();
                    });
                    editor_key.update(cx, |_, cx| cx.notify());
                }
                _ => {}
            },
        )
        .child(modal);

    let placed = anchored()
        .anchor(Anchor::TopLeft)
        .position(point(px(0.), px(0.)))
        .child(overlay);
    deferred(placed).with_priority(2).into_any_element()
}

fn close_fullscreen(
    state: &Entity<DiagramState>,
    editor_view: &Entity<EditorView>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    state.update(cx, |state, cx| {
        state.dismiss_fullscreen(window, cx);
        cx.notify();
    });
    editor_view.update(cx, |_, cx| cx.notify());
}

fn render_zoom_controls(
    block: BlockId,
    zoom_pct: u16,
    editor_view: Entity<EditorView>,
    cx: &gpui::Context<DiagramState>,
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
                .icon(Icon::default().data(include_bytes!("../assets/icons/minus.svg")))
                .tooltip("Zoom out (-)")
                .tooltip_show_delay(Duration::from_millis(250))
                .accessibility_label("Zoom out")
                .disabled(zoom_pct <= MIN_ZOOM_PCT)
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
                .tooltip("Reset view (0)")
                .tooltip_show_delay(Duration::from_millis(250))
                .debug_selector(|| "diagram-zoom-reset".to_owned())
                .on_click(move |_: &ClickEvent, _, cx| {
                    state_reset.update(cx, |state, cx| {
                        state.reset_view(block);
                        cx.notify();
                    });
                    ed_reset.update(cx, |_, cx| cx.notify());
                }),
        )
        .child(
            Button::new(elem_id("diagram-zoom-in", block))
                .ghost()
                .xsmall()
                .icon(Icon::default().data(include_bytes!("../assets/icons/plus.svg")))
                .tooltip("Zoom in (+)")
                .tooltip_show_delay(Duration::from_millis(250))
                .accessibility_label("Zoom in")
                .disabled(zoom_pct >= MAX_ZOOM_PCT)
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
