# lotype-code

[![Crates.io](https://img.shields.io/crates/v/lotype-code.svg)](https://crates.io/crates/lotype-code)
[![docs.rs](https://docs.rs/lotype-code/badge.svg)](https://docs.rs/lotype-code)
[![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Rich code block metadata, Twoslash annotations, built-in & stdio LSP semantic analysis, and an optional Tree-sitter GPUI view for [Lotype](https://github.com/lotype/lotype) documents.

## Capabilities

- **Fence metadata & line markers**: parses language aliases, titles (`title="src/lib.rs"`), highlighted line ranges (`{1,3-5}`), inline diff/focus/severity tags (`[!code ++]`, `[!code --]`, `[!code focus]`, `[!code error]`), and cut regions (`---cut---`).
- **Twoslash directives**: supports `^?` hover type callouts, `^|` completion callouts, `@errors`, `@noErrors`, and `@filename` virtual multi-file snippets, plus `clean_copy_text` for stripping hidden directives when copying.
- **Semantic analyzers**: zero-latency in-memory `BuiltInAnalyzer` out of the box, plus `LspAnalyzer` (`stdio` JSON-RPC 2.0) for external language servers (`typescript-language-server`, `rust-analyzer`, `deno lsp`, etc.) and custom `CodeAnalyzer` implementations.
- **Optional GPUI view (`gpui` feature)**: language picker header, Tree-sitter syntax highlighting, folded preview of hidden directives with click-to-edit unfolding, hover popovers, and inline callout cards on `EditorView`.

## Cargo Features

| Feature | Description |
| :--- | :--- |
| *(default)* | Headless metadata, line range & Twoslash parser, `BuiltInAnalyzer`, and `LspAnalyzer` (Rust 1.90+) |
| `gpui` | `CodeBlocks` / `install` GPUI block view and all 35 Tree-sitter grammars shipped by `gpui-component` (Rust 1.98+) |
| `all-languages` | Compatibility alias for `gpui` (kept for callers enabling the full grammar set explicitly) |
| `test-support` | GPUI view test helpers |

## Quick Start

```rust
use lotype_code::CodeBlockMeta;
use lotype_core::{Document, Schema};

let mut doc = Document::new(Schema::builtin());
let ids = doc
    .insert_markdown(
        None,
        0,
        "```ts twoslash title=\"demo.ts\"\nconst count = 42\n//    ^?\n```",
    )
    .unwrap();

let meta = CodeBlockMeta::of(&doc, ids[0]).unwrap();
assert_eq!(meta.label, "TypeScript");
assert!(meta.twoslash);
assert_eq!(meta.annotations.queries.len(), 1);
```

With the `gpui` feature enabled, install onto an `EditorView` via `lotype_code::install(view, cx)` or `CodeBlocks::new().install(view, cx)`.

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
