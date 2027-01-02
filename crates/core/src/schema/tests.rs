use super::*;

#[test]
fn builtin_specs() {
    let schema = Schema::builtin();
    let paragraph = schema.block_spec(block::PARAGRAPH).unwrap();
    assert_eq!(paragraph.content(), Content::Inline);
    assert!(paragraph.allows_children());

    let heading = schema.block_spec(block::HEADING).unwrap();
    assert!(!heading.allows_children());

    let alert = schema.block_spec(block::ALERT).unwrap();
    assert_eq!(alert.content(), Content::None);
    assert!(alert.allows_children());

    let bold = schema.mark_spec("bold").unwrap();
    assert_eq!(bold.expand(), Expand::After);
    assert!(!bold.requires_value());

    let link = schema.mark_spec("link").unwrap();
    assert_eq!(link.expand(), Expand::None);
    assert!(link.requires_value());

    assert!(schema.block_spec("video").is_none());
}

#[test]
fn custom_spec_replaces_same_name() {
    let schema =
        Schema::builtin().block(BlockSpec::new(block::HEADING, Content::Inline).with_children());
    assert!(schema.block_spec(block::HEADING).unwrap().allows_children());
}

#[test]
fn inline_math_spec_follows_registration_order() {
    let plain: fn(&Atom) -> String = |_| String::new();
    let first = InlineSpec::new("first_math", plain).as_inline_math("tex");
    let updated = InlineSpec::new("first_math", plain)
        .as_inline_math("latex")
        .with_hint("updated math (`$...$`)");
    let schema = Schema::builtin()
        .inline(first.with_hint("first math (`$...$`)"))
        .inline(InlineSpec::new("second_math", plain).as_inline_math("src"))
        .inline(updated);
    let names: Vec<_> = schema.inline_specs().map(InlineSpec::name).collect();
    assert_eq!(names, ["first_math", "second_math"]);
    let (spec, attr) = schema.inline_math_spec().unwrap();
    assert_eq!((spec.name(), attr), ("first_math", "latex"));
    assert_eq!(spec.hint(), Some("updated math (`$...$`)"));
}
