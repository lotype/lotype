use lotype_core::{Document, Editor, Pos, Schema, Selection, block};
use lotype_diagram::{
    BLOCK_TYPE, Code, Colors, DiagramOptions, FENCE_TAG, Kind, allows_selection_toolbar,
    block_source, detect_type, extend_schema, format_fenced_mermaid, is_diagram_selection,
    kind_label, render_svg, render_svg_with, slash_item, supports, validate, validate_with,
};

#[test]
fn renders_major_mermaid_diagram_types() {
    let cases = [
        (Kind::Flowchart, "flowchart LR\n  A[Core] --> B[UI]"),
        (Kind::Sequence, "sequenceDiagram\n  Alice->>Bob: Hello"),
        (Kind::Class, "classDiagram\n  Animal <|-- Duck"),
        (Kind::State, "stateDiagram-v2\n  [*] --> Active"),
        (Kind::Er, "erDiagram\n  USER ||--o{ ORDER : places"),
        (
            Kind::Pie,
            "pie title Pets\n  \"Dogs\" : 60\n  \"Cats\" : 40",
        ),
        (
            Kind::Gantt,
            "gantt\n  title Plan\n  section Build\n  Core :a1, 2026-01-01, 5d",
        ),
        (Kind::GitGraph, "gitGraph\n  commit\n  branch dev\n  commit"),
        (Kind::Mindmap, "mindmap\n  root((Lotype))\n    Core\n    UI"),
        (Kind::Timeline, "timeline\n  2026 : Core : UI"),
    ];

    for (expected_kind, source) in cases {
        assert!(supports(source), "expected support for {expected_kind:?}");
        assert_eq!(detect_type(source), Some(expected_kind));
        assert_eq!(validate(source).unwrap(), expected_kind);
        assert!(!kind_label(expected_kind).is_empty());

        let drawing = render_svg(source).expect("diagram renders to svg");
        assert_eq!(drawing.kind, expected_kind);
        assert!(drawing.svg.starts_with("<svg"));
        assert!(drawing.svg.ends_with("</svg>"));
        assert!(drawing.width > 0.0 && drawing.height > 0.0);
    }
}

#[test]
fn static_colors_resolve_css_variables_and_color_mix() {
    let colors = Colors {
        bg: [255, 255, 255, 255],
        fg: [24, 24, 27, 255],
        muted: [113, 113, 122, 255],
        line: [39, 39, 42, 255],
        surface: [244, 244, 245, 255],
        surface_alt: [228, 228, 231, 255],
        border: [161, 161, 170, 255],
        accent: [37, 99, 235, 255],
        critical: [220, 38, 38, 255],
        series: [
            [37, 99, 235, 255],
            [22, 163, 74, 255],
            [234, 88, 12, 255],
            [147, 51, 234, 255],
            [219, 39, 119, 255],
            [8, 145, 178, 255],
            [202, 138, 4, 255],
            [100, 116, 139, 255],
        ],
    };
    let opts = DiagramOptions::new()
        .with_font_family("Helvetica Neue")
        .with_font_family_mono("Menlo")
        .with_colors(Some(colors));
    let drawing = render_svg_with(
        "flowchart LR\n  A --> B\n  B --> C",
        &opts,
        &lotype_diagram::Metrics,
    )
    .unwrap();
    assert!(!drawing.svg.contains("var(--bezel-"));
    assert!(!drawing.svg.contains("color-mix("));
}

#[test]
fn reports_structured_errors_and_enforces_limits() {
    let unsupported = validate("not a valid mermaid header").unwrap_err();
    assert_eq!(unsupported.code, Code::UnsupportedDiagram);
    assert!(!unsupported.headline().is_empty());

    let syntax = validate("flowchart LR\n  A -->").unwrap_err();
    assert_eq!(syntax.code, Code::Syntax);
    assert_eq!(syntax.kind, Some(Kind::Flowchart));
    assert!(!syntax.message.is_empty());

    let limited = validate_with(
        "flowchart LR\n  A --> B",
        &DiagramOptions::new().with_source_limit(8),
    )
    .unwrap_err();
    assert_eq!(limited.code, Code::Limit);

    let too_many_edges = validate_with(
        "flowchart LR\n  A & B & C --> D & E & F",
        &DiagramOptions::new().with_max_edges(2),
    )
    .unwrap_err();
    assert_eq!(too_many_edges.code, Code::Limit);
}

