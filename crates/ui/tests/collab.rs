use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream;
use gpui::{BackgroundExecutor, TestAppContext};
use lotype_ai::{LlmEvent, LlmProvider, LlmRequest, LlmStream};
use lotype_core::test_support::editor;
use lotype_core::{
    BlockId, Document, Editor, Pos, Presence, Schema, Selection, SyncMessage, blocks, p,
};
use lotype_ui::EditorView;
use lotype_ui::test_support::EditorTestContext;

#[gpui::test]
fn drawing_peers_does_not_fail_whatever_they_call_themselves(cx: &mut TestAppContext) {
    let local = editor(blocks![p!["one<a>"], p!["two"]]);
    let mut peer = Document::new(Schema::builtin());
    peer.import(&local.document().export_snapshot().unwrap())
        .unwrap();
    let blocks = peer.blocks();
    let range = Selection::Text {
        anchor: Pos::new(blocks[0], 1),
        head: Pos::new(blocks[1], 2),
    };
    let presence = Presence::new();
    let shown = presence.clone();
    let mut ed =
        EditorTestContext::with_view(cx, |cx| EditorView::new(local, cx).with_presence(shown));

    for name in [
        "Ann",
        "",
        "two\nlines\tand a name far too long to show whole",
    ] {
        let sent = Presence::publish(&peer, name, 0xff_8800, Some(&range));
        presence.apply(&sent).unwrap();
        ed.view.update(ed.cx, |_, cx| cx.notify());
        ed.settle();
        let seen = ed.editor(|editor| presence.collaborators(editor.document()));
        assert_eq!(seen[0].selection.as_ref(), Some(&range));
    }
    // Typing before a peer's selection moves it along.
    ed.keys("cmd-up");
    ed.type_text("zero ");
    let seen = ed.editor(|editor| presence.collaborators(editor.document()));
    let Some(Selection::Text { anchor, .. }) = seen[0].selection else {
        panic!("the peer has text selected");
    };
    assert_eq!(anchor, Pos::new(blocks[0], 6));
}

/// A model that pauses between edits so the collaborator can see each one.
struct PausedModel(BackgroundExecutor, [BlockId; 2]);

impl LlmProvider for PausedModel {
    fn stream(&self, _: LlmRequest) -> LlmStream {
        let events = self
            .1
            .into_iter()
            .enumerate()
            .map(|(index, block)| LlmEvent::ToolCallDelta {
                id: index.to_string(),
                name: "update".into(),
                args_delta: format!(r#"{{"id":"{block}","block":"Private draft {index}"}}"#),
            });
        let events: Vec<_> = events.chain([LlmEvent::Done]).collect();
        Box::pin(stream::unfold(
            (self.0.clone(), events.into_iter(), false),
            |(executor, mut events, pause)| async move {
                let event = events.next()?;
                if pause {
                    executor.timer(Duration::from_secs(1)).await;
                }
                Some((Ok(event), (executor, events, true)))
            },
        ))
    }
}

#[gpui::test]
fn rara_sees_the_ai_cursor_move_without_receiving_the_draft(cx: &mut TestAppContext) {
    let andi = editor(blocks![p!["one<a>"], p!["two"], p!["three"]]);
    let blocks = andi.document().blocks();
    let mut shared = Document::new(Schema::builtin());
    shared
        .import(&andi.document().export_snapshot().unwrap())
        .unwrap();
    let rara_caret = Selection::caret(Pos::new(blocks[1], 2));
    let mut rara = Editor::new(shared);
    rara.set_selection(Some(rara_caret.clone())).unwrap();
    let model = Arc::new(PausedModel(cx.executor(), [blocks[2], blocks[0]]));
    let messages = Rc::new(RefCell::new(Vec::new()));
    let outgoing = messages.clone();
    let (sender, _) = cx.add_window_view(|_, cx| {
        EditorView::new(andi, cx)
            .with_ai(model)
            .with_presence_publisher(
                "Andi",
                0x33_66ff,
                move |message| outgoing.borrow_mut().push(message),
                cx,
            )
    });
    let presence = Presence::new();
    let mut rara = EditorTestContext::with_view(cx, |cx| {
        EditorView::new(rara, cx).with_presence(presence.clone())
    });
    sender.update(rara.cx, |view, cx| view.ai_ask("Rewrite", cx));
    rara.settle();

    let deliver = |rara: &mut EditorTestContext, advance| {
        rara.cx.executor().advance_clock(advance);
        rara.settle();
        for message in messages.take() {
            let SyncMessage::Presence(bytes) = message else {
                panic!("presence sends no document updates");
            };
            presence.apply(&bytes).unwrap();
        }
        rara.view.update(rara.cx, |_, cx| cx.notify());
        rara.settle();
        rara.cx.debug_bounds("ai-cursor")
    };

    for (advance, row) in [
        (Duration::from_millis(20), blocks[2]),
        (Duration::from_secs(1), blocks[0]),
    ] {
        let badge = deliver(&mut rara, advance).expect("Rara sees the agent's cursor");
        let text = rara
            .view
            .update(rara.cx, |view, _| view.text_bounds(row).unwrap());
        assert!(badge.top() <= text.top() && badge.bottom() > text.top());
        let seen = rara.editor(|editor| presence.collaborators(editor.document()));
        assert_eq!(
            seen[0].selection,
            Some(Selection::caret(Pos::new(blocks[0], 3)))
        );
        assert_eq!(seen[0].ai_block, Some(row));
        rara.assert(blocks![p!["one"], p!["tw<a>o"], p!["three"]]);
    }
    rara.type_text("!");
    assert!(rara.cx.debug_bounds("ai-cursor").is_some());
    assert!(deliver(&mut rara, Duration::from_secs(1)).is_none());
    let seen = rara.editor(|editor| presence.collaborators(editor.document()));
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].ai_block, None);
    rara.assert(blocks![p!["one"], p!["tw!<a>o"], p!["three"]]);
}

