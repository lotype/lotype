//! Links: a field for the address of the selected text, opened from the
//! formatting toolbar, and a toolbar under the link the caret is in, to
//! edit, remove or open it. The field takes the focus while it is open; the
//! editor keeps its selection meanwhile, following any peer's edits.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, KeyDownEvent, MouseButton,
    Subscription, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme, Sizable, ThemeStyled, h_flex};
use lotype_core::mark::LINK;
use lotype_core::{Pos, Selection, Value};

use super::EditorView;
use super::popup::{Placement, popup};

/// The links' state between frames.
#[derive(Default)]
pub(crate) struct Links {
    /// The field for an address, while it is open.
    field: Option<LinkField>,
    /// The start of the text the field or the toolbar goes under.
    pub(super) place: Placement,
}

/// An open address field, its focus scope, and its event subscriptions.
struct LinkField {
    input: Entity<InputState>,
    focus: FocusHandle,
    /// Whether the selection already carried a link when the field opened.
    has_link: bool,
    _watches: [Subscription; 2],
}

/// A solid accent button for confirming link edits.
fn accent_button(id: &'static str, label: &'static str, cx: &App) -> Button {
    let accent = cx.theme().blue;
    let style = ButtonCustomVariant::new(cx)
        .color(accent)
        .foreground(cx.theme().background)
        .hover(accent.opacity(0.9))
        .active(accent.opacity(0.8));
    Button::new(id)
        .small()
        .tab_stop(false)
        .custom(style)
        .bg(accent)
        .cursor_pointer()
        .label(label)
}

/// A soft danger button for destructive link actions.
fn danger_button(id: &'static str, label: &'static str, cx: &App) -> Button {
    let danger = cx.theme().danger;
    let style = ButtonCustomVariant::new(cx)
        .color(danger.opacity(0.12))
        .foreground(danger)
        .hover(danger.opacity(0.22))
        .active(danger.opacity(0.32));
    Button::new(id)
        .small()
        .tab_stop(false)
        .custom(style)
        .bg(danger.opacity(0.12))
        .cursor_pointer()
        .label(label)
}

/// Whether opening `url` stays on the web or in mail: a peer's link must not
/// launch whatever other application a scheme names.
fn opens_safely(url: &str) -> bool {
    if url
        .chars()
        .any(|c| c.is_ascii_control() || c.is_ascii_whitespace())
    {
        return false;
    }
    if super::media::web_address(url) {
        return true;
    }
    url::Url::parse(url)
        .is_ok_and(|parsed| parsed.scheme() == "mailto" && !parsed.path().is_empty())
}

impl EditorView {
    /// The link at the caret: where it starts and ends, and its address.
    fn link_at_caret(&self) -> Option<(Pos, Pos, String)> {
        let Some(Selection::Text { anchor, head }) = self.editor.selection() else {
            return None;
        };
        if anchor != head {
            return None;
        }
        let mut runs: Vec<(usize, usize, String)> = Vec::new();
        let mut at = 0;
        for span in self.editor.document().spans(head.block).ok()? {
            let end = at + span.text.len();
            if let Some(Value::Str(url)) = span.marks.get(LINK) {
                match runs.last_mut() {
                    Some(run) if run.1 == at && run.2 == *url => run.1 = end,
                    _ => runs.push((at, end, url.clone())),
                }
            }
            at = end;
        }
        let around =
            |(start, end, _): &(usize, usize, String)| *start <= head.offset && head.offset <= *end;
        let (start, end, url) = runs.into_iter().find(around)?;
        Some((Pos::new(head.block, start), Pos::new(head.block, end), url))
    }

