use lotype_core::test_support::{editor, outline};
use lotype_core::{
    Atom, BlockSpec, Content, Document, Editor, Error, Expand, InlineSpec, MAX_DEPTH, MarkSpec,
    Pos, Role, Schema, Selection, SlashItem, Span, Value, attr, block, blocks, bullet, mark, p,
};
use std::collections::BTreeMap;

fn schema_with_custom_text_block() -> Schema {
    Schema::new()
        .block(BlockSpec::new("line", Content::Inline).with_role(Role::Text))
        .block(
            BlockSpec::new(block::BULLET_LIST_ITEM, Content::Inline)
                .with_children()
                .with_role(Role::ListItem),
        )
        .block(
            BlockSpec::new(block::QUOTE, Content::Inline)
                .with_children()
                .with_role(Role::Wrapper),
        )
        .block(
            BlockSpec::new(block::ALERT, Content::None)
                .with_children()
                .with_role(Role::Wrapper),
        )
        .with_text_block("line")
}

fn schema_with_highlight() -> Schema {
    Schema::new()
        .block(BlockSpec::new(block::PARAGRAPH, Content::Inline).with_role(Role::Text))
        .mark(MarkSpec::new("highlight", Expand::After))
        .mark(MarkSpec::new(mark::BOLD, Expand::Both))
        .mark(MarkSpec::new(mark::LINK, Expand::None).with_value())
        .inline(InlineSpec::new("math", |_| "math".into()).as_inline_math("tex"))
        .with_text_block(block::PARAGRAPH)
}

fn make_alert_with_child(
    doc: &mut Document,
    text: &str,
) -> (lotype_core::BlockId, lotype_core::BlockId) {
    let al = doc.insert_block(None, 0, block::ALERT).unwrap();
    let child = doc.insert_block(Some(al), 0, block::PARAGRAPH).unwrap();
    doc.insert_text(child, 0, text).unwrap();
    (al, child)
}

// Finding 1: Foreign marks do not break paste_text, insert_atom, replace_atom, or atom_typed.
#[test]
fn foreign_marks_are_filtered_in_paste_atom_and_inline_math() {
    let local_schema =
        Schema::builtin().inline(InlineSpec::new("math", |_| "math".into()).as_inline_math("tex"));
    let peer_schema = schema_with_highlight();

    let mut peer = Document::new(peer_schema);
    let pb = peer.insert_block(None, 0, block::PARAGRAPH).unwrap();
    let mut marks = BTreeMap::new();
    marks.insert("highlight".to_owned(), Value::Bool(true));
    peer.insert_spans(
        pb,
        0,
        &[
            Span::new("hi", marks.clone()),
            Span::atom(Atom::new("math").attr("tex", "a"), marks),
        ],
    )
    .unwrap();

    let mut ed = Editor::new(Document::new(local_schema));
    ed.merge_foreign_marks(&peer.schema_manifest());
    ed.import(&peer.export_snapshot().unwrap()).unwrap();
    let blk = ed.document().blocks()[0];

    // paste_text inside foreign-marked span succeeds.
    ed.set_selection(Some(Selection::caret(Pos::new(blk, 2))))
        .unwrap();
    ed.paste_text(" world").unwrap();

    // insert_atom inside foreign-marked span succeeds.
    ed.insert_atom(Atom::new("math").attr("tex", "b")).unwrap();

    // replace_atom on atom carrying foreign mark succeeds.
    let atom_pos = Pos::new(
        blk,
        ed.document().text(blk).unwrap().find('\u{FFFC}').unwrap(),
    );
    ed.replace_atom(atom_pos, Atom::new("math").attr("tex", "c"))
        .unwrap();

    // atom_typed ($x$) inside foreign-marked span succeeds.
    ed.set_selection(Some(Selection::caret(Pos::new(
        blk,
        ed.document().text_len(blk).unwrap(),
    ))))
    .unwrap();
    ed.insert_text("$z$").unwrap();
    assert!(ed.document().text(blk).unwrap().contains('\u{FFFC}'));
}

