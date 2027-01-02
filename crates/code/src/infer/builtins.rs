//! Built-in language member tables and expression type inference helpers.

use std::collections::HashMap;

use crate::analyzer::{CompletionItem, CompletionKind};
use crate::infer::SymbolInfo;
use crate::infer::decls::{find_call_open_paren, find_matching_paren};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LangFamily {
    TsJs,
    Rust,
    Python,
    Go,
    Other,
}

impl LangFamily {
    pub(super) fn of(canonical: &str) -> Self {
        match canonical {
            "typescript" | "tsx" | "javascript" => Self::TsJs,
            "rust" => Self::Rust,
            "python" => Self::Python,
            "go" => Self::Go,
            _ => Self::Other,
        }
    }
}

const MAX_INFER_DEPTH: usize = 32;

/// Infers the type of an expression `expr` using known `symbols` and language rules.
pub(super) fn infer_expr_type(
    family: LangFamily,
    expr: &str,
    is_const: bool,
    symbols: &HashMap<String, SymbolInfo>,
) -> Option<String> {
    infer_expr_type_inner(family, expr, is_const, symbols, 0)
}

fn infer_expr_type_inner(
    family: LangFamily,
    expr: &str,
    is_const: bool,
    symbols: &HashMap<String, SymbolInfo>,
    depth: usize,
) -> Option<String> {
    if depth >= MAX_INFER_DEPTH {
        return None;
    }
    let expr = expr.trim().trim_end_matches(';').trim();
    if expr.is_empty() {
        return None;
    }
    if let Some(awaited) = expr.strip_prefix("await ") {
        let inner = infer_expr_type_inner(family, awaited, false, symbols, depth + 1)?;
        if let Some(unwrapped) = inner
            .strip_prefix("Promise<")
            .and_then(|s| s.strip_suffix('>'))
        {
            return Some(unwrapped.to_owned());
        }
        return Some(inner);
    }
    // Rust char literals (`'a'`, `'\\'`, `'\u{1F600}'`).
    if family == LangFamily::Rust
        && expr.starts_with('\'')
        && rust_char_literal_end(expr, 0) == Some(expr.len())
    {
        return Some("char".to_owned());
    }
    // String literals.
    if is_single_quoted_literal(expr, '"')
        || (family != LangFamily::Rust
            && (is_single_quoted_literal(expr, '\'') || is_single_quoted_literal(expr, '`')))
    {
        return Some(match family {
            LangFamily::TsJs if is_const && !expr.starts_with('`') => expr.to_owned(),
            LangFamily::TsJs => "string".to_owned(),
            LangFamily::Rust => "&'static str".to_owned(),
            LangFamily::Python => "str".to_owned(),
            LangFamily::Go => "string".to_owned(),
            LangFamily::Other => "string".to_owned(),
        });
    }
    // Booleans.
    if matches!(expr, "true" | "false") {
        return Some(match family {
            LangFamily::TsJs if is_const => expr.to_owned(),
            LangFamily::TsJs => "boolean".to_owned(),
            LangFamily::Rust | LangFamily::Go => "bool".to_owned(),
            LangFamily::Python => "bool".to_owned(),
            LangFamily::Other => "bool".to_owned(),
        });
    }
    if matches!(expr, "True" | "False") && family == LangFamily::Python {
        return Some("bool".to_owned());
    }
    // Numeric literals.
    if let Some(num_ty) = infer_number_literal(family, expr, is_const) {
        return Some(num_ty);
    }
    // Rust `vec![...]` macro.
    if family == LangFamily::Rust
        && let Some(inner) = expr.strip_prefix("vec![").and_then(|s| s.strip_suffix(']'))
    {
        let elem = inner
            .split(',')
            .next()
            .and_then(|first| infer_expr_type_inner(family, first, false, symbols, depth + 1))
            .unwrap_or_else(|| "_".to_owned());
        return Some(format!("Vec<{elem}>"));
    }
    // Array / list literals `[a, b]`.
    if let Some(inner) = expr.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let items: Vec<&str> = split_top_level(family, inner, ',');
        let elem = items
            .first()
            .and_then(|first| infer_expr_type_inner(family, first, false, symbols, depth + 1))
            .map(|ty| widen_literal(family, &ty))
            .unwrap_or_else(|| "unknown".to_owned());
        return Some(match family {
            LangFamily::TsJs => format!("{elem}[]"),
            LangFamily::Rust => format!("[{elem}; {}]", items.len()),
            LangFamily::Python => format!("list[{elem}]"),
            _ => format!("{elem}[]"),
        });
    }
    // Object literal `{ a: 1, b: "x" }` in TS/JS.
    if family == LangFamily::TsJs
        && let Some(inner) = expr.strip_prefix('{').and_then(|s| s.strip_suffix('}'))
    {
        let mut fields = Vec::new();
        for part in split_top_level(family, inner, ',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((k, v)) = part.split_once(':') {
                let fty = infer_expr_type_inner(family, v, false, symbols, depth + 1)
                    .map(|ty| widen_literal(family, &ty))
                    .unwrap_or_else(|| "unknown".to_owned());
                fields.push(format!("{}: {fty}", k.trim()));
            }
        }
        if !fields.is_empty() {
            return Some(format!("{{ {} }}", fields.join("; ")));
        }
    }
    // Arrow function `(a: number) => expr` in TS/JS.
    if family == LangFamily::TsJs
        && let Some((params, body)) = find_top_level_arrow(family, expr)
    {
        let ret = infer_expr_type_inner(family, body, false, symbols, depth + 1)
            .map(|ty| widen_literal(family, &ty))
            .unwrap_or_else(|| "void".to_owned());
        let formatted_params = if params.starts_with('(') {
            params.to_owned()
        } else {
            format!("({params}: unknown)")
        };
        return Some(format!("{formatted_params} => {ret}"));
    }
    // Direct symbol lookup.
    if let Some(sym) = symbols.get(expr) {
        return sym.ty.clone();
    }
    // Function or method call `callee(...)`.
    if let Some(open) = find_call_open_paren(family, expr) {
        let callee = expr[..open].trim();
        if let Some(sym) = symbols.get(callee) {
            return sym.return_type.clone().or_else(|| sym.ty.clone());
        }
        if let Some((recv, method)) = callee.rsplit_once('.')
            && let Some(recv_ty) = infer_expr_type_inner(family, recv, false, symbols, depth + 1)
            && let Some((_, ret)) = lookup_member(family, &recv_ty, method.trim())
        {
            return Some(ret);
        }
        if family == LangFamily::Rust && matches!(callee, "String::from" | "format!") {
            return Some("String".to_owned());
        }
    }
    // Property access `recv.prop`.
    if let Some((recv, prop)) = expr.rsplit_once('.') {
        let prop = prop.trim();
        if let Some(recv_ty) = infer_expr_type_inner(family, recv, false, symbols, depth + 1)
            && let Some((_, ty)) = lookup_member(family, &recv_ty, prop)
        {
            return Some(ty);
        }
    }
    None
}

