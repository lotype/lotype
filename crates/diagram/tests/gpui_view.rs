#![cfg(feature = "test-support")]

use gpui::{ClipboardItem, Modifiers, TestAppContext};
use lotype_core::{Document, Editor, Pos, Schema, Selection};
use lotype_diagram::{
    BLOCK_TYPE, DiagramBlocks, block_source, extend_schema, format_fenced_mermaid,
};
use lotype_ui::EditorView;
use lotype_ui::test_support::EditorTestContext;

#[gpui::test]
fn diagram_toggles_preview_and_edit_and_preserves_stale_preview_on_error(cx: &mut TestAppContext) {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema);
    let ids = doc
        .insert_markdown(
            None,
            0,
            "Above\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\nBelow",
        )
        .unwrap();
    let diagram_id = ids[1];
    assert_eq!(doc.block_type(diagram_id).unwrap(), BLOCK_TYPE);

    let mut editor = Editor::new(doc);
    editor
        .set_selection(Some(Selection::caret(Pos::new(ids[0], 0))))
        .unwrap();

    let mut ed = EditorTestContext::with_view(cx, |cx| {
        let view = EditorView::new(editor, cx);
        lotype_diagram::install(view, cx)
    });

    assert!(ed.cx.debug_bounds("diagram-block").is_some());
    assert!(ed.cx.debug_bounds("diagram-block-editing").is_none());

    // Clicking the preview opens the live-edit card.
    let preview_center = ed.cx.debug_bounds("diagram-block").unwrap().center();
    ed.cx.simulate_click(preview_center, Modifiers::none());
    ed.settle();
    assert!(ed.cx.debug_bounds("diagram-block-editing").is_some());
    assert!(ed.cx.debug_bounds("diagram-error").is_none());

    // Breaking syntax keeps the last valid preview dimmed alongside the error banner.
    ed.type_text(" -->");
    assert!(ed.cx.debug_bounds("diagram-error").is_some());
    assert!(ed.cx.debug_bounds("diagram-stale-preview").is_some());

    // Clicking Done returns to preview mode.
    let done = ed.cx.debug_bounds("diagram-done").unwrap().center();
    ed.cx.simulate_click(done, Modifiers::none());
    ed.settle();
    assert!(ed.cx.debug_bounds("diagram-block").is_some());
    assert!(ed.cx.debug_bounds("diagram-block-editing").is_none());
}

#[gpui::test]
fn single_copy_button_round_trips_fenced_mermaid_via_paste(cx: &mut TestAppContext) {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema);
    let ids = doc
        .insert_markdown(None, 0, "```mermaid\nflowchart LR\n  Core --> UI\n```\n\n")
        .unwrap();
    let source_id = ids[0];
    let target_para = doc
        .insert_block(None, 1, lotype_core::block::PARAGRAPH)
        .unwrap();

    let mut editor = Editor::new(doc);
    editor
        .set_selection(Some(Selection::caret(Pos::new(target_para, 0))))
        .unwrap();

    let mut ed = EditorTestContext::with_view(cx, |cx| {
        let view = EditorView::new(editor, cx);
        lotype_diagram::install(view, cx)
    });

    // Click the single Copy button on the diagram block.
    let copy_btn = ed.cx.debug_bounds("diagram-copy").unwrap().center();
    ed.cx.simulate_click(copy_btn, Modifiers::none());
    ed.settle();

    let copied = ed
        .cx
        .read_from_clipboard()
        .expect("copy button wrote clipboard");
    assert_eq!(
        copied.text().as_deref(),
        Some("```mermaid\nflowchart LR\n  Core --> UI\n```")
    );
    assert!(copied.metadata().is_none());

    // Paste into the paragraph below: must restore a second Mermaid diagram block.
    ed.keys("cmd-v");
    let diagrams: Vec<_> = ed.editor(|editor| {
        editor
            .document()
            .children(None)
            .unwrap()
            .into_iter()
            .filter(|id| editor.document().block_type(*id).ok().as_deref() == Some(BLOCK_TYPE))
            .collect()
    });
    assert_eq!(diagrams.len(), 2);
    assert_eq!(diagrams[0], source_id);
    assert_eq!(
        ed.editor(|editor| block_source(editor.document(), diagrams[1])),
        Some("flowchart LR\n  Core --> UI".to_owned())
    );
}