#[test]
fn formats_fenced_mermaid_safely_with_nested_backticks() {
    assert_eq!(
        format_fenced_mermaid("flowchart LR\n  A --> B\n"),
        "```mermaid\nflowchart LR\n  A --> B\n```"
    );
    assert_eq!(format_fenced_mermaid(""), "```mermaid\n```");
    assert_eq!(
        format_fenced_mermaid("flowchart LR\n  A[\"```code```\"] --> B"),
        "````mermaid\nflowchart LR\n  A[\"```code```\"] --> B\n````"
    );
}

#[test]
fn markdown_round_trip_and_block_source() {
    let schema = extend_schema(Schema::builtin());
    let md = "Intro\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\nOutro\n";
    let mut doc = Document::new(schema);
    let ids = doc.insert_markdown(None, 0, md).unwrap();
    assert_eq!(ids.len(), 3);
    assert_eq!(doc.block_type(ids[1]).unwrap(), BLOCK_TYPE);
    assert_eq!(
        block_source(&doc, ids[1]).as_deref(),
        Some("flowchart LR\n  A --> B")
    );
    assert_eq!(block_source(&doc, ids[0]), None);
    assert_eq!(doc.to_markdown(), md);

    let item = slash_item();
    assert_eq!(item.block_type, BLOCK_TYPE);
    assert!(item.aliases.contains(&FENCE_TAG.to_owned()));
}

#[test]
fn fenced_input_rule_creates_diagram_block_and_backspace_undoes_it() {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema);
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    let mut editor = Editor::new(doc);
    editor
        .set_selection(Some(Selection::caret(Pos::new(para, 0))))
        .unwrap();

    for ch in "```mermaid ".chars() {
        editor.insert_text(&ch.to_string()).unwrap();
    }
    assert_eq!(editor.document().block_type(para).unwrap(), BLOCK_TYPE);
    assert_eq!(editor.document().plain_text(para).unwrap(), "");

    editor.delete_backward().unwrap();
    assert_eq!(
        editor.document().block_type(para).unwrap(),
        block::PARAGRAPH
    );
    assert_eq!(editor.document().plain_text(para).unwrap(), "```mermaid ");
}

#[test]
fn paste_fenced_round_trips_diagram_and_preserves_surrounding_text() {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema);
    let para = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    doc.insert_text(para, 0, "beforeafter").unwrap();
    let mut editor = Editor::new(doc);
    editor
        .set_selection(Some(Selection::caret(Pos::new(para, 6))))
        .unwrap();

    let fenced = format_fenced_mermaid("sequenceDiagram\n  A->>B: ping");
    assert!(editor.paste_fenced(&fenced).unwrap());

    let top = editor.document().children(None).unwrap();
    assert_eq!(top.len(), 3);
    assert_eq!(editor.document().plain_text(top[0]).unwrap(), "before");
    assert_eq!(editor.document().block_type(top[1]).unwrap(), BLOCK_TYPE);
    assert_eq!(
        block_source(editor.document(), top[1]).as_deref(),
        Some("sequenceDiagram\n  A->>B: ping")
    );
    assert_eq!(editor.document().plain_text(top[2]).unwrap(), "after");
    assert_eq!(
        editor.selection(),
        Some(&Selection::caret(Pos::new(top[2], 0)))
    );

    // Non-registered code fence or plain prose is not intercepted.
    assert!(!editor.paste_fenced("```rust\nfn main() {}\n```").unwrap());
    assert!(!editor.paste_fenced("plain **text**").unwrap());

    // Inside a diagram block (`Role::Code`), paste_fenced defers to plain text.
    editor
        .set_selection(Some(Selection::caret(Pos::new(top[1], 0))))
        .unwrap();
    assert!(!editor.paste_fenced(&fenced).unwrap());
}

