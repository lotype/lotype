use gpui::TestAppContext;
use lotype_core::{Pos, Selection, blocks, p};
use lotype_ui::test_support::EditorTestContext;
use lotype_ui::{EditorView, InlineTriggerItem};

fn wikilink_editor(cx: &mut TestAppContext) -> EditorTestContext<'_> {
    let editor = lotype_core::test_support::editor(blocks![p!["<a>"]]);
    EditorTestContext::with_view(cx, |cx| {
        EditorView::new(editor, cx).with_inline_trigger(
            "[[",
            Some("]]".to_owned()),
            |query| {
                let q = query.trim().to_lowercase();
                ["Roadmap", "Release Notes"]
                    .into_iter()
                    .filter(|title| q.is_empty() || title.to_lowercase().contains(&q))
                    .map(|title| InlineTriggerItem::new(title.to_lowercase(), title))
                    .collect()
            },
            |editor, query, item| {
                let replacement = format!("->{}", item.title);
                let end = query.range.start + replacement.len();
                let _ = editor.apply(|doc, _| {
                    doc.delete_text(query.block, query.range.clone())?;
                    doc.insert_text(query.block, query.range.start, &replacement)?;
                    Ok(Some(Selection::caret(Pos::new(query.block, end))))
                });
            },
        )
    })
}

#[gpui::test]
fn inline_trigger_accepts_selection_with_enter(cx: &mut TestAppContext) {
    let mut ed = wikilink_editor(cx);
    ed.type_text("See [[rel");
    ed.keys("enter");
    ed.assert(blocks![p!["See ->Release Notes<a>"]]);
}

#[gpui::test]
fn escape_dismisses_trigger_menu_across_renders_until_next_occurrence(cx: &mut TestAppContext) {
    let mut ed = wikilink_editor(cx);
    ed.type_text("[[road");
    ed.keys("escape");
    assert!(ed.cx.debug_bounds("trigger-list").is_none());

    // Continuing to type inside the dismissed trigger keeps it closed, and Enter splits the block.
    ed.type_text("map");
    assert!(ed.cx.debug_bounds("trigger-list").is_none());
    ed.keys("enter");
    ed.assert(blocks![p!["[[roadmap"], p!["<a>"]]);
}

#[gpui::test]
fn second_trigger_in_same_block_reopens_after_escape(cx: &mut TestAppContext) {
    let mut ed = wikilink_editor(cx);
    ed.type_text("[[road");
    ed.keys("escape");
    assert!(ed.cx.debug_bounds("trigger-list").is_none());

    // A second `[[` in the same paragraph has a new prefix ordinal and opens the menu.
    ed.type_text(" and [[rel");
    assert!(ed.cx.debug_bounds("trigger-list").is_some());
    ed.keys("enter");
    ed.assert(blocks![p!["[[road and ->Release Notes<a>"]]);
}

#[gpui::test]
fn backspacing_dismissed_trigger_and_retyping_reopens_menu(cx: &mut TestAppContext) {
    let mut ed = wikilink_editor(cx);
    ed.type_text("[[");
    ed.keys("escape backspace backspace");
    ed.type_text("[[road");
    assert!(ed.cx.debug_bounds("trigger-list").is_some());
    ed.keys("enter");
    ed.assert(blocks![p!["->Roadmap<a>"]]);
}

#[gpui::test]
fn peer_typing_before_dismissed_trigger_keeps_menu_closed(cx: &mut TestAppContext) {
    let mut ed = wikilink_editor(cx);
    ed.type_text("[[road");
    ed.keys("escape");
    ed.view.update(ed.cx, |view, cx| {
        view.update_editor(cx, |editor| {
            let block = editor.document().blocks()[0];
            let mut peer = lotype_core::Document::new(lotype_core::Schema::builtin());
            peer.import(&editor.document().export_snapshot().unwrap())
                .unwrap();
            peer.insert_text(block, 0, "note: ").unwrap();
            let update = peer.export_updates(&editor.document().version()).unwrap();
            editor.import(&update).unwrap();
        });
    });
    assert!(ed.cx.debug_bounds("trigger-list").is_none());
    ed.keys("enter");
    ed.assert(blocks![p!["note: [[road"], p!["<a>"]]);
}

#[gpui::test]
fn trigger_suggest_called_once_per_render_pass(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;

    let calls = Rc::new(Cell::new(0usize));
    let counter = Rc::clone(&calls);
    let editor = lotype_core::test_support::editor(blocks![p!["[[road<a>"]]);
    let mut ed = EditorTestContext::with_view(cx, |cx| {
        EditorView::new(editor, cx).with_inline_trigger(
            "[[",
            Some("]]".to_owned()),
            move |query| {
                counter.set(counter.get() + 1);
                vec![InlineTriggerItem::new(
                    "roadmap",
                    format!("Roadmap {query}"),
                )]
            },
            |_, _, _| {},
        )
    });
    ed.settle();
    calls.set(0);
    ed.view.update(ed.cx, |_, cx| cx.notify());
    ed.cx.update(|window, cx| {
        let _ = window.simulate_next_frame(cx);
    });
    assert!(ed.cx.debug_bounds("trigger-list").is_some());
    assert_eq!(calls.get(), 1);
}
