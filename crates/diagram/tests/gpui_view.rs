#![cfg(feature = "test-support")]

use gpui::{
    ClipboardItem, Focusable as _, Modifiers, MouseButton, ScrollDelta, ScrollEvent,
    TestAppContext, point, px,
};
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

#[gpui::test]
fn zoom_controls_live_in_fullscreen_while_inline_bar_shows_fullscreen_and_copy(
    cx: &mut TestAppContext,
) {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema);
    let ids = doc
        .insert_markdown(None, 0, "Above\n\n```mermaid\nflowchart LR\n  A --> B\n```")
        .unwrap();
    let mut editor = Editor::new(doc);
    editor
        .set_selection(Some(Selection::caret(Pos::new(ids[0], 0))))
        .unwrap();

    let mut ed = EditorTestContext::with_view(cx, |cx| {
        let view = EditorView::new(editor, cx);
        lotype_diagram::install(view, cx)
    });

    // Inline preview bar shows only Fullscreen and Copy; no inline zoom controls.
    assert!(ed.cx.debug_bounds("diagram-fullscreen").is_some());
    assert!(ed.cx.debug_bounds("diagram-copy").is_some());
    assert!(ed.cx.debug_bounds("diagram-zoom-in").is_none());
    assert!(ed.cx.debug_bounds("diagram-zoom-out").is_none());
    assert!(ed.cx.debug_bounds("diagram-fullscreen-modal").is_none());

    // Clicking Fullscreen opens the fullscreen viewer with zoom controls and close button
    // (and no duplicate copy button inside the fullscreen modal).
    let fs_btn = ed.cx.debug_bounds("diagram-fullscreen").unwrap().center();
    ed.cx.simulate_click(fs_btn, Modifiers::none());
    ed.settle();
    let modal_bounds = ed.cx.debug_bounds("diagram-fullscreen-modal").unwrap();
    assert!(ed.cx.debug_bounds("diagram-zoom-in").is_some());
    assert!(ed.cx.debug_bounds("diagram-zoom-out").is_some());
    assert!(ed.cx.debug_bounds("diagram-zoom-reset").is_some());
    assert!(ed.cx.debug_bounds("diagram-fullscreen-close").is_some());
    if let Some(copy_bounds) = ed.cx.debug_bounds("diagram-copy") {
        // Any remaining diagram-copy selector belongs to the inline block underneath,
        // not the fullscreen header bar.
        assert_ne!(
            copy_bounds.top(),
            ed.cx
                .debug_bounds("diagram-fullscreen-close")
                .unwrap()
                .top()
        );
    }
    assert!(modal_bounds.size.width > px(0.));

    // Exercise zoom in, wheel zoom, drag-to-pan, and reset inside fullscreen.
    let initial_surface = ed.cx.debug_bounds("diagram-fullscreen-surface").unwrap();
    let canvas_center = ed
        .cx
        .debug_bounds("diagram-fullscreen-canvas")
        .unwrap()
        .center();

    // Mouse wheel up zooms the diagram larger.
    ed.cx.simulate_event(ScrollEvent {
        position: canvas_center,
        delta: ScrollDelta::Pixels(point(px(0.), px(120.))),
        ..Default::default()
    });
    ed.settle();
    let zoomed_surface = ed.cx.debug_bounds("diagram-fullscreen-surface").unwrap();
    assert!(zoomed_surface.size.width > initial_surface.size.width);

    // Dragging on the fullscreen canvas pans the diagram surface.
    let drag_end = point(canvas_center.x + px(48.), canvas_center.y + px(32.));
    ed.cx
        .simulate_mouse_down(canvas_center, MouseButton::Left, Modifiers::none());
    ed.cx
        .simulate_mouse_move(drag_end, Some(MouseButton::Left), Modifiers::none());
    ed.cx
        .simulate_mouse_up(drag_end, MouseButton::Left, Modifiers::none());
    ed.settle();
    let panned_surface = ed.cx.debug_bounds("diagram-fullscreen-surface").unwrap();
    assert!(panned_surface.origin.x > zoomed_surface.origin.x);
    assert!(panned_surface.origin.y > zoomed_surface.origin.y);

    // Reset restores both 100% zoom and centered pan position.
    let zoom_reset = ed.cx.debug_bounds("diagram-zoom-reset").unwrap().center();
    ed.cx.simulate_click(zoom_reset, Modifiers::none());
    ed.settle();
    let reset_surface = ed.cx.debug_bounds("diagram-fullscreen-surface").unwrap();
    assert_eq!(reset_surface.size.width, initial_surface.size.width);
    assert_eq!(reset_surface.origin, initial_surface.origin);

    // Pressing Escape exits fullscreen cleanly.
    ed.keys("escape");
    assert!(ed.cx.debug_bounds("diagram-fullscreen-modal").is_none());
    assert!(ed.cx.debug_bounds("diagram-zoom-in").is_none());
}