#[test]
fn paste_fenced_works_on_block_selection_and_paste_document_keeps_code_round_trip() {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema.clone());
    let ids = doc
        .insert_markdown(None, 0, "Intro\n\n```mermaid\nflowchart LR\n  A --> B\n```")
        .unwrap();
    let mut editor = Editor::new(doc);

    // Selecting the diagram as a whole block (as Done / Escape does) and pasting
    // inserts the fenced diagram right after it and is undoable in one step.
    editor
        .set_selection(Some(Selection::Blocks(vec![ids[1]])))
        .unwrap();
    let second_fenced = format_fenced_mermaid("sequenceDiagram\n  X->>Y: ok");
    assert!(editor.paste_fenced(&second_fenced).unwrap());
    let top = editor.document().children(None).unwrap();
    assert_eq!(top.len(), 3);
    assert_eq!(editor.document().block_type(top[2]).unwrap(), BLOCK_TYPE);
    assert_eq!(
        block_source(editor.document(), top[2]).as_deref(),
        Some("sequenceDiagram\n  X->>Y: ok")
    );
    assert_eq!(editor.selection(), Some(&Selection::Blocks(vec![top[2]])));
    assert!(editor.undo().unwrap());
    assert_eq!(editor.document().children(None).unwrap().len(), 2);

    // Pasting a document ending in a Role::Code block into an empty paragraph
    // must not leave a spurious trailing empty paragraph behind.
    let mut empty_doc = Document::new(schema);
    let empty_para = empty_doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
    let mut empty_ed = Editor::new(empty_doc);
    empty_ed
        .set_selection(Some(Selection::caret(Pos::new(empty_para, 0))))
        .unwrap();
    empty_ed
        .paste_markdown("Intro\n\n```mermaid\nflowchart LR\n  A --> B\n```")
        .unwrap();
    let pasted_top = empty_ed.document().children(None).unwrap();
    assert_eq!(pasted_top.len(), 2);
    assert_eq!(
        empty_ed.document().block_type(pasted_top[1]).unwrap(),
        BLOCK_TYPE
    );
}

#[test]
fn selection_toolbar_policy_hides_toolbar_in_diagrams() {
    let schema = extend_schema(Schema::builtin());
    let mut doc = Document::new(schema);
    let ids = doc
        .insert_markdown(None, 0, "Hello\n\n```mermaid\nflowchart LR\n  A --> B\n```")
        .unwrap();
    let para = ids[0];
    let diagram = ids[1];

    assert!(is_diagram_selection(
        &doc,
        Pos::new(diagram, 0),
        Pos::new(diagram, 9)
    ));
    assert!(!allows_selection_toolbar(
        &doc,
        Pos::new(diagram, 0),
        Pos::new(diagram, 9)
    ));
    assert!(allows_selection_toolbar(
        &doc,
        Pos::new(para, 0),
        Pos::new(para, 5)
    ));
    assert!(allows_selection_toolbar(
        &doc,
        Pos::new(para, 0),
        Pos::new(diagram, 5)
    ));
}

#[test]
fn renders_external_mermaid_fixtures_and_round_trips_markdown() {
    let fixtures = [
        (
            "architecture.mmd",
            Kind::Flowchart,
            include_str!("fixtures/architecture.mmd"),
        ),
        (
            "sequence.mmd",
            Kind::Sequence,
            include_str!("fixtures/sequence.mmd"),
        ),
        (
            "er_model.mmd",
            Kind::Er,
            include_str!("fixtures/er_model.mmd"),
        ),
        (
            "state_machine.mmd",
            Kind::State,
            include_str!("fixtures/state_machine.mmd"),
        ),
    ];
    let schema = extend_schema(Schema::builtin());

    for (name, expected_kind, raw) in fixtures {
        let source = raw.trim();
        assert_eq!(detect_type(source), Some(expected_kind), "{name}");
        assert_eq!(validate(source).unwrap(), expected_kind, "{name}");

        let drawing = render_svg(source).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_eq!(drawing.kind, expected_kind, "{name}");
        assert!(drawing.svg.starts_with("<svg"), "{name}");
        assert!(drawing.svg.ends_with("</svg>"), "{name}");
        assert!(drawing.width > 0.0 && drawing.height > 0.0, "{name}");

        let fenced = format_fenced_mermaid(source);
        let mut doc = Document::new(schema.clone());
        let ids = doc.insert_markdown(None, 0, &fenced).unwrap();
        assert_eq!(ids.len(), 1, "{name}");
        assert_eq!(doc.block_type(ids[0]).unwrap(), BLOCK_TYPE, "{name}");
        assert_eq!(
            block_source(&doc, ids[0]).as_deref(),
            Some(source),
            "{name}"
        );

        let exported = doc.to_markdown();
        let mut round_tripped = Document::new(schema.clone());
        let rt_ids = round_tripped.insert_markdown(None, 0, &exported).unwrap();
        assert_eq!(rt_ids.len(), 1, "{name}");
        assert_eq!(
            round_tripped.block_type(rt_ids[0]).unwrap(),
            BLOCK_TYPE,
            "{name}"
        );
        assert_eq!(
            block_source(&round_tripped, rt_ids[0]).as_deref(),
            Some(source),
            "{name}"
        );
    }
}
