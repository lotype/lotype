use super::*;
use crate::{Atom, BlockSpec, Editor, InlineSpec, MarkSpec, Pos, Selection, blocks, p};

#[test]
fn round_trip_manifest_frame() {
    let plain: fn(&Atom) -> String = |_| String::new();
    let schema = Schema::builtin()
        .block(BlockSpec::new("diagram", Content::Inline).with_role(Role::Code))
        .mark(MarkSpec::new("highlight", Expand::Both).with_value())
        .inline(InlineSpec::new("page_link", plain));
    let manifest = SchemaManifest::from_schema(&schema);
    let frame = manifest.encode_frame().unwrap();
    assert_eq!(frame[0], SYNC_MANIFEST_TAG);
    let decoded = SchemaManifest::decode_frame(&frame).unwrap().unwrap();
    assert_eq!(decoded, manifest);
    assert!(SchemaManifest::decode_frame(&[0, 1, 2]).unwrap().is_none());
}

#[test]
fn rejects_invalid_and_trailing_bytes() {
    let manifest = SchemaManifest::from_schema(&Schema::builtin());
    let mut bytes = manifest.encode().unwrap();
    bytes.push(0);
    assert!(SchemaManifest::decode(&bytes).is_err());
    assert!(SchemaManifest::decode(&[]).is_err());
    assert!(SchemaManifest::decode(&vec![0; MAX_MANIFEST_BYTES + 1]).is_err());
}

#[test]
fn rejects_dollar_prefixed_names_and_ignores_them_on_merge() {
    let bad = SchemaManifest {
        protocol_version: SYNC_PROTOCOL_VERSION,
        marks: vec![MarkManifest {
            name: "$atom".into(),
            expand: Expand::None,
        }],
        blocks: Vec::new(),
        inlines: Vec::new(),
    };
    assert!(bad.encode().is_err());

    // Craft a raw payload containing `$atom` as a mark name to verify decode rejects it.
    let mut raw = Vec::new();
    raw.extend(SYNC_PROTOCOL_VERSION.to_le_bytes());
    raw.extend(1u16.to_le_bytes());
    raw.extend(5u16.to_le_bytes());
    raw.extend(b"$atom");
    raw.push(3); // Expand::None
    raw.extend(0u16.to_le_bytes()); // blocks
    raw.extend(0u16.to_le_bytes()); // inlines
    assert!(SchemaManifest::decode(&raw).is_err());

    let (mut doc, _) = crate::test_support::build(blocks![p!["ab"]]);
    assert_eq!(doc.merge_foreign_marks(&bad), 0);

    let mut target = SchemaManifest {
        protocol_version: SYNC_PROTOCOL_VERSION,
        marks: Vec::new(),
        blocks: Vec::new(),
        inlines: Vec::new(),
    };
    assert!(!target.merge(&bad));
    assert!(target.marks.is_empty());
}

#[test]
fn merge_stays_within_entry_and_byte_limits() {
    let mut base = SchemaManifest {
        protocol_version: SYNC_PROTOCOL_VERSION,
        marks: Vec::new(),
        blocks: Vec::new(),
        inlines: Vec::new(),
    };

    // Exceed MAX_ENTRIES per section with short names.
    let many_marks = SchemaManifest {
        protocol_version: SYNC_PROTOCOL_VERSION,
        marks: (0..MAX_ENTRIES + 50)
            .map(|i| MarkManifest {
                name: format!("m{i}"),
                expand: Expand::After,
            })
            .collect(),
        blocks: (0..MAX_ENTRIES + 50)
            .map(|i| BlockManifest {
                name: format!("b{i}"),
                content: Content::Inline,
                role: Role::Text,
            })
            .collect(),
        inlines: (0..MAX_ENTRIES + 50).map(|i| format!("i{i}")).collect(),
    };
    assert!(base.merge(&many_marks));
    assert_eq!(base.marks.len(), MAX_ENTRIES);
    assert!(base.blocks.len() <= MAX_ENTRIES);
    assert!(base.inlines.len() <= MAX_ENTRIES);
    let encoded = base.encode().unwrap();
    assert!(encoded.len() <= MAX_MANIFEST_BYTES);

    // Exceed MAX_MANIFEST_BYTES using long valid names across sections.
    let mut byte_capped = SchemaManifest {
        protocol_version: SYNC_PROTOCOL_VERSION,
        marks: Vec::new(),
        blocks: Vec::new(),
        inlines: Vec::new(),
    };
    let large = SchemaManifest {
        protocol_version: SYNC_PROTOCOL_VERSION,
        marks: (0..200)
            .map(|i| MarkManifest {
                name: format!("mark_{i:03}_{}", "x".repeat(110)),
                expand: Expand::Both,
            })
            .collect(),
        blocks: (0..200)
            .map(|i| BlockManifest {
                name: format!("block_{i:03}_{}", "y".repeat(110)),
                content: Content::Inline,
                role: Role::Text,
            })
            .collect(),
        inlines: (0..200)
            .map(|i| format!("inline_{i:03}_{}", "z".repeat(110)))
            .collect(),
    };
    assert!(byte_capped.merge(&large));
    let encoded = byte_capped.encode().unwrap();
    assert!(encoded.len() <= MAX_MANIFEST_BYTES);
    assert_eq!(SchemaManifest::decode(&encoded).unwrap(), byte_capped);
    // Re-merging adds nothing once capped.
    assert!(!byte_capped.merge(&large));
}

#[test]
fn merge_foreign_marks_updates_expand_without_overriding_local() {
    let (mut doc, _) = crate::test_support::build(blocks![p!["ab"]]);
    let block = doc.blocks()[0];
    let peer_schema = Schema::builtin()
        .mark(MarkSpec::new("highlight", Expand::After).with_value())
        .mark(MarkSpec::new("bold", Expand::None))
        .block(BlockSpec::new("diagram", Content::Inline).with_role(Role::Code));
    let peer_manifest = SchemaManifest::from_schema(&peer_schema);

    let diff = doc.schema_diff(&peer_manifest);
    assert_eq!(diff.unknown_marks, ["highlight"]);
    assert_eq!(diff.unknown_blocks, ["diagram"]);

    // First mark the text with a foreign mark through raw Loro before learning its expand rule.
    doc.raw_text(block)
        .unwrap()
        .mark(0..2, "highlight", "yellow")
        .unwrap();
    doc.commit();

    assert_eq!(doc.merge_foreign_marks(&peer_manifest), 1);
    // Re-merging the same manifest is a no-op.
    assert_eq!(doc.merge_foreign_marks(&peer_manifest), 0);
    // Local mark `bold` keeps its local Expand::After rule.
    assert_eq!(
        doc.schema().mark_spec("bold").unwrap().expand(),
        Expand::After
    );

    let mut editor = Editor::new(doc);
    editor
        .set_selection(Some(Selection::caret(Pos::new(block, 2))))
        .unwrap();
    editor.insert_text("c").unwrap();
    let spans = editor.document().spans(block).unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].text, "abc");
    assert_eq!(spans[0].marks.get("highlight"), Some(&"yellow".into()));
}

#[test]
fn capability_header_matching() {
    assert!(header_has_capability(
        "schema-manifest",
        SYNC_CAP_SCHEMA_MANIFEST
    ));
    assert!(header_has_capability(
        "foo, Schema-Manifest , bar",
        SYNC_CAP_SCHEMA_MANIFEST
    ));
    assert!(!header_has_capability("foo, bar", SYNC_CAP_SCHEMA_MANIFEST));
}