fn is_single_quoted_literal(expr: &str, quote: char) -> bool {
    let mut chars = expr.char_indices();
    let Some((_, first)) = chars.next() else {
        return false;
    };
    if first != quote {
        return false;
    }
    let mut escaped = false;
    for (idx, ch) in chars {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            return idx + ch.len_utf8() == expr.len();
        }
    }
    false
}

pub(super) fn widen_literal(family: LangFamily, ty: &str) -> String {
    if family != LangFamily::TsJs {
        return ty.to_owned();
    }
    if is_single_quoted_literal(ty, '"')
        || is_single_quoted_literal(ty, '\'')
        || is_single_quoted_literal(ty, '`')
    {
        return "string".to_owned();
    }
    if matches!(ty, "true" | "false") {
        return "boolean".to_owned();
    }
    if ty.parse::<f64>().is_ok() {
        return "number".to_owned();
    }
    ty.to_owned()
}

fn infer_number_literal(family: LangFamily, expr: &str, is_const: bool) -> Option<String> {
    if family == LangFamily::Rust {
        for suffix in [
            "usize", "isize", "u64", "u32", "u16", "u8", "i64", "i32", "i16", "i8", "f64", "f32",
        ] {
            if let Some(num) = expr.strip_suffix(suffix) {
                let clean = num.trim_end_matches('_');
                if !clean.is_empty() && clean.chars().all(|c| c.is_ascii_digit() || c == '.') {
                    return Some(suffix.to_owned());
                }
            }
        }
    }
    let clean: String = expr.chars().filter(|&c| c != '_').collect();
    if clean.is_empty() {
        return None;
    }
    if clean.chars().all(|c| c.is_ascii_digit()) {
        return Some(match family {
            LangFamily::TsJs if is_const => expr.to_owned(),
            LangFamily::TsJs => "number".to_owned(),
            LangFamily::Rust => "i32".to_owned(),
            LangFamily::Python | LangFamily::Go => "int".to_owned(),
            LangFamily::Other => "number".to_owned(),
        });
    }
    if clean.contains('.') && clean.parse::<f64>().is_ok() {
        return Some(match family {
            LangFamily::TsJs if is_const => expr.to_owned(),
            LangFamily::TsJs => "number".to_owned(),
            LangFamily::Rust => "f64".to_owned(),
            LangFamily::Python => "float".to_owned(),
            LangFamily::Go => "float64".to_owned(),
            LangFamily::Other => "number".to_owned(),
        });
    }
    None
}

