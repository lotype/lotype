//! A window with an editor in it, for tests of views built on this crate.

pub mod compare;
pub mod visual;

use std::ops::Range;

use gpui::{Context, Entity, EntityInputHandler, Focusable, TestAppContext, VisualTestContext};
use lotype_core::Editor;
use lotype_core::test_support::{BlockNode, assert_editor};

use crate::EditorView;

pub use crate::editor::PeerHighlight;
pub use compare::{
    CompareConfig, CompareReport, SAVE_VISUALS_ENV, UPDATE_VISUALS_ENV, assert_visual,
    check_visual, compare_images,
};
pub use visual::{
    RUN_VISUALS_ENV, VisualCase, VisualConfig, VisualHarness, VisualTheme, run_visual_suite,
};

/// An editor view in a test window, with keys, typing and IME to drive it.
pub struct EditorTestContext<'a> {
    /// The view.
    pub view: Entity<EditorView>,
    /// The window's test context, for the mouse and anything else.
    pub cx: &'a mut VisualTestContext,
}

impl<'a> EditorTestContext<'a> {
    /// Opens a window on an editor of `blocks`, built as
    /// [`lotype_core::test_support::editor`] builds them, focuses it and
    /// draws it.
    pub fn new(cx: &'a mut TestAppContext, blocks: Vec<BlockNode>) -> Self {
        let editor = lotype_core::test_support::editor(blocks);
        Self::with_view(cx, |cx| EditorView::new(editor, cx))
    }

    /// Opens a window on the view `build` makes, focuses it and draws it.
    pub fn with_view(
        cx: &'a mut TestAppContext,
        build: impl FnOnce(&mut Context<EditorView>) -> EditorView,
    ) -> Self {
        let (view, cx) = cx.add_window_view(|_, cx| build(cx));
        view.update_in(cx, |view, window, cx| {
            view.focus_handle(cx).focus(window, cx)
        });
        cx.run_until_parked();
        Self { view, cx }
    }

    /// Lets the window draw until nothing asks for another frame, as the
    /// frames a scroll or a menu waits for. Keys and typing settle by themselves.
    pub fn settle(&mut self) {
        // Bounded: a frame that always asks for another would hang the test.
        for _ in 0..8 {
            self.cx.run_until_parked();
            if self.cx.update(|window, cx| window.simulate_next_frame(cx)) == 0 {
                return;
            }
        }
        panic!("the editor keeps asking for frames");
    }

    /// Reads the editor.
    pub fn editor<R>(&mut self, read: impl FnOnce(&Editor) -> R) -> R {
        self.view.update(self.cx, |view, _| read(view.editor()))
    }

    /// Checks the document and selection, written with the markers of
    /// [`lotype_core::test_support`].
    pub fn assert(&mut self, expected: Vec<BlockNode>) {
        self.editor(|editor| assert_editor(editor, expected));
    }

    /// Types text, one key per character, as the system would deliver it.
    pub fn type_text(&mut self, text: &str) {
        self.cx.simulate_input(text);
        self.settle();
    }

    /// Presses keys, written as GPUI writes them: `cmd-b enter`.
    pub fn keys(&mut self, keystrokes: &str) {
        self.cx.simulate_keystrokes(keystrokes);
        self.settle();
    }

    /// Composes text as an IME does, with `selected` the part of it the IME
    /// selects, in UTF-16 code units.
    pub fn ime_compose(&mut self, text: &str, selected: Option<Range<usize>>) {
        self.view.update_in(self.cx, |view, window, cx| {
            view.replace_and_mark_text_in_range(None, text, selected, window, cx);
        });
        self.cx.run_until_parked();
    }

    /// Commits the composed text as an IME does, replacing it with `text`.
    pub fn ime_commit(&mut self, text: &str) {
        self.view.update_in(self.cx, |view, window, cx| {
            view.replace_text_in_range(None, text, window, cx);
        });
        self.cx.run_until_parked();
    }

    /// The text the system sees and its marked range, in UTF-16.
    pub fn ime_state(&mut self) -> (String, Option<Range<usize>>) {
        self.view.update_in(self.cx, |view, window, cx| {
            let len = view.text_length_utf16(window, cx).unwrap_or(0);
            let text = view.text_for_range(0..len, &mut None, window, cx);
            (text.unwrap_or_default(), view.marked_text_range(window, cx))
        })
    }
}
