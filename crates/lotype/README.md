# lotype

[![Crates.io](https://img.shields.io/crates/v/lotype.svg)](https://crates.io/crates/lotype)
[![docs.rs](https://docs.rs/lotype/badge.svg)](https://docs.rs/lotype)
[![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Umbrella crate for **Lotype**, a native Rust SDK for block-based document editors with realtime collaboration on [Loro](https://github.com/loro-dev/loro) and a GPU-rendered [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) WYSIWYG editor — no browser DOM, no WebView.

Depend on `lotype` with a single version pin and opt into only the capabilities your application needs through Cargo features.

## Workspace Crates

| Module | Crate | Purpose |
| :--- | :--- | :--- |
| `lotype::core` | [`lotype-core`](https://crates.io/crates/lotype-core) | Always enabled — headless block tree, schema, commands, undo, Markdown, sync & presence |
| `lotype::storage` | [`lotype-storage`](https://crates.io/crates/lotype-storage) | `DocId`, `DocStore`, guarded snapshot compaction, debounced `SaveTracker` / `AutoSaver`, and `SqliteStore` |
| `lotype::ai` | [`lotype-ai`](https://crates.io/crates/lotype-ai) | Private-draft AI editing session, streaming tool parser, word diffs, and `LlmProvider` |
| `lotype::client` | [`lotype-client`](https://crates.io/crates/lotype-client) | Tokio WebSocket sync client with Option C upgrade handshake, `ClientSender`, and optional `rustls` TLS |
| `lotype::server` | [`lotype-server`](https://crates.io/crates/lotype-server) | Embeddable Axum WebSocket collaboration relay |
| `lotype::ui` | [`lotype-ui`](https://crates.io/crates/lotype-ui) | Native GPUI WYSIWYG editor view, menus, toolbars, tables, AI review UI, and collaborator cursors |
| `lotype::code` | [`lotype-code`](https://crates.io/crates/lotype-code) | Code block metadata, Twoslash directives, built-in & LSP semantic analysis, and Tree-sitter GPUI view |
| `lotype::diagram` | [`lotype-diagram`](https://crates.io/crates/lotype-diagram) | Native Mermaid diagram blocks (`bezel-mermaid`) with theme-reactive GPUI preview & fullscreen pan-zoom |
| `lotype::math` | [`lotype-math`](https://crates.io/crates/lotype-math) | Native KaTeX display & inline LaTeX equations with baseline-aligned GPUI vector views |

## Cargo Features

| Feature | Enables |
| :--- | :--- |
| *(default)* | `lotype::core` only (headless, runtime-free, Rust 1.90+) |
| `storage` | `lotype::storage` (`DocId`, `DocStore`, `SaveTracker`, `restore`, `merge`) |
| `autosave` | Tokio-driven debounced `AutoSaver` in `lotype::storage` (implies `storage`) |
| `sqlite` | Bundled `SqliteStore` in `lotype::storage` (implies `storage`) |
| `ai` | `lotype::ai` (`AiSession`, `LlmProvider`, streaming partial-JSON tools) |
| `client` | `lotype::client` (`ClientConfig`, `ClientSender`, `SyncHandle`) |
| `client-tls` | Enables `rustls` (`ring`) TLS support on `lotype::client` for `wss://` endpoints |
| `server` | `lotype::server` (Axum WebSocket relay) |
| `ui` | `lotype::ui` (`EditorView`, `AiPanel`; macOS, Rust 1.98+) and activates `gpui` views on enabled renderer crates |
| `code` | `lotype::code` (adds GPUI Tree-sitter view when combined with `ui`) |
| `code-all-languages` | Every additional Tree-sitter grammar shipped by `gpui-component` (implies `code` + `ui`) |
| `diagram` | `lotype::diagram` (adds GPUI Mermaid view when combined with `ui`) |
| `math` | `lotype::math` (adds GPUI KaTeX vector views when combined with `ui`) |
| `test-support` | Document builders, `MockProvider`, `EditorTestContext`, and visual regression helpers |

## Quick Start

```toml
[dependencies]
lotype = { version = "0.1.0-alpha.2", features = ["ui", "client-tls", "code", "diagram", "math", "sqlite", "autosave"] }
```

```rust
use lotype::core::{Document, Editor, Schema, block};

let mut doc = Document::new(Schema::builtin());
let id = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
doc.insert_text(id, 0, "Hello, Lotype!").unwrap();

let editor = Editor::new(doc);
assert_eq!(editor.document().plain_text(id).unwrap(), "Hello, Lotype!");
```

See the [repository](https://github.com/lotype/lotype) and [ARCHITECTURE.md](https://github.com/lotype/lotype/blob/main/ARCHITECTURE.md) for the full design.

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