    /// Opens the field for the address of the selected text, holding `url`.
    pub(super) fn open_link_field(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai.session.is_some() {
            return;
        }
        let input = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder("https://");
            input.default_value(url.to_owned())
        });
        let events = cx.subscribe_in(&input, window, |view, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let url = input.read(cx).value().trim().to_owned();
                view.close_link_field(Some(url), window, cx);
                window.focus(&view.focus, cx);
            }
        });
        let focus = cx.focus_handle();
        // The focus left the field and its actions. A window that is no longer
        // active gives the field its focus back later.
        let blur = cx.on_focus_out(&focus, window, |view, _, window, cx| {
            if window.is_window_active() {
                view.close_link_field(None, window, cx);
            }
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        self.links.field = Some(LinkField {
            input,
            focus,
            has_link: !url.is_empty(),
            _watches: [events, blur],
        });
        cx.notify();
    }

    /// Closes the field, linking the selected text to `url` where given, or
    /// unlinking it for an empty one.
    fn close_link_field(
        &mut self,
        url: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.links.field.take().is_none() {
            return;
        }
        // The text may be gone, deleted by a peer: a link set on a caret
        // would go on what is typed next.
        let ranged = matches!(
            self.editor.selection(),
            Some(Selection::Text { anchor, head }) if anchor != head
        );
        if let Some(url) = url.filter(|_| ranged && self.ai.session.is_none()) {
            let value = (!url.is_empty()).then_some(Value::Str(url));
            self.editor.set_mark(LINK, value).ok();
        }
        self.selection_changed(window, cx);
    }

    /// Notes where the field or the link toolbar goes, at the start of a frame.
    pub(super) fn place_links(&mut self) {
        self.links.place.update(self.links_target());
    }

    /// The start of the text the field or the link toolbar goes under, as
    /// last laid out.
    pub(super) fn links_target(&self) -> Option<gpui::Bounds<gpui::Pixels>> {
        let start = match (&self.links.field, self.editor.selection()) {
            (Some(_), Some(Selection::Text { anchor, head })) => {
                let ordered = self.editor.document().ordered(*anchor, *head).ok();
                ordered.map(|(from, _)| from)
            }
            (Some(_), _) => None,
            (None, _) => self.link_at_caret().map(|(from, ..)| from),
        };
        start.and_then(|start| self.caret_bounds(start))
    }

    /// The field for an address, while it is open.
    pub(super) fn link_field(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let field = self.links.field.as_ref()?;
        let input = field.input.clone();
        let focus = field.focus.clone();
        let has_link = field.has_link;
        let at = self.links.place.get(window)?;
        let escape = cx.listener(|view: &mut Self, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                cx.stop_propagation();
                view.close_link_field(None, window, cx);
                window.focus(&view.focus, cx);
            }
        });
        let save = cx.listener(|view: &mut Self, _: &ClickEvent, window, cx| {
            let Some(field) = &view.links.field else {
                return;
            };
            let url = field.input.read(cx).value().trim().to_owned();
            view.close_link_field(Some(url), window, cx);
            window.focus(&view.focus, cx);
        });
        let remove = has_link.then(|| {
            let click = cx.listener(|view: &mut Self, _: &ClickEvent, window, cx| {
                view.close_link_field(Some(String::new()), window, cx);
                window.focus(&view.focus, cx);
            });
            div()
                .debug_selector(|| "link-remove".to_owned())
                .child(danger_button("link-field-remove", "Remove", cx).on_click(click))
        });
        let save_button = accent_button("link-save", "Save", cx).on_click(save);
        let width = if has_link { px(400.) } else { px(350.) };
        let field = h_flex()
            .popover_style(cx)
            .occlude()
            .p_1()
            .gap_1()
            .items_center()
            .w(width)
            .track_focus(&focus)
            .debug_selector(|| "link-field".to_owned())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(escape)
            .child(div().flex_1().min_w_0().child(Input::new(&input).small()))
            .child(
                div()
                    .debug_selector(|| "link-save".to_owned())
                    .child(save_button),
            )
            .children(remove);
        Some(popup(at, false, field))
    }

    /// The toolbar under the link the caret is in.
    pub(super) fn link_toolbar(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let busy = self.links.field.is_some()
            || self.dragging
            || self.composition.is_some()
            || self.slash_matches().is_some();
        if busy || !self.focus.is_focused(window) {
            return None;
        }
        let (_, _, url) = self.link_at_caret()?;
        let at = self.links.place.get(window)?;
        // The link as it is when clicked: a peer may have moved it since.
        let edit = cx.listener(|view: &mut Self, _: &ClickEvent, window, cx| {
            let Some((from, to, url)) = view.link_at_caret() else {
                return;
            };
            let link = Selection::Text {
                anchor: from,
                head: to,
            };
            if view.editor.set_selection(Some(link)).is_ok() {
                view.open_link_field(&url, window, cx);
            }
        });
        let remove = cx.listener(|view: &mut Self, _: &ClickEvent, window, cx| {
            if view.ai.session.is_some() {
                return;
            }
            let Some((from, to, _)) = view.link_at_caret() else {
                return;
            };
            let caret = view.editor.selection().cloned();
            let link = Selection::Text {
                anchor: from,
                head: to,
            };
            if view.editor.set_selection(Some(link)).is_ok() {
                view.editor.set_mark(LINK, None).ok();
                view.editor.set_selection(caret).ok();
            }
            view.selection_changed(window, cx);
        });
        let button = |id: &'static str, label: &'static str| {
            Button::new(id)
                .ghost()
                .small()
                .tab_stop(false)
                .cursor_pointer()
                .label(label)
        };
        let shown: String = match url.char_indices().nth(40) {
            Some((cut, _)) => format!("{}…", &url[..cut]),
            None => url.clone(),
        };
        let open = opens_safely(&url).then(|| {
            let open = move |_: &ClickEvent, _: &mut Window, cx: &mut gpui::App| cx.open_url(&url);
            div()
                .debug_selector(|| "link-open".to_owned())
                .child(button("link-open", "Open").on_click(open))
        });
        let bar = h_flex()
            .popover_style(cx)
            .occlude()
            .p_1()
            .gap_1()
            .items_center()
            .debug_selector(|| "link-toolbar".to_owned())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().px_2().text_color(cx.theme().link).child(shown))
            .children(open)
            .child(
                div()
                    .debug_selector(|| "link-edit".to_owned())
                    .child(button("link-edit", "Edit").on_click(edit)),
            )
            .child(
                div()
                    .debug_selector(|| "link-remove".to_owned())
                    .child(danger_button("link-remove", "Remove", cx).on_click(remove)),
            );
        Some(popup(at, false, bar))
    }
}

#[cfg(test)]
mod tests {
    use super::opens_safely;

    #[test]
    fn only_web_and_mail_addresses_open() {
        assert!(opens_safely("https://lotype.dev"));
        assert!(opens_safely("http://example.com/path?a=1"));
        assert!(opens_safely("MAILTO:ann@example.com"));
        assert!(opens_safely("mailto:ann@example.com?subject=hi"));
        assert!(!opens_safely("javascript:alert(1)"));
        assert!(!opens_safely("file:///etc/passwd"));
        assert!(!opens_safely("ssh://host"));
        assert!(!opens_safely("https:///etc/passwd"));
        assert!(!opens_safely("https://\\evil.com"));
        assert!(!opens_safely("https://"));
        assert!(!opens_safely("http://example.com\nfoo"));
        assert!(!opens_safely("http://example.com foo"));
        assert!(!opens_safely("mailto:"));
        assert!(!opens_safely("mailto:\nann@example.com"));
    }
}