#[gpui::test]
fn external_fenced_mermaid_pastes_as_diagram_except_inside_code(cx: &mut TestAppContext) {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema);
    let para = doc
        .insert_block(None, 0, lotype_core::block::PARAGRAPH)
        .unwrap();
    let mut editor = Editor::new(doc);
    editor
        .set_selection(Some(Selection::caret(Pos::new(para, 0))))
        .unwrap();

    let mut ed = EditorTestContext::with_view(cx, |cx| {
        let view = EditorView::new(editor, cx);
        lotype_diagram::install(view, cx)
    });

    let external = format_fenced_mermaid("sequenceDiagram\n  A->>B: hi");
    ed.cx
        .write_to_clipboard(ClipboardItem::new_string(external.clone()));
    ed.keys("cmd-v");

    let diagram_id = ed.editor(|editor| {
        let top = editor.document().children(None).unwrap();
        assert_eq!(editor.document().block_type(top[0]).unwrap(), BLOCK_TYPE);
        assert_eq!(
            block_source(editor.document(), top[0]).as_deref(),
            Some("sequenceDiagram\n  A->>B: hi")
        );
        top[0]
    });

    // When editing inside the diagram block, pasting inserts literal text instead of nesting.
    ed.view.update(ed.cx, |view, cx| {
        view.update_editor(cx, |editor| {
            let end = editor.document().text_len(diagram_id).unwrap();
            editor
                .set_selection(Some(Selection::caret(Pos::new(diagram_id, end))))
                .unwrap();
        });
    });
    ed.settle();
    ed.cx
        .write_to_clipboard(ClipboardItem::new_string("\n  B-->>A: ok".into()));
    ed.keys("cmd-v");
    assert_eq!(
        ed.editor(|editor| block_source(editor.document(), diagram_id))
            .as_deref(),
        Some("sequenceDiagram\n  A->>B: hi\n  B-->>A: ok")
    );
}

#[gpui::test]
fn slash_icon_registers_default_and_supports_custom_overrides(cx: &mut TestAppContext) {
    let custom_svg: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="8"/></svg>"#;

    let make_editor = || {
        let schema = extend_schema(Schema::builtin());
        let mut doc = Document::new(schema);
        let p = doc
            .insert_block(None, 0, lotype_core::block::PARAGRAPH)
            .unwrap();
        let mut editor = Editor::new(doc);
        editor
            .set_selection(Some(Selection::caret(Pos::new(p, 0))))
            .unwrap();
        editor
    };

    // 1. Default icon is installed automatically without hardcoding in lotype-ui.
    let ed_default = EditorTestContext::with_view(cx, |cx| {
        let view = EditorView::new(make_editor(), cx);
        assert!(view.entry_icon(BLOCK_TYPE).is_none());
        lotype_diagram::install(view, cx)
    });
    let default_icon = ed_default
        .view
        .read_with(ed_default.cx, |view, _| {
            view.entry_icon(BLOCK_TYPE).map(<[u8]>::to_vec)
        })
        .expect("install registers default diagram slash icon");
    assert!(std::str::from_utf8(&default_icon).unwrap().contains("<svg"));

    // 2. App-level override set BEFORE install is preserved by with_default_entry_icon.
    let ed_before = EditorTestContext::with_view(cx, |cx| {
        let view = EditorView::new(make_editor(), cx).with_entry_icon(BLOCK_TYPE, custom_svg);
        lotype_diagram::install(view, cx)
    });
    assert_eq!(
        ed_before
            .view
            .read_with(ed_before.cx, |view, _| view
                .entry_icon(BLOCK_TYPE)
                .map(<[u8]>::to_vec))
            .as_deref(),
        Some(custom_svg)
    );

    // 3. Builder-level override via DiagramBlocks::with_slash_icon overrides the default.
    let ed_builder = EditorTestContext::with_view(cx, |cx| {
        let view = EditorView::new(make_editor(), cx);
        DiagramBlocks::new()
            .with_slash_icon(custom_svg)
            .install(view, cx)
    });
    assert_eq!(
        ed_builder
            .view
            .read_with(ed_builder.cx, |view, _| view
                .entry_icon(BLOCK_TYPE)
                .map(<[u8]>::to_vec))
            .as_deref(),
        Some(custom_svg)
    );

    // 4. Typing `/mermaid` opens the slash menu and inserts a diagram block on Enter.
    let mut ed_slash = ed_builder;
    ed_slash.type_text("/mermaid");
    assert!(ed_slash.cx.debug_bounds("slash-diagram").is_some());
    ed_slash.keys("enter");
    let first = ed_slash.editor(|editor| editor.document().children(None).unwrap()[0]);
    assert_eq!(
        ed_slash.editor(|editor| editor.document().block_type(first).unwrap()),
        BLOCK_TYPE
    );
}