// Finding 2: undo() stays aligned with MAX_UNDO_STEPS + 1 slot when Loro skips a dead step.
#[test]
fn undo_stays_aligned_when_loro_skips_dead_step_at_cap() {
    let mut ed = editor(blocks![p!["<a>"]]);
    let blk = ed.document().blocks()[0];
    let mut peer = Document::new(Schema::builtin());
    peer.import(&ed.document().export_snapshot().unwrap())
        .unwrap();

    // Step 1 (slot 101 once step 101 is added)
    ed.insert_text("a").unwrap();
    ed.insert_text(" ").unwrap();
    // Step 2: insert text that a peer will later delete so it becomes dead.
    ed.insert_text("z").unwrap();
    ed.insert_text(" ").unwrap();
    let after_step2 = ed.document().export_updates(&peer.version()).unwrap();
    peer.import(&after_step2).unwrap();
    let z_pos = peer.text(blk).unwrap().find('z').unwrap();
    peer.delete_text(blk, z_pos..z_pos + 1).unwrap();
    ed.import(&peer.export_updates(&ed.document().version()).unwrap())
        .unwrap();

    // Push enough more distinct steps to fill past MAX_UNDO_STEPS (100).
    for _ in 0..55 {
        ed.insert_text("x").unwrap();
        ed.insert_text(" ").unwrap();
    }
    let mut undone = 0;
    while ed.undo().unwrap() {
        undone += 1;
    }
    assert!(undone <= 100);
    assert!(!ed.can_undo());
    while ed.redo().unwrap() {}
}

// Finding 3: insert_block rejects MAX_DEPTH before TopLevelOnly, and insert_document lifts headings.
#[test]
fn copy_block_respects_max_depth_and_lifts_top_level_blocks() {
    let mut doc = Document::new(Schema::builtin());
    let mut parent = None;
    for _ in 0..MAX_DEPTH {
        let next = doc
            .insert_block(parent, 0, block::BULLET_LIST_ITEM)
            .unwrap();
        parent = Some(next);
    }
    let mut heading_doc = Document::new(Schema::builtin());
    let h = heading_doc.insert_block(None, 0, block::HEADING).unwrap();
    heading_doc.set_attr(h, attr::LEVEL, 1_i64).unwrap();
    heading_doc.insert_text(h, 0, "Title").unwrap();

    // Direct insert_block at MAX_DEPTH returns TooDeep even for heading.
    assert!(matches!(
        doc.insert_block(parent, 0, block::HEADING),
        Err(Error::TooDeep)
    ));
    // insert_document at MAX_DEPTH returns TooDeep and leaves no hidden node.
    assert!(matches!(
        doc.insert_document(parent, 0, &heading_doc),
        Err(Error::TooDeep)
    ));

    // Direct insert_document into a quote lifts top-level heading out to root.
    let mut target = Document::new(Schema::builtin());
    let q = target.insert_block(None, 0, block::QUOTE).unwrap();
    target.insert_text(q, 0, "q").unwrap();
    let made = target.insert_document(Some(q), 0, &heading_doc).unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(target.parent(made[0]).unwrap(), None);
}

// Finding 4: insert_markdown works with custom schema text_block != "paragraph".
#[test]
fn insert_markdown_uses_custom_schema_text_block() {
    let mut doc = Document::new(schema_with_custom_text_block());
    doc.insert_markdown(
        None,
        0,
        "Hello world\n\n# Heading\n\n- item\n\n> [!NOTE]\n> body",
    )
    .unwrap();
    let blocks = doc.blocks();
    assert!(!blocks.is_empty());
    assert_eq!(doc.block_type(blocks[0]).unwrap(), "line");
    assert_eq!(doc.text(blocks[0]).unwrap(), "Hello world");
}