#[gpui::test]
fn peer_block_selections_cover_nested_descendants_from_selected_indent_and_respect_closed_toggles(
    cx: &mut TestAppContext,
) {
    use gpui::{Modifiers, px};
    use lotype_core::block;

    let mut doc = Document::new(Schema::builtin());
    let intro = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(intro, 0, "Intro").unwrap();
    let parent_item = doc.insert_block(None, 1, block::BULLET_LIST_ITEM).unwrap();
    doc.insert_text(parent_item, 0, "Parent item").unwrap();
    let child_item = doc
        .insert_block(Some(parent_item), 0, block::BULLET_LIST_ITEM)
        .unwrap();
    doc.insert_text(child_item, 0, "Nested child").unwrap();
    let toggle = doc.insert_block(None, 2, block::TOGGLE_LIST_ITEM).unwrap();
    doc.insert_text(toggle, 0, "Toggle heading").unwrap();
    let hidden_child = doc.insert_block(Some(toggle), 0, block::PARAGRAPH).unwrap();
    doc.insert_text(hidden_child, 0, "Inside toggle").unwrap();

    let mut peer = Document::new(Schema::builtin());
    peer.import(&doc.export_snapshot().unwrap()).unwrap();

    let mut local = Editor::new(doc);
    local
        .set_selection(Some(Selection::caret(Pos::new(intro, 0))))
        .unwrap();

    let presence = Presence::new();
    let mut ed = EditorTestContext::with_view(cx, |cx| {
        EditorView::new(local, cx).with_presence(presence.clone())
    });

    // Selecting `parent_item` highlights both `parent_item` and `child_item` from depth-0 indent.
    let sent = Presence::publish(
        &peer,
        "Alice",
        0x33_66ff,
        Some(&Selection::Blocks(vec![parent_item])),
    );
    presence.apply(&sent).unwrap();
    ed.view.update(ed.cx, |_, cx| cx.notify());
    ed.settle();

    let (parent_bounds, child_bounds, highlights) = ed.view.read_with(ed.cx, |view, _| {
        (
            view.block_bounds(parent_item).unwrap(),
            view.block_bounds(child_item).unwrap(),
            view.peer_highlights(),
        )
    });
    assert_eq!(highlights.len(), 1);
    assert_eq!(highlights[0].label, "Alice");
    assert_eq!(highlights[0].fills.len(), 2);
    assert_eq!(highlights[0].accents.len(), 2);
    assert_eq!(highlights[0].fills[0].left(), parent_bounds.left());
    assert_eq!(highlights[0].fills[1].left(), parent_bounds.left());
    assert_eq!(highlights[0].fills[1].top(), child_bounds.top());
    assert_eq!(highlights[0].accents[0].size.width, px(2.));

    // Selecting only `child_item` indents the peer highlight by 24px (depth 1).
    let sent_child = Presence::publish(
        &peer,
        "Alice",
        0x33_66ff,
        Some(&Selection::Blocks(vec![child_item])),
    );
    presence.apply(&sent_child).unwrap();
    ed.view.update(ed.cx, |_, cx| cx.notify());
    ed.settle();

    let child_hl = ed.view.read_with(ed.cx, |view, _| view.peer_highlights());
    assert_eq!(child_hl.len(), 1);
    assert_eq!(child_hl[0].fills.len(), 1);
    assert_eq!(child_hl[0].fills[0].left(), parent_bounds.left() + px(24.));

    // Selecting `hidden_child` inside an open toggle draws it; closing the toggle locally hides it.
    let sent_inside = Presence::publish(
        &peer,
        "Alice",
        0x33_66ff,
        Some(&Selection::Blocks(vec![hidden_child])),
    );
    presence.apply(&sent_inside).unwrap();
    ed.view.update(ed.cx, |_, cx| cx.notify());
    ed.settle();
    assert_eq!(
        ed.view
            .read_with(ed.cx, |view, _| view.peer_highlights().len()),
        1
    );

    // Click the toggle arrow in the 24px marker slot before `toggle`'s text to collapse it.
    let toggle_bounds = ed
        .view
        .read_with(ed.cx, |view, _| view.block_bounds(toggle).unwrap());
    let arrow_pos = gpui::point(toggle_bounds.left() + px(12.), toggle_bounds.center().y);
    ed.cx.simulate_click(arrow_pos, Modifiers::none());
    ed.settle();
    assert!(
        ed.view
            .read_with(ed.cx, |view, _| view.peer_highlights().is_empty())
    );
}

