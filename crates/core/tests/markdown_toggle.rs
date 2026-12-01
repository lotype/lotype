use lotype_core::test_support::outline;
use lotype_core::{BlockSpec, Content, Document, Schema, Span};

fn read(markdown: &str) -> Document {
    let mut doc = Document::new(Schema::builtin());
    doc.insert_markdown(None, 0, markdown).unwrap();
    doc
}

fn shown(doc: &Document) -> String {
    outline(doc, None)
}

fn rich(block_type: &str, text: &str) -> Document {
    let mut doc = Document::new(Schema::builtin());
    let block = doc.insert_block(None, 0, block_type).unwrap();
    let span = Span::new(text, Default::default());
    doc.insert_spans(block, 0, &[span]).unwrap();
    doc
}

fn marked(doc: &Document) -> Vec<(String, Vec<Span>)> {
    doc.blocks()
        .into_iter()
        .map(|block| {
            (
                doc.block_type(block).unwrap(),
                doc.spans(block).unwrap_or_default(),
            )
        })
        .collect()
}

#[test]
fn toggle_list_items_round_trip_without_confusing_bullets_or_links() {
    for markdown in [
        "- [>] Question\n\n  Answer paragraph.\n",
        "- [>] **Bold** title\n  - nested bullet\n  - [>] nested toggle\n    - deep item\n",
        "> - [>] Quoted toggle\n>   - child\n",
        "- [>]\n  ---\n",
    ] {
        let doc = read(markdown);
        let back = read(&doc.to_markdown());
        assert_eq!(
            shown(&back),
            shown(&doc),
            "markdown:\n{}",
            doc.to_markdown()
        );
        assert_eq!(
            marked(&back),
            marked(&doc),
            "markdown:\n{}",
            doc.to_markdown()
        );
    }

    // Empty toggle alone and via markdown_blocks trailing-space form.
    assert_eq!(shown(&read("- [>]")), "toggle_list_item \"\"\n");
    assert_eq!(shown(&read("- [>] ")), "toggle_list_item \"\"\n");

    // Soft break immediately after `[>]` does not prepend a stray leading space.
    assert_eq!(
        shown(&read("- [>]\n  Title on next line")),
        "toggle_list_item \"Title on next line\"\n"
    );

    // A real bullet item whose text literally starts with `[>]` stays a bullet on round-trip.
    for literal in ["[>] not a toggle", "[>]"] {
        let doc = rich("bullet_list_item", literal);
        let back = read(&doc.to_markdown());
        assert_eq!(shown(&back), shown(&doc), "{:?}", doc.to_markdown());
    }

    // A toggle whose text itself starts with `[>]` also preserves its literal text.
    let nested_literal = rich("toggle_list_item", "[>] literal");
    let back = read(&nested_literal.to_markdown());
    assert_eq!(
        shown(&back),
        shown(&nested_literal),
        "{:?}",
        nested_literal.to_markdown()
    );

    // Inline and reference links labeled `>` inside bullets are not misread as toggles.
    assert_eq!(
        shown(&read("- [>](https://example.com)")),
        "bullet_list_item \"[link=https://example.com|>]\"\n"
    );
    assert_eq!(
        shown(&read("- [>]\n\n[>]: https://example.com")),
        "bullet_list_item \"[link=https://example.com|>]\"\n"
    );

    // Indented code blocks inside bullet items keep their `[>]` text and stay bullets.
    for (indented, expected) in [
        (
            "-     [>] code",
            "bullet_list_item \"\"\n  code_block \"[>] code\"\n",
        ),
        (
            "-\t\t[>] code",
            "bullet_list_item \"\"\n  code_block \"  [>] code\"\n",
        ),
    ] {
        assert_eq!(shown(&read(indented)), expected, "{indented:?}");
    }

    // A schema without `toggle_list_item` leaves `[>]` text untouched.
    let schema = Schema::new()
        .with_text_block("paragraph")
        .block(BlockSpec::new("paragraph", Content::Inline))
        .block(BlockSpec::new("bullet_list_item", Content::Inline));
    let mut custom = Document::new(schema);
    let ids = custom.insert_markdown(None, 0, "- [>] keep").unwrap();
    assert_eq!(custom.block_type(ids[0]).unwrap(), "bullet_list_item");
    assert_eq!(custom.plain_text(ids[0]).unwrap(), "[>] keep");
}