// Finding 5: accept_slash_item inserts follow-up text block at root after lifting top-level void block.
#[test]
fn accept_slash_item_for_top_level_void_block_in_alert_uses_post_lift_parent() {
    let schema = Schema::new()
        .block(BlockSpec::new(block::PARAGRAPH, Content::Inline).with_role(Role::Text))
        .block(
            BlockSpec::new(block::ALERT, Content::None)
                .with_children()
                .with_role(Role::Wrapper),
        )
        .block(BlockSpec::new("banner", Content::None).top_level())
        .with_text_block(block::PARAGRAPH);
    let mut doc = Document::new(schema);
    let (_, p_id) = make_alert_with_child(&mut doc, "/ban");
    let mut ed = Editor::new(doc);
    ed.set_selection(Some(Selection::caret(Pos::new(p_id, 4))))
        .unwrap();
    let item = SlashItem {
        key: "banner".into(),
        title: "Banner".into(),
        subtext: "Banner block".into(),
        group: "Blocks".into(),
        aliases: vec![],
        block_type: "banner".into(),
        attrs: vec![],
    };
    ed.accept_slash_item(&item).unwrap();
    let blocks = ed.document().blocks();
    assert_eq!(blocks.len(), 2);
    assert_eq!(ed.document().block_type(blocks[0]).unwrap(), "banner");
    assert_eq!(ed.document().parent(blocks[0]).unwrap(), None);
    assert_eq!(
        ed.document().block_type(blocks[1]).unwrap(),
        block::PARAGRAPH
    );
    assert_eq!(ed.document().parent(blocks[1]).unwrap(), None);
}

// Finding 8: move_blocks up out of alert does not fail when alert is auto-removed.
#[test]
fn move_blocks_up_emptying_alert_succeeds() {
    let mut doc = Document::new(Schema::builtin());
    let (_, child) = make_alert_with_child(&mut doc, "only");
    let mut ed = Editor::new(doc);
    ed.set_selection(Some(Selection::Blocks(vec![child])))
        .unwrap();
    ed.move_blocks(true).unwrap();
    assert_eq!(outline(ed.document(), None), "paragraph \"only\"\n");
}

// Finding 9: paste_document with empty paragraph keeps children; removes empty alert; skips unknown first block.
#[test]
fn paste_document_empty_paragraph_and_alert_cleanup_and_first_kept() {
    // Empty single paragraph does not unnest children of caret block.
    let mut ed = editor(blocks![bullet!["<a>parent", p!["child"]]]);
    let mut empty_p = Document::new(Schema::builtin());
    empty_p.insert_block(None, 0, block::PARAGRAPH).unwrap();
    ed.paste_document(&empty_p).unwrap();
    assert_eq!(
        outline(ed.document(), None),
        "bullet_list_item \"parent\"\n  paragraph \"child\"\n"
    );

    // Replacing sole child of alert with a top-level heading lifts heading out and removes emptied alert.
    let mut doc2 = Document::new(Schema::builtin());
    let (_, child) = make_alert_with_child(&mut doc2, "");
    let mut ed2 = Editor::new(doc2);
    ed2.set_selection(Some(Selection::caret(Pos::new(child, 0))))
        .unwrap();
    let mut h_doc = Document::new(Schema::builtin());
    let h = h_doc.insert_block(None, 0, block::HEADING).unwrap();
    h_doc.set_attr(h, attr::LEVEL, 1_i64).unwrap();
    h_doc.insert_text(h, 0, "Title").unwrap();
    ed2.paste_document(&h_doc).unwrap();
    assert_eq!(
        ed2.document()
            .blocks()
            .iter()
            .filter(|b| ed2.document().block_type(**b).unwrap() == block::ALERT)
            .count(),
        0
    );

    // First block unknown in target schema: second block (heading) should NOT merge into caret.
    let peer_schema = Schema::new()
        .block(BlockSpec::new("custom", Content::Inline).with_role(Role::Text))
        .block(BlockSpec::new(block::PARAGRAPH, Content::Inline).with_role(Role::Text))
        .block(BlockSpec::new(block::HEADING, Content::Inline).top_level())
        .with_text_block("custom");
    let mut src = Document::new(peer_schema);
    let c = src.insert_block(None, 0, "custom").unwrap();
    src.insert_text(c, 0, "skip").unwrap();
    let h = src.insert_block(None, 1, block::HEADING).unwrap();
    src.set_attr(h, attr::LEVEL, 1_i64).unwrap();
    src.insert_text(h, 0, "kept").unwrap();

    let mut ed3 = editor(blocks![p!["start<a>"]]);
    ed3.paste_document(&src).unwrap();
    assert_eq!(
        outline(ed3.document(), None),
        "paragraph \"start\"\nheading level=1 \"kept\"\n"
    );
}

