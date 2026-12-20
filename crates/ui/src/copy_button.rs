//! Shared copy-to-clipboard button with transient `"Copied"` feedback for
//! custom block views (code, math, diagrams, and application blocks).

use std::time::Duration;

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, Entity, InteractiveElement as _,
    IntoElement as _, SharedString, Task, prelude::FluentBuilder as _,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};

use crate::EditorView;
use crate::icons::{self, icon};

const COPIED_FEEDBACK: Duration = Duration::from_millis(1400);

/// Holds transient `"Copied"` state for a block view's copy buttons.
#[derive(Default)]
pub struct CopyFeedback {
    active: Option<(SharedString, Task<()>)>,
}

impl CopyFeedback {
    /// Returns `true` while the button identified by `key` is showing `"Copied"`.
    pub fn is_copied(&self, key: &SharedString) -> bool {
        self.active
            .as_ref()
            .is_some_and(|(active_key, _)| active_key == key)
    }

    fn mark_copied<T: 'static>(
        key: SharedString,
        editor_view: Entity<EditorView>,
        field: fn(&mut T) -> &mut CopyFeedback,
        state: &mut T,
        cx: &mut Context<T>,
    ) {
        let clear_key = key.clone();
        let reset = cx.spawn(async move |state, cx| {
            cx.background_executor().timer(COPIED_FEEDBACK).await;
            let cleared = state.update(cx, |state, cx| {
                let feedback = field(state);
                if feedback.is_copied(&clear_key) {
                    feedback.active = None;
                    cx.notify();
                    true
                } else {
                    false
                }
            });
            if matches!(cleared, Ok(true)) {
                editor_view.update(cx, |_, cx| cx.notify());
            }
        });
        field(state).active = Some((key, reset));
        cx.notify();
    }
}

/// Configuration for [`copy_button`].
pub struct CopyButton {
    /// Unique element id and feedback tracking key for this copy button.
    pub id: SharedString,
    /// Tooltip and accessibility label shown before clicking (e.g. `"Copy code"`).
    pub tooltip: &'static str,
    /// Debug selector for tests (e.g. `"code-copy"`, `"math-copy"`, `"diagram-copy"`).
    pub debug_id: &'static str,
    /// Editor view notified when the transient `"Copied"` label appears or clears.
    pub editor_view: Entity<EditorView>,
}

/// Renders a standard ghost clipboard button that writes `text()` to the system
/// clipboard on click and displays transient `"Copied"` feedback.
pub fn copy_button<T: 'static>(
    feedback: &CopyFeedback,
    props: CopyButton,
    field: fn(&mut T) -> &mut CopyFeedback,
    text: impl Fn() -> String + 'static,
    cx: &Context<T>,
) -> AnyElement {
    let is_copied = feedback.is_copied(&props.id);
    let tooltip = if is_copied { "Copied" } else { props.tooltip };
    let state_entity = cx.entity();
    let key_for_click = props.id.clone();
    let debug_id = props.debug_id;
    let editor_view = props.editor_view;

    Button::new(props.id)
        .ghost()
        .xsmall()
        .icon(icon(icons::CLIPBOARD))
        .tooltip(tooltip)
        .tooltip_show_delay(Duration::from_millis(250))
        .accessibility_label(tooltip)
        .when(is_copied, |button| button.label("Copied"))
        .debug_selector(move || debug_id.to_owned())
        .on_click(move |_: &ClickEvent, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text()));
            let notify_editor = editor_view.clone();
            let active_key = key_for_click.clone();
            state_entity.update(cx, |state, cx| {
                CopyFeedback::mark_copied(active_key, notify_editor, field, state, cx);
            });
            editor_view.update(cx, |_, cx| cx.notify());
        })
        .into_any_element()
}