#[gpui::test]
fn peer_cell_selections_tint_and_frame_rectangular_cell_ranges(cx: &mut TestAppContext) {
    let mut doc = Document::new(Schema::builtin());
    doc.insert_markdown(
        None,
        0,
        "Intro\n\n| A | B | C |\n| --- | --- | --- |\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |",
    )
    .unwrap();
    let top = doc.children(None).unwrap();
    let (intro, table) = (top[0], top[1]);
    let rows = doc.children(Some(table)).unwrap();
    let cols = doc.columns(table).unwrap();
    let r0c0 = doc.cell(rows[0], cols[0]).unwrap();
    let r0c1 = doc.cell(rows[0], cols[1]).unwrap();
    let r1c0 = doc.cell(rows[1], cols[0]).unwrap();
    let r1c1 = doc.cell(rows[1], cols[1]).unwrap();
    let r2c2 = doc.cell(rows[2], cols[2]).unwrap();

    let mut peer = Document::new(Schema::builtin());
    peer.import(&doc.export_snapshot().unwrap()).unwrap();

    let mut local = Editor::new(doc);
    local
        .set_selection(Some(Selection::caret(Pos::new(intro, 0))))
        .unwrap();

    let presence = Presence::new();
    let mut ed = EditorTestContext::with_view(cx, |cx| {
        EditorView::new(local, cx).with_presence(presence.clone())
    });

    // Publish reversed corners (bottom-right `r1c1` to top-left `r0c0`) of a 2x2 subgrid.
    let sent = Presence::publish(
        &peer,
        "Bob\n\t",
        0x10_b981,
        Some(&Selection::Cells {
            anchor: r1c1,
            head: r0c0,
        }),
    );
    presence.apply(&sent).unwrap();
    ed.view.update(ed.cx, |_, cx| cx.notify());
    ed.settle();

    let (b00, b01, b10, b11, b22, highlights) = ed.view.read_with(ed.cx, |view, _| {
        (
            view.block_bounds(r0c0).unwrap(),
            view.block_bounds(r0c1).unwrap(),
            view.block_bounds(r1c0).unwrap(),
            view.block_bounds(r1c1).unwrap(),
            view.block_bounds(r2c2).unwrap(),
            view.peer_highlights(),
        )
    });

    assert_eq!(highlights.len(), 1);
    let hl = &highlights[0];
    assert_eq!(hl.label, "Bob");
    assert_eq!(hl.fills, vec![b00, b01, b10, b11]);
    assert!(!hl.fills.contains(&b22));
    assert_eq!(hl.accents.len(), 4);
    let outline = hl.tag_anchor.unwrap();
    assert_eq!(outline.left(), b00.left());
    assert_eq!(outline.top(), b00.top());
    assert_eq!(outline.right(), b11.right());
    assert_eq!(outline.bottom(), b11.bottom());
}

