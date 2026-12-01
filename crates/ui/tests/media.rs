use std::path::PathBuf;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{Modifiers, Task, TestAppContext};
use lotype_core::test_support::{block, editor};
use lotype_core::{BlockKind, Document, Schema, attr, blocks, p};
use lotype_ui::test_support::EditorTestContext;
use lotype_ui::{EditorView, MediaSource};

fn click(editor: &mut EditorTestContext, selector: &'static str) {
    editor.settle();
    let bounds = editor
        .cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} shows"));
    editor.cx.simulate_click(bounds.center(), Modifiers::none());
    editor.settle();
}

#[gpui::test]
fn a_file_from_the_slash_menu_can_be_edited_opened_and_undone(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(cx, blocks![p!["<a>"]]);
    editor.type_text("/file");
    editor.keys("enter");
    let file = editor.editor(|editor| editor.document().blocks()[0]);
    click(&mut editor, "media-edit");
    editor.type_text("https://example.com/report.pdf");
    click(&mut editor, "media-label");
    editor.type_text("Quarterly report");
    click(&mut editor, "media-save");
    let stored = editor.editor(|editor| BlockKind::of(editor.document(), file));
    assert_eq!(
        stored,
        Some(BlockKind::File {
            url: "https://example.com/report.pdf".into(),
            name: "Quarterly report".into(),
        })
    );
    click(&mut editor, "media-open");
    assert_eq!(
        editor.cx.opened_url().as_deref(),
        Some("https://example.com/report.pdf")
    );
    editor.view.update(editor.cx, |view, cx| {
        assert!(view.update_editor(cx, |editor| editor.undo().unwrap()));
    });
    assert!(editor.editor(|editor| matches!(
        BlockKind::of(editor.document(), file),
        Some(BlockKind::File { url, name }) if url.is_empty() && name.is_empty()
    )));
}

#[gpui::test]
fn image_picker_saves_the_hosts_reference_and_cancel_leaves_it_alone(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::with_view(cx, |cx| {
        EditorView::new(editor(blocks![p!["<a>"]]), cx).with_media_importer(|path, _| {
            assert_eq!(path, PathBuf::from("/test/logo.png"));
            Task::ready(Ok("assets:logo".into()))
        })
    });
    editor.type_text("/image");
    editor.keys("enter");
    let image = editor.editor(|editor| editor.document().blocks()[0]);
    click(&mut editor, "media-edit");
    click(&mut editor, "media-browse");
    assert!(editor.cx.did_prompt_for_paths());
    editor.cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && !options.multiple);
        Some(vec![PathBuf::from("/test/logo.png")])
    });
    click(&mut editor, "media-label");
    editor.type_text("Company logo");
    editor.keys("enter");
    let stored = Some(BlockKind::Image {
        url: "assets:logo".into(),
        caption: "Company logo".into(),
    });
    assert_eq!(
        editor.editor(|editor| BlockKind::of(editor.document(), image)),
        stored
    );

    click(&mut editor, "media-edit");
    editor.keys("cmd-a");
    editor.type_text("file:///some/other/file");
    editor.keys("escape");
    assert!(editor.cx.debug_bounds("media-reference").is_none());
    assert_eq!(
        editor.editor(|editor| BlockKind::of(editor.document(), image)),
        stored
    );
}

#[gpui::test]
fn a_document_reference_does_not_open_an_arbitrary_local_file(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(cx, blocks![p!["<a>"]]);
    editor.type_text("/file");
    editor.keys("enter");
    click(&mut editor, "media-edit");
    editor.type_text("file:///some/local/file");
    editor.keys("enter");
    assert!(editor.cx.debug_bounds("media-open").is_none());
}

#[gpui::test]
fn the_host_can_resolve_an_image_to_a_local_preview(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::with_view(cx, |cx| {
        let model = editor(blocks![block("image", vec![]).attr("url", "assets:logo")]);
        EditorView::new(model, cx).with_media_resolver(|reference| {
            assert_eq!(reference, "assets:logo");
            let logo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/logo.png");
            Some(MediaSource::Path(logo))
        })
    });
    editor.settle();
    let preview = editor
        .cx
        .debug_bounds("media-preview")
        .expect("image preview");
    assert!(preview.size.height > gpui::px(100.));
    assert!(preview.size.height <= gpui::px(420.));
}

