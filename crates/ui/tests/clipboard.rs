use gpui::{ClipboardItem, TestAppContext};
use lotype_core::{b, blocks, h1, p};
use lotype_ui::test_support::EditorTestContext;

#[gpui::test]
fn copied_text_pastes_back_with_its_blocks_and_marks(cx: &mut TestAppContext) {
    let mut ed = EditorTestContext::new(
        cx,
        blocks![h1!["T<a>itle"], p!["a ", b!["bo<b>ld"]], p!["end"]],
    );
    ed.keys("cmd-c");
    let copied = ed.cx.read_from_clipboard().unwrap();
    assert_eq!(copied.text().as_deref(), Some("# itle\n\na **bo**"));
    ed.keys("cmd-down cmd-v");
    // Markdown does not say that the heading was copied from its middle,
    // so it is pasted as a heading.
    ed.assert(blocks![
        h1!["Title"],
        p!["a ", b!["bold"]],
        p!["end"],
        h1!["itle"],
        p!["a ", b!["bo"], "<a>"]
    ]);
}

#[gpui::test]
fn cut_takes_the_selection_out(cx: &mut TestAppContext) {
    let mut ed = EditorTestContext::new(cx, blocks![p!["a<a>bc<b>d"]]);
    ed.keys("cmd-x");
    ed.assert(blocks![p!["a<a>d"]]);
    ed.keys("cmd-v");
    ed.assert(blocks![p!["abc<a>d"]]);
    // A caret copies nothing and leaves the clipboard as it was.
    ed.keys("cmd-c cmd-x");
    assert_eq!(
        ed.cx.read_from_clipboard().unwrap().text().as_deref(),
        Some("bc")
    );
    ed.assert(blocks![p!["abc<a>d"]]);
}

#[gpui::test]
fn text_from_elsewhere_pastes_as_it_is(cx: &mut TestAppContext) {
    let mut ed = EditorTestContext::new(cx, blocks![p!["<a>"]]);
    ed.cx
        .write_to_clipboard(ClipboardItem::new_string("x **y**".into()));
    ed.keys("cmd-v");
    ed.assert(blocks![p!["x **y**<a>"]]);
    // Other GPUI applications keep metadata of their own with the text.
    let zed = ClipboardItem::new_string_with_metadata(" z".into(), "[{\"len\":2}]".into());
    ed.cx.write_to_clipboard(zed);
    ed.keys("cmd-v");
    ed.assert(blocks![p!["x **y** z<a>"]]);
}

#[gpui::test]
fn markdown_round_trips_without_metadata_and_shift_paste_stays_plain(cx: &mut TestAppContext) {
    let h2 = |text: &str| {
        lotype_core::test_support::block("heading", vec![text.into()]).attr("level", 2)
    };
    let mut ed = EditorTestContext::new(cx, blocks![p!["<a>"]]);
    ed.cx
        .write_to_clipboard(ClipboardItem::new_string("## Heading".into()));
    ed.keys("cmd-v");
    ed.assert(vec![h2("Heading<a>")]);

    // Copy back out and re-paste without Loro metadata (simulating external app round-trip).
    ed.keys("cmd-a cmd-c");
    let raw_md = ed.cx.read_from_clipboard().unwrap().text().unwrap();
    assert_eq!(raw_md, "## Heading");
    ed.cx.write_to_clipboard(ClipboardItem::new_string(raw_md));
    ed.keys("backspace cmd-v");
    ed.assert(vec![h2("Heading<a>")]);

    // Shift-paste inserts raw Markdown literally without rendering blocks.
    let mut plain = EditorTestContext::new(cx, blocks![p!["<a>"]]);
    plain
        .cx
        .write_to_clipboard(ClipboardItem::new_string("## Raw".into()));
    plain.keys("cmd-shift-v");
    plain.assert(blocks![p!["## Raw<a>"]]);
}

#[gpui::test]
fn copy_and_paste_keep_what_markdown_cannot_say(cx: &mut TestAppContext) {
    let red = || lotype_core::test_support::marked("text_color", "red", vec!["red".into()]);
    let underlined = || lotype_core::test_support::marked("underline", true, vec!["u".into()]);
    let mut ed = EditorTestContext::new(
        cx,
        blocks![p!["<a>", red(), " ", underlined(), "<b>"], p!["end"]],
    );
    ed.keys("cmd-c cmd-down cmd-v");
    ed.assert(blocks![
        p![red(), " ", underlined()],
        p!["end", red(), " ", underlined(), "<a>"]
    ]);
}

#[gpui::test]
fn broken_copied_bytes_paste_as_plain_text(cx: &mut TestAppContext) {
    let mut ed = EditorTestContext::new(cx, blocks![p!["<a>"]]);
    for metadata in ["lotype/loro\nzz01", "lotype/loro\n00010203"] {
        let broken = ClipboardItem::new_string_with_metadata("plain".into(), metadata.into());
        ed.cx.write_to_clipboard(broken);
        ed.keys("cmd-v");
    }
    ed.assert(blocks![p!["plainplain<a>"]]);
}