#[gpui::test]
fn done_then_copy_and_paste_duplicates_diagram_and_remote_invalid_edit_restores_focus_from_fullscreen(
    cx: &mut TestAppContext,
) {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema.clone());
    let ids = doc
        .insert_markdown(None, 0, "Intro\n\n```mermaid\nflowchart LR\n  A --> B\n```")
        .unwrap();
    let diagram_id = ids[1];
    let mut editor = Editor::new(doc);
    // Start inside the diagram (edit mode), then click Done -> Selection::Blocks([diagram_id]).
    editor
        .set_selection(Some(Selection::caret(Pos::new(diagram_id, 0))))
        .unwrap();

    let mut ed = EditorTestContext::with_view(cx, |cx| {
        let view = EditorView::new(editor, cx);
        lotype_diagram::install(view, cx)
    });

    let done = ed.cx.debug_bounds("diagram-done").unwrap().center();
    ed.cx.simulate_click(done, Modifiers::none());
    ed.settle();

    // Copy and Cmd+V while Selection::Blocks is active must insert a duplicate diagram below.
    let copy_btn = ed.cx.debug_bounds("diagram-copy").unwrap().center();
    ed.cx.simulate_click(copy_btn, Modifiers::none());
    ed.settle();
    ed.keys("cmd-v");
    let pasted_diagram = ed.editor(|editor| {
        let top = editor.document().children(None).unwrap();
        assert_eq!(top.len(), 3);
        top[2]
    });

    // Open fullscreen on the last painted diagram (`pasted_diagram`), then simulate a remote
    // peer breaking its syntax: fullscreen must dismiss and restore focus to EditorView.
    let fs_btn = ed.cx.debug_bounds("diagram-fullscreen").unwrap().center();
    ed.cx.simulate_click(fs_btn, Modifiers::none());
    ed.settle();
    assert!(ed.cx.debug_bounds("diagram-fullscreen-modal").is_some());

    ed.view.update(ed.cx, |view, cx| {
        view.update_editor(cx, |editor| {
            let mut peer = Document::new(schema.clone());
            peer.import(&editor.document().export_snapshot().unwrap())
                .unwrap();
            let len = peer.text_len(pasted_diagram).unwrap();
            peer.insert_text(pasted_diagram, len, " -->").unwrap();
            let update = peer.export_updates(&editor.document().version()).unwrap();
            editor.import(&update).unwrap();
        });
    });
    ed.settle();

    assert!(ed.cx.debug_bounds("diagram-fullscreen-modal").is_none());
    let editor_focused = {
        let focus = ed.view.read_with(ed.cx, |view, cx| view.focus_handle(cx));
        ed.cx.update(|window, _| focus.is_focused(window))
    };
    assert!(
        editor_focused,
        "EditorView must regain focus when fullscreen dismisses on invalid syntax"
    );

    // Open fullscreen on the remaining valid diagram (`diagram_id`), then simulate a remote
    // peer deleting that block outright (so its `render_block` never runs again): the observer
    // must still dismiss fullscreen and restore focus to EditorView.
    let fs_btn = ed.cx.debug_bounds("diagram-fullscreen").unwrap().center();
    ed.cx.simulate_click(fs_btn, Modifiers::none());
    ed.settle();
    assert!(ed.cx.debug_bounds("diagram-fullscreen-modal").is_some());

    ed.view.update(ed.cx, |view, cx| {
        view.update_editor(cx, |editor| {
            let mut peer = Document::new(schema);
            peer.import(&editor.document().export_snapshot().unwrap())
                .unwrap();
            peer.remove_block(diagram_id).unwrap();
            let update = peer.export_updates(&editor.document().version()).unwrap();
            editor.import(&update).unwrap();
        });
    });
    ed.settle();

    assert!(ed.cx.debug_bounds("diagram-fullscreen-modal").is_none());
    let editor_focused_after_delete = {
        let focus = ed.view.read_with(ed.cx, |view, cx| view.focus_handle(cx));
        ed.cx.update(|window, _| focus.is_focused(window))
    };
    assert!(
        editor_focused_after_delete,
        "EditorView must regain focus when fullscreen block is deleted remotely"
    );
}