#[gpui::test]
fn saving_a_stale_form_leaves_the_peers_attachment_alone(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(
        cx,
        blocks![block("file", vec![]).attr("url", "https://example.com/old.pdf")],
    );
    let file = editor.editor(|editor| editor.document().blocks()[0]);
    click(&mut editor, "media-edit");
    editor.keys("cmd-a");
    editor.type_text("https://example.com/local.pdf");
    editor.view.update(editor.cx, |view, cx| {
        view.update_editor(cx, |editor| {
            let mut peer = Document::new(Schema::builtin());
            peer.import(&editor.document().export_snapshot().unwrap())
                .unwrap();
            peer.set_attr(file, attr::URL, "https://example.com/peer.pdf")
                .unwrap();
            editor.import(&peer.export_snapshot().unwrap()).unwrap();
        });
    });
    editor.keys("enter");
    assert!(editor.cx.debug_bounds("media-error").is_some());
    assert_eq!(
        editor.editor(|editor| editor.document().text_of(file, attr::URL)),
        "https://example.com/peer.pdf"
    );
}

#[gpui::test]
fn an_import_that_finishes_after_a_peer_edit_leaves_the_peers_reference_alone(
    cx: &mut TestAppContext,
) {
    use std::time::Duration;

    let import_time = Duration::from_millis(20);
    let mut editor = EditorTestContext::with_view(cx, |cx| {
        EditorView::new(editor(blocks![block("file", vec![])]), cx).with_media_importer(
            move |_, cx| {
                let executor = cx.background_executor();
                let finished = executor.timer(import_time);
                executor.spawn(async move {
                    finished.await;
                    Ok("asset:late".into())
                })
            },
        )
    });
    let file = editor.editor(|editor| editor.document().blocks()[0]);
    click(&mut editor, "media-edit");
    click(&mut editor, "media-browse");
    editor
        .cx
        .simulate_path_prompt_response(|_| Some(vec![PathBuf::from("/test/report.pdf")]));
    editor.settle();
    click(&mut editor, "media-save");
    assert!(editor.cx.debug_bounds("media-error").is_none());

    editor.view.update(editor.cx, |view, cx| {
        view.update_editor(cx, |editor| {
            let mut peer = Document::new(Schema::builtin());
            peer.import(&editor.document().export_snapshot().unwrap())
                .unwrap();
            peer.set_attr(file, attr::URL, "asset:peer").unwrap();
            editor.import(&peer.export_snapshot().unwrap()).unwrap();
        });
    });
    editor.cx.executor().advance_clock(import_time);
    editor.settle();

    assert!(editor.cx.debug_bounds("media-error").is_some());
    assert_eq!(
        editor.editor(|editor| editor.document().text_of(file, attr::URL)),
        "asset:peer"
    );
}

#[gpui::test]
fn only_save_imports_the_last_picked_file_and_keeps_its_opaque_reference(cx: &mut TestAppContext) {
    let imports = Rc::new(RefCell::new(Vec::new()));
    let mut editor = EditorTestContext::with_view(cx, |cx| {
        let imports = imports.clone();
        EditorView::new(
            editor(blocks![block("file", vec![]), block("file", vec![])]),
            cx,
        )
        .with_media_importer(move |path, _| {
            imports.borrow_mut().push(path);
            Task::ready(Ok("assets:report ".into()))
        })
    });
    let pick = |editor: &mut EditorTestContext, name: &str| {
        click(editor, "media-browse");
        editor
            .cx
            .simulate_path_prompt_response(|_| Some(vec![PathBuf::from(name)]));
        editor.settle();
    };
    click(&mut editor, "media-edit");
    assert!(editor.cx.debug_bounds("media-edit").is_none());
    pick(&mut editor, "/test/discard.pdf");
    click(&mut editor, "media-cancel");
    assert!(imports.borrow().is_empty());
    click(&mut editor, "media-edit");
    pick(&mut editor, "/test/draft.pdf");
    pick(&mut editor, "/test/final.pdf");
    assert!(imports.borrow().is_empty());
    click(&mut editor, "media-save");
    assert_eq!(*imports.borrow(), [PathBuf::from("/test/final.pdf")]);
    let saved = editor.editor(|editor| {
        let doc = editor.document();
        doc.blocks()
            .into_iter()
            .filter_map(|block| BlockKind::of(doc, block))
            .collect::<Vec<_>>()
    });
    assert!(saved.contains(&BlockKind::File {
        url: "assets:report ".into(),
        name: "final.pdf".into(),
    }));
}

