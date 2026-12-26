use lotype_core::{Document, Schema};
use lotype_math::{
    BLOCK_TYPE, block_tex, extend_schema, to_svg, to_svg_display, typeset, validate,
};

#[test]
fn typesets_external_latex_fixtures_and_round_trips_markdown() {
    let fixtures = [
        (
            "gauss_integral.tex",
            include_str!("fixtures/gauss_integral.tex"),
            true,
            false,
        ),
        (
            "maxwell_aligned.tex",
            include_str!("fixtures/maxwell_aligned.tex"),
            false,
            false,
        ),
        (
            "bayes_theorem.tex",
            include_str!("fixtures/bayes_theorem.tex"),
            false,
            true,
        ),
        (
            "quadratic.tex",
            include_str!("fixtures/quadratic.tex"),
            false,
            true,
        ),
    ];
    let schema = extend_schema(Schema::builtin());

    for (name, raw, expect_tag, check_inline) in fixtures {
        let tex = raw.trim();
        validate(tex, true).unwrap_or_else(|e| panic!("{name}: {e:?}"));

        let display = typeset(tex, true).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(display.width > 0.0 && display.height > 0.0, "{name}");
        if expect_tag {
            assert!(display.tag.is_some(), "{name} should expose \\tag");
        }

        let display_svg = to_svg_display(tex, 16.0, "#111827", 24.0)
            .unwrap_or_else(|e| panic!("{name} svg: {e:?}"));
        assert!(
            display_svg.starts_with("<svg ") && display_svg.ends_with("</svg>"),
            "{name}"
        );

        if check_inline {
            let inline_svg =
                to_svg(tex, false, 16.0, "#111827").unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert!(
                inline_svg.starts_with("<svg ") && inline_svg.ends_with("</svg>"),
                "{name}"
            );
        }

        let fenced = format!("```math\n{tex}\n```\n");
        let mut doc = Document::new(schema.clone());
        let ids = doc.insert_markdown(None, 0, &fenced).unwrap();
        assert_eq!(ids.len(), 1, "{name}");
        assert_eq!(doc.block_type(ids[0]).unwrap(), BLOCK_TYPE, "{name}");
        assert_eq!(block_tex(&doc, ids[0]).as_deref(), Some(tex), "{name}");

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
            block_tex(&round_tripped, rt_ids[0]).as_deref(),
            Some(tex),
            "{name}"
        );
    }
}