#[gpui::test]
fn scrolled_peer_selections_keep_tags_inside_viewport_and_suppress_offscreen_ghost_tags(
    cx: &mut TestAppContext,
) {
    use gpui::{ScrollDelta, ScrollEvent, point, px};
    use lotype_core::block;

    let mut doc = Document::new(Schema::builtin());
    let mut ids = Vec::new();
    for idx in 0..80 {
        let id = doc.insert_block(None, idx, block::PARAGRAPH).unwrap();
        doc.insert_text(id, 0, &format!("Paragraph {idx}")).unwrap();
        ids.push(id);
    }

    let mut peer = Document::new(Schema::builtin());
    peer.import(&doc.export_snapshot().unwrap()).unwrap();

    let mut local = Editor::new(doc);
    local
        .set_selection(Some(Selection::caret(Pos::new(ids[0], 0))))
        .unwrap();

    let presence = Presence::new();
    let mut ed = EditorTestContext::with_view(cx, |cx| {
        EditorView::new(local, cx).with_presence(presence.clone())
    });

    let target = ids[5];
    let sent = Presence::publish(
        &peer,
        "Alice",
        0x33_66ff,
        Some(&Selection::Blocks(vec![target])),
    );
    presence.apply(&sent).unwrap();
    ed.view.update(ed.cx, |_, cx| cx.notify());
    ed.settle();

    // Scroll so `target` sits right near the top edge of the scrolled viewport (`top == 4px`),
    // where `canvas_bounds.top()` is negative (`< -100px`) while the visible viewport top is `0px`.
    let initial_top = ed
        .view
        .read_with(ed.cx, |view, _| view.block_bounds(target).unwrap().top());
    let scroll_to_top_edge = f32::from(initial_top - px(4.));
    ed.cx.simulate_event(ScrollEvent {
        position: point(px(200.), px(200.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-scroll_to_top_edge))),
        ..Default::default()
    });
    ed.settle();

    let (near_top_bounds, near_top_hl) = ed.view.read_with(ed.cx, |view, _| {
        (view.block_bounds(target).unwrap(), view.peer_highlights())
    });
    assert!(near_top_bounds.top() >= px(0.) && near_top_bounds.top() < px(16.));
    let tag_origin = near_top_hl[0]
        .tag_origin
        .expect("visible block near scrolled viewport top must show its name tag");
    assert!(
        tag_origin.y >= px(0.),
        "name tag must stay inside the visible scroll viewport instead of clipping above 0px"
    );
    assert!(tag_origin.y <= near_top_bounds.bottom());

    // Scroll another 120px down so `target` moves completely above the visible viewport,
    // while still laid out in the virtualized pre-render buffer (`Plan::Lay`).
    ed.cx.simulate_event(ScrollEvent {
        position: point(px(200.), px(200.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-120.))),
        ..Default::default()
    });
    ed.settle();

    let (offscreen_bounds, offscreen_hl) = ed.view.read_with(ed.cx, |view, _| {
        (view.block_bounds(target).unwrap(), view.peer_highlights())
    });
    assert!(offscreen_bounds.bottom() <= px(0.));
    assert_eq!(offscreen_hl.len(), 1);
    assert_eq!(
        offscreen_hl[0].tag_origin, None,
        "off-screen pre-rendered selection must not clamp a floating ghost tag into the viewport"
    );
}