/// If `s[quote_idx..]` begins a Rust character literal (such as `'a'`, `'\n'`,
/// `'\\'`, `'\''`, or `'\u{1F600}'`), returns the byte index right after its
/// closing `'`. Returns `None` for Rust lifetimes and loop labels (`'a`, `'static`).
pub(super) fn rust_char_literal_end(s: &str, quote_idx: usize) -> Option<usize> {
    let rest = s.get(quote_idx + 1..)?;
    let mut chars = rest.char_indices();
    let (_, first) = chars.next()?;
    if first == '\'' {
        return None;
    }
    if first == '\\' {
        let _ = chars.next()?;
        for (rel, ch) in chars {
            if ch == '\'' {
                return Some(quote_idx + 1 + rel + 1);
            }
            if rel > 12 || ch == '\n' {
                return None;
            }
        }
        return None;
    }
    match chars.next() {
        Some((rel, '\'')) => Some(quote_idx + 1 + rel + 1),
        _ => None,
    }
}

pub(super) fn split_top_level(family: LangFamily, input: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let mut in_quote: Option<char> = None;
    let bytes = input.as_bytes();
    let mut chars = input.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if let Some(q) = in_quote {
            if ch == '\\' {
                let _ = chars.next();
                continue;
            }
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        if ch == '\'' && family == LangFamily::Rust {
            if let Some(end) = rust_char_literal_end(input, idx) {
                for (next_idx, _) in chars.by_ref() {
                    if next_idx + 1 >= end {
                        break;
                    }
                }
            }
            continue;
        }
        match ch {
            '"' | '\'' | '`' => in_quote = Some(ch),
            '(' | '[' | '{' | '<' => depth += 1,
            '>' => {
                let is_arrow = idx > 0 && matches!(bytes[idx - 1], b'=' | b'-');
                if !is_arrow {
                    depth = (depth - 1).max(0);
                }
            }
            ')' | ']' | '}' => depth = (depth - 1).max(0),
            c if c == sep && depth == 0 => {
                parts.push(input[start..idx].trim());
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

/// Returns `(full_signature, result_type)` for built-in members on `receiver_ty`.
pub(super) fn lookup_member(
    family: LangFamily,
    receiver_ty: &str,
    member: &str,
) -> Option<(String, String)> {
    for item in builtin_members_for_type(family, receiver_ty) {
        if item.label == member {
            let detail = item.detail.unwrap_or_else(|| "unknown".to_owned());
            let tail = if item.kind == CompletionKind::Function
                && detail.starts_with('(')
                && let Some(close) = find_matching_paren(family, &detail, 0)
            {
                &detail[close + 1..]
            } else {
                detail.as_str()
            };
            let ret = tail
                .rsplit_once("->")
                .or_else(|| tail.rsplit_once(':'))
                .map_or_else(|| detail.clone(), |(_, r)| r.trim().to_owned());
            let prefix = match item.kind {
                CompletionKind::Function => "(method)",
                _ => "(property)",
            };
            return Some((format!("{prefix} {member}{detail}"), ret));
        }
    }
    None
}

/// Built-in member completions for primitive and collection types.
pub(super) fn builtin_members_for_type(family: LangFamily, raw_ty: &str) -> Vec<CompletionItem> {
    let ty = widen_literal(family, raw_ty.trim());
    // Parse inline TS object type `{ id: number; name: string }`.
    if let Some(inner) = ty.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        return inner
            .split(';')
            .filter_map(|field| {
                let (name, fty) = field.trim().split_once(':')?;
                Some(CompletionItem {
                    label: name.trim().to_owned(),
                    kind: CompletionKind::Property,
                    detail: Some(format!(": {}", fty.trim())),
                })
            })
            .collect();
    }
    match family {
        LangFamily::TsJs => {
            if ty == "string" {
                return vec![
                    prop("length", ": number"),
                    method("slice", "(start?: number, end?: number): string"),
                    method("split", "(separator: string): string[]"),
                    method("trim", "(): string"),
                    method("toUpperCase", "(): string"),
                    method("toLowerCase", "(): string"),
                    method("includes", "(searchString: string): boolean"),
                    method("startsWith", "(searchString: string): boolean"),
                    method(
                        "replace",
                        "(searchValue: string, replaceValue: string): string",
                    ),
                ];
            }
            if ty == "number" {
                return vec![
                    method("toFixed", "(fractionDigits?: number): string"),
                    method("toString", "(radix?: number): string"),
                    method("toPrecision", "(precision?: number): string"),
                    method("valueOf", "(): number"),
                ];
            }
            if let Some(elem) = ty.strip_suffix("[]") {
                return vec![
                    prop("length", ": number"),
                    method("map", &format!("<U>(fn: (item: {elem}) => U): U[]")),
                    method(
                        "filter",
                        &format!("(fn: (item: {elem}) => boolean): {elem}[]"),
                    ),
                    method(
                        "find",
                        &format!("(fn: (item: {elem}) => boolean): {elem} | undefined"),
                    ),
                    method("push", &format!("(...items: {elem}[]): number")),
                    method(
                        "slice",
                        &format!("(start?: number, end?: number): {elem}[]"),
                    ),
                    method("join", "(separator?: string): string"),
                    method("some", &format!("(fn: (item: {elem}) => boolean): boolean")),
                    method(
                        "every",
                        &format!("(fn: (item: {elem}) => boolean): boolean"),
                    ),
                ];
            }
            Vec::new()
        }
        LangFamily::Rust => {
            if matches!(ty.as_str(), "&str" | "&'static str" | "String") {
                return vec![
                    method("len", "(&self) -> usize"),
                    method("is_empty", "(&self) -> bool"),
                    method("trim", "(&self) -> &str"),
                    method("contains", "(&self, pat: &str) -> bool"),
                    method("starts_with", "(&self, pat: &str) -> bool"),
                    method("lines", "(&self) -> Lines<'_>"),
                    method("to_owned", "(&self) -> String"),
                ];
            }
            if ty.starts_with("Vec<") || ty.starts_with('[') {
                return vec![
                    method("len", "(&self) -> usize"),
                    method("is_empty", "(&self) -> bool"),
                    method("iter", "(&self) -> Iter<'_, T>"),
                    method("push", "(&mut self, value: T) -> ()"),
                    method("first", "(&self) -> Option<&T>"),
                    method("last", "(&self) -> Option<&T>"),
                ];
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

pub(super) fn language_keywords(family: LangFamily) -> &'static [&'static str] {
    match family {
        LangFamily::TsJs => &[
            "const",
            "let",
            "function",
            "interface",
            "type",
            "return",
            "async",
            "await",
            "export",
            "import",
        ],
        LangFamily::Rust => &[
            "let", "fn", "pub", "struct", "enum", "impl", "match", "return", "async", "await",
        ],
        LangFamily::Python => &["def", "class", "return", "async", "await", "import", "from"],
        LangFamily::Go => &[
            "func",
            "type",
            "struct",
            "interface",
            "return",
            "defer",
            "go",
        ],
        LangFamily::Other => &[],
    }
}

fn prop(name: &str, detail: &str) -> CompletionItem {
    CompletionItem {
        label: name.to_owned(),
        kind: CompletionKind::Property,
        detail: Some(detail.to_owned()),
    }
}

fn method(name: &str, detail: &str) -> CompletionItem {
    CompletionItem {
        label: name.to_owned(),
        kind: CompletionKind::Function,
        detail: Some(detail.to_owned()),
    }
}

fn find_top_level_arrow(family: LangFamily, expr: &str) -> Option<(&str, &str)> {
    let (mut paren, mut bracket, mut brace) = (0usize, 0usize, 0usize);
    let mut quote: Option<char> = None;
    let mut chars = expr.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if let Some(q) = quote {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' | '`' => quote = Some(ch),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            '{' => brace += 1,
            '}' => brace = brace.saturating_sub(1),
            '=' if paren == 0
                && bracket == 0
                && brace == 0
                && chars.peek().is_some_and(|&(_, next)| next == '>') =>
            {
                let lhs = expr[..idx].trim();
                let rhs = expr[idx + 2..].trim();
                let params = lhs.strip_prefix("async ").map_or(lhs, str::trim_start);
                let balanced_parens = params.starts_with('(')
                    && find_matching_paren(family, params, 0) == Some(params.len() - 1);
                let ident = !params.is_empty()
                    && params
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
                return (balanced_parens || ident).then_some((params, rhs));
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests;
