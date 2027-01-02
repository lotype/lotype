use lotype_ai::{AiSession, LlmEvent};
use lotype_core::test_support::editor;
use lotype_core::{BlockId, blocks, p};
use serde_json::json;

fn call(session: &mut AiSession, id: &str, name: &str, args: serde_json::Value) {
    let event = LlmEvent::ToolCallDelta {
        id: id.to_owned(),
        name: name.to_owned(),
        args_delta: args.to_string(),
    };
    session.feed(event).unwrap();
}

fn said(session: &AiSession, block: BlockId) -> Option<String> {
    let spans = session.original_spans(block)?;
    Some(spans.iter().map(|span| span.text.as_str()).collect())
}

#[test]
fn a_session_keeps_what_a_block_said_before_its_first_edit_there() {
    let mut main = editor(blocks![p!["one<a>"], p!["two"], p!["three"]]);
    let blocks = main.document().blocks();
    let mut session = AiSession::new(&main).unwrap();
    session.prompt("Rewrite").unwrap();
    let update = |block: BlockId, text: &str| json!({"id": block.to_string(), "block": text});
    call(&mut session, "1", "update", update(blocks[0], "ONE"));
    call(&mut session, "2", "update", update(blocks[0], "ONE AGAIN"));
    call(
        &mut session,
        "3",
        "delete",
        json!({"id": blocks[1].to_string()}),
    );
    session.feed(LlmEvent::Done).unwrap();
    // What others write in the document meanwhile is none of it.
    main.apply(|doc, _| {
        doc.insert_text(blocks[0], 0, "peer ")?;
        Ok(None)
    })
    .unwrap();
    assert_eq!(said(&session, blocks[0]).as_deref(), Some("one"));
    assert_eq!(said(&session, blocks[1]).as_deref(), Some("two"));
    assert_eq!(said(&session, blocks[2]), None);
}

#[test]
fn original_spans_cleared_for_noop_aborted_and_retried_edits() {
    use lotype_ai::LlmError;

    let main = editor(blocks![p!["one<a>"], p!["two"], p!["three"]]);
    let blocks = main.document().blocks();
    let mut session = AiSession::new(&main).unwrap();

    // Turn 1: no-op update leaves original_spans None; valid update keeps it.
    session.prompt("First").unwrap();
    let update = |block: BlockId, text: &str| json!({"id": block.to_string(), "block": text});
    call(&mut session, "1", "update", update(blocks[0], "one"));
    call(&mut session, "2", "update", update(blocks[1], "TWO"));
    session.feed(LlmEvent::Done).unwrap();
    assert_eq!(said(&session, blocks[0]), None);
    assert_eq!(said(&session, blocks[1]).as_deref(), Some("two"));

    // Turn 2: completed edit that is rolled back via retry clears its original snapshot,
    // and an unfinished streaming call cleared by fail() also clears its original snapshot.
    session.prompt("Second").unwrap();
    call(&mut session, "1", "update", update(blocks[2], "THREE"));
    let partial = format!(r#"{{"id": "{}", "block": "ON"#, blocks[0]);
    session
        .feed(LlmEvent::ToolCallDelta {
            id: "2".into(),
            name: "update".into(),
            args_delta: partial,
        })
        .unwrap();
    assert_eq!(said(&session, blocks[0]).as_deref(), Some("one"));
    assert_eq!(said(&session, blocks[2]).as_deref(), Some("three"));

    session.fail(&LlmError("dropped".into())).unwrap();
    assert_eq!(said(&session, blocks[0]), None);
    assert_eq!(said(&session, blocks[2]).as_deref(), Some("three"));

    session.retry().unwrap();
    assert_eq!(said(&session, blocks[0]), None);
    assert_eq!(said(&session, blocks[1]).as_deref(), Some("two"));
    assert_eq!(said(&session, blocks[2]), None);
}