// Finding 10: remove_table removes empty alert when another text block exists.
#[test]
fn deleting_last_row_of_table_in_alert_removes_emptied_alert() {
    let mut doc = Document::new(Schema::builtin());
    let a = doc.insert_block(None, 0, block::ALERT).unwrap();
    let tbl = doc.insert_table(Some(a), 0, 1, 1).unwrap();
    let after = doc.insert_block(None, 1, block::PARAGRAPH).unwrap();
    doc.insert_text(after, 0, "after").unwrap();
    let row = doc.children(Some(tbl)).unwrap()[0];
    let col = doc.columns(tbl).unwrap()[0];
    let cell = doc.cell(row, col).unwrap();

    let mut ed = Editor::new(doc);
    ed.delete_row(cell).unwrap();
    assert_eq!(outline(ed.document(), None), "paragraph \"after\"\n");
}

// Finding 11: move_block_next_to filters trashed alert from Selection::Blocks.
#[test]
fn move_block_next_to_filters_removed_alert_from_selection() {
    let mut doc = Document::new(Schema::builtin());
    let (al, child) = make_alert_with_child(&mut doc, "x");
    let y = doc.insert_block(None, 1, block::PARAGRAPH).unwrap();
    doc.insert_text(y, 0, "y").unwrap();
    let mut ed = Editor::new(doc);
    ed.set_selection(Some(Selection::Blocks(vec![al, child])))
        .unwrap();
    ed.move_block_next_to(child, y, true).unwrap();
    assert_eq!(ed.selection(), Some(&Selection::Blocks(vec![child])));
    assert_eq!(
        outline(ed.document(), None),
        "paragraph \"y\"\nparagraph \"x\"\n"
    );
}

// Finding 12: mark_rule does not steal delimiter from inside inline code span.
#[test]
fn mark_rule_does_not_steal_delimiter_from_inline_code() {
    let mut ed = editor(blocks![p!["<a>"]]);
    ed.insert_text("`*ptr`").unwrap();
    ed.insert_text(" *").unwrap();
    assert_eq!(
        outline(ed.document(), None),
        "paragraph \"[code|*ptr] *\"\n"
    );
}

// Finding 13: paste_fenced records Selection::Blocks inside the undo step.
#[test]
fn paste_fenced_restores_block_selection_on_redo() {
    let schema = Schema::builtin().block(
        BlockSpec::new("diagram", Content::Inline)
            .with_role(Role::Code)
            .written_as_fence("mermaid"),
    );
    let mut doc = Document::new(schema);
    let p_id = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    let mut ed = Editor::new(doc);
    ed.set_selection(Some(Selection::caret(Pos::new(p_id, 0))))
        .unwrap();
    assert!(ed.paste_fenced("```mermaid\ngraph TD;\n```").unwrap());
    let sel_after_paste = ed.selection().cloned();
    assert!(matches!(sel_after_paste, Some(Selection::Blocks(_))));
    ed.undo().unwrap();
    ed.redo().unwrap();
    assert_eq!(ed.selection(), sel_after_paste.as_ref());
}

// Finding 15: move_block returns BlockNotFound (not TablePart) for dead block moved into a table.
#[test]
fn move_block_checks_live_before_table_part() {
    let mut doc = Document::new(Schema::builtin());
    let tbl = doc.insert_table(None, 0, 1, 1).unwrap();
    let gone = doc.insert_block(None, 1, block::PARAGRAPH).unwrap();
    doc.remove_block(gone).unwrap();
    assert!(matches!(
        doc.move_block(gone, Some(tbl), 0),
        Err(Error::BlockNotFound)
    ));
}

#[test]
fn quote_and_heading_direct_insert_document_stays_valid() {
    let mut doc = Document::new(Schema::builtin());
    let q = doc.insert_block(None, 0, block::QUOTE).unwrap();
    doc.insert_text(q, 0, "q").unwrap();
    let mut ed = Editor::new(doc);
    let mut src = Document::new(Schema::builtin());
    let h = src.insert_block(None, 0, block::HEADING).unwrap();
    src.set_attr(h, attr::LEVEL, 2_i64).unwrap();
    src.insert_text(h, 0, "H2").unwrap();
    ed.apply(|doc, _| {
        doc.insert_document(Some(q), 0, &src)?;
        Ok(None)
    })
    .unwrap();
    assert_eq!(
        outline(ed.document(), None),
        "quote \"q\"\nheading level=2 \"H2\"\n"
    );
}
