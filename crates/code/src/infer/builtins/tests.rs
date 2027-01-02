use super::*;

#[test]
fn lookup_member_parses_rust_and_ts_return_types_past_params() {
    let (_, ret) = lookup_member(LangFamily::Rust, "&str", "contains").unwrap();
    assert_eq!(ret, "bool");
    let (_, ret) = lookup_member(LangFamily::Rust, "Vec<i32>", "push").unwrap();
    assert_eq!(ret, "()");
    let (_, ret) = lookup_member(LangFamily::TsJs, "string[]", "filter").unwrap();
    assert_eq!(ret, "string[]");
}

#[test]
fn string_and_char_literal_inference_avoids_multi_literal_misclassification() {
    let symbols = HashMap::new();
    assert_eq!(
        infer_expr_type(LangFamily::TsJs, "\"a\" === \"b\"", true, &symbols),
        None
    );
    assert_eq!(
        infer_expr_type(LangFamily::TsJs, "\"a\\\"b\"", true, &symbols),
        Some("\"a\\\"b\"".to_owned())
    );
    assert_eq!(
        widen_literal(LangFamily::TsJs, "\"a\" + \"b\""),
        "\"a\" + \"b\""
    );
    assert_eq!(
        infer_expr_type(LangFamily::Rust, "'\\\\'", false, &symbols),
        Some("char".to_owned())
    );
    assert_eq!(
        infer_expr_type(LangFamily::Rust, "'🦀'", false, &symbols),
        Some("char".to_owned())
    );
    assert_eq!(
        infer_expr_type(LangFamily::Rust, "\"hi\"", false, &symbols),
        Some("&'static str".to_owned())
    );
}

#[test]
fn arrow_inference_ignores_nested_callbacks_and_non_arrow_lhs() {
    let mut symbols = HashMap::new();
    symbols.insert(
        "items".to_owned(),
        SymbolInfo {
            kind: CompletionKind::Variable,
            signature: "const items: string[]".to_owned(),
            ty: Some("string[]".to_owned()),
            return_type: None,
            docs: None,
        },
    );
    assert_eq!(
        infer_expr_type(
            LangFamily::TsJs,
            "items.filter(s => s.length > 0)",
            false,
            &symbols
        ),
        Some("string[]".to_owned())
    );
    assert_eq!(
        infer_expr_type(
            LangFamily::TsJs,
            "items.filter((s) => s.length > 0)",
            false,
            &symbols
        ),
        Some("string[]".to_owned())
    );
    assert_eq!(
        infer_expr_type(LangFamily::TsJs, "(a: number) => 1", false, &symbols),
        Some("(a: number) => number".to_owned())
    );
    assert_eq!(
        infer_expr_type(
            LangFamily::TsJs,
            "async (s: string) => \"ok\"",
            false,
            &symbols
        ),
        Some("(s: string) => string".to_owned())
    );
    assert_eq!(
        infer_expr_type(LangFamily::TsJs, "(a) + (b) => 1", false, &symbols),
        None
    );
}

#[test]
fn infer_expr_type_caps_deep_recursion() {
    let symbols = HashMap::new();
    let deep_await = format!("{}1", "await ".repeat(200));
    assert_eq!(
        infer_expr_type(LangFamily::TsJs, &deep_await, false, &symbols),
        None
    );
    let deep_array = format!("{}1{}", "[".repeat(200), "]".repeat(200));
    assert!(infer_expr_type(LangFamily::TsJs, &deep_array, false, &symbols).is_some());
}