#[gpui::test]
fn a_replaced_resolution_is_not_opened_from_the_old_button(cx: &mut TestAppContext) {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent};
    let changed = Rc::new(Cell::new(false));
    let mut editor = EditorTestContext::with_view(cx, |cx| {
        let changed = changed.clone();
        EditorView::new(
            editor(blocks![block("file", vec![]).attr("url", "asset:report")]),
            cx,
        )
        .with_media_resolver(move |_| {
            let url = if changed.get() {
                "https://example.com/new"
            } else {
                "https://example.com/old"
            };
            Some(MediaSource::Url(url.into()))
        })
    });
    editor.settle();
    let old_button = editor
        .cx
        .debug_bounds("media-open")
        .expect("open button")
        .center();
    editor.cx.simulate_event(MouseDownEvent {
        position: old_button,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    changed.set(true);
    editor.cx.simulate_event(MouseUpEvent {
        position: old_button,
        modifiers: Modifiers::none(),
        button: MouseButton::Left,
        click_count: 1,
    });
    assert_eq!(editor.cx.opened_url(), None);
    click(&mut editor, "media-open");
    assert_eq!(
        editor.cx.opened_url().as_deref(),
        Some("https://example.com/new")
    );
}

#[gpui::test]
fn the_editor_recovers_focus_when_the_form_target_is_deleted(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(cx, blocks![p!["<a>"], block("file", vec![])]);
    let file = editor.editor(|editor| editor.document().blocks()[1]);
    click(&mut editor, "media-edit");
    editor.view.update(editor.cx, |view, cx| {
        view.update_editor(cx, |editor| {
            let mut peer = Document::new(Schema::builtin());
            peer.import(&editor.document().export_snapshot().unwrap())
                .unwrap();
            peer.remove_block(file).unwrap();
            editor.import(&peer.export_snapshot().unwrap()).unwrap();
        });
    });
    editor.settle();
    assert!(editor.cx.debug_bounds("media-reference").is_none());
    editor.type_text("back");
    editor.assert(blocks![p!["back<a>"]]);
}

#[gpui::test]
fn files_with_invalid_urls_keep_their_label_but_have_no_open_action(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(
        cx,
        blocks![
            block("file", vec![])
                .attr("url", "https://?report")
                .attr("name", "Report"),
        ],
    );
    assert!(editor.cx.debug_bounds("media-open").is_none());
    click(&mut editor, "media-edit");
    editor.keys("cmd-a backspace enter");
    assert!(editor.cx.debug_bounds("media-title").is_some());
}

#[gpui::test]
fn editing_the_bottom_of_a_tall_image_scrolls_the_form_into_view(cx: &mut TestAppContext) {
    use gpui::{ScrollDelta, ScrollEvent, point, px, size};
    let mut editor = EditorTestContext::with_view(cx, |cx| {
        let mut blocks = blocks![block("image", vec![]).attr("url", "assets:logo")];
        blocks.extend((0..24).map(|_| p!["line"]));
        EditorView::new(editor(blocks), cx).with_media_resolver(|_| {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/logo.png");
            Some(MediaSource::Path(path))
        })
    });
    editor.cx.simulate_resize(size(px(360.), px(220.)));
    editor.settle();
    let action = editor
        .cx
        .debug_bounds("media-edit")
        .expect("image edit action");
    editor.cx.simulate_event(ScrollEvent {
        position: point(px(100.), px(100.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(45.) - action.center().y)),
        ..Default::default()
    });
    editor.settle();
    click(&mut editor, "media-edit");
    let field = editor
        .cx
        .debug_bounds("media-reference")
        .expect("reference field");
    assert!(field.top() >= px(0.) && field.bottom() <= px(220.));
}

#[gpui::test]
fn a_long_image_caption_wraps_in_a_narrow_window(cx: &mut TestAppContext) {
    let caption = "A caption that covers more than one line in a narrow editor window.";
    let mut editor = EditorTestContext::new(
        cx,
        blocks![
            block("image", vec![])
                .attr("url", "asset:missing")
                .attr("caption", caption),
        ],
    );
    editor
        .cx
        .simulate_resize(gpui::size(gpui::px(260.), gpui::px(250.)));
    editor.settle();
    let title = editor
        .cx
        .debug_bounds("media-title")
        .expect("image caption");
    let line = editor.cx.update(|window, _| window.line_height());
    assert!(title.size.height > line);
}

#[gpui::test]
fn a_file_block_can_be_removed_from_its_card_and_undone(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(
        cx,
        blocks![
            p!["before"],
            block("file", vec![])
                .attr("url", "https://example.com/report.pdf")
                .attr("name", "Report"),
            p!["after"],
        ],
    );
    click(&mut editor, "media-remove");
    editor.assert(blocks![p!["before<a>"], p!["after"]]);
    // The editor regains focus immediately after removing the card.
    editor.type_text("!");
    editor.assert(blocks![p!["before!<a>"], p!["after"]]);

    // An empty file block also shows Remove and can be undone as one step.
    let mut empty = EditorTestContext::new(cx, blocks![p!["<a>"]]);
    empty.type_text("/file");
    empty.keys("enter");
    let file = empty.editor(|editor| editor.document().blocks()[0]);
    click(&mut empty, "media-remove");
    assert!(empty.editor(|editor| BlockKind::of(editor.document(), file).is_none()));
    empty.view.update(empty.cx, |view, cx| {
        assert!(view.update_editor(cx, |editor| editor.undo().unwrap()));
    });
    assert!(empty.editor(|editor| matches!(
        BlockKind::of(editor.document(), file),
        Some(BlockKind::File { .. })
    )));
}

#[gpui::test]
fn a_media_block_can_be_removed_from_its_edit_form(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(
        cx,
        blocks![
            p!["before"],
            block("image", vec![])
                .attr("url", "https://example.com/logo.png")
                .attr("caption", "Logo"),
            p!["after"],
        ],
    );
    click(&mut editor, "media-edit");
    assert!(editor.cx.debug_bounds("media-reference").is_some());
    assert!(editor.cx.debug_bounds("media-remove").is_some());
    click(&mut editor, "media-remove");
    assert!(editor.cx.debug_bounds("media-reference").is_none());
    editor.assert(blocks![p!["before<a>"], p!["after"]]);
    editor.type_text("!");
    editor.assert(blocks![p!["before!<a>"], p!["after"]]);
}

#[gpui::test]
fn removing_from_the_form_is_blocked_while_importing(cx: &mut TestAppContext) {
    use std::time::Duration;

    let import_time = Duration::from_millis(20);
    let mut editor = EditorTestContext::with_view(cx, |cx| {
        EditorView::new(editor(blocks![p!["<a>"]]), cx).with_media_importer(move |_, cx| {
            let executor = cx.background_executor();
            let finished = executor.timer(import_time);
            executor.spawn(async move {
                finished.await;
                Ok("assets:spec".into())
            })
        })
    });
    editor.type_text("/file");
    editor.keys("enter");
    let file = editor.editor(|editor| editor.document().blocks()[0]);
    click(&mut editor, "media-edit");
    click(&mut editor, "media-browse");
    editor
        .cx
        .simulate_path_prompt_response(|_| Some(vec![PathBuf::from("/test/spec.pdf")]));
    editor.settle();
    click(&mut editor, "media-save");
    click(&mut editor, "media-remove");
    assert!(editor.editor(|editor| BlockKind::of(editor.document(), file).is_some()));
    assert!(editor.cx.debug_bounds("media-reference").is_some());
    editor.cx.executor().advance_clock(import_time);
    editor.settle();
    assert_eq!(
        editor.editor(|editor| BlockKind::of(editor.document(), file)),
        Some(BlockKind::File {
            url: "assets:spec".into(),
            name: "spec.pdf".into(),
        })
    );
}

#[gpui::test]
fn removing_a_stale_form_leaves_the_peers_attachment_alone(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(
        cx,
        blocks![block("file", vec![]).attr("url", "https://example.com/old.pdf")],
    );
    let file = editor.editor(|editor| editor.document().blocks()[0]);
    click(&mut editor, "media-edit");
    editor.view.update(editor.cx, |view, cx| {
        view.update_editor(cx, |editor| {
            let mut peer = Document::new(Schema::builtin());
            peer.import(&editor.document().export_snapshot().unwrap())
                .unwrap();
            peer.set_attr(file, attr::URL, "https://example.com/peer.pdf")
                .unwrap();
            editor.import(&peer.export_snapshot().unwrap()).unwrap();
        });
    });
    click(&mut editor, "media-remove");
    assert!(editor.cx.debug_bounds("media-error").is_some());
    assert!(editor.cx.debug_bounds("media-reference").is_some());
    assert_eq!(
        editor.editor(|editor| editor.document().text_of(file, attr::URL)),
        "https://example.com/peer.pdf"
    );
}

#[gpui::test]
fn removing_a_file_card_commits_active_ime_composition_first(cx: &mut TestAppContext) {
    let mut editor = EditorTestContext::new(
        cx,
        blocks![
            p!["before"],
            block("file", vec![])
                .attr("url", "https://example.com/report.pdf")
                .attr("name", "Report"),
            p!["after<a>"],
        ],
    );
    editor.ime_compose("日本", None);
    click(&mut editor, "media-remove");
    // Composition commits in its original paragraph, and caret moves next to the deleted card.
    assert_eq!(editor.ime_state(), ("before".into(), None));
    editor.assert(blocks![p!["before<a>"], p!["after日本"]]);
}
