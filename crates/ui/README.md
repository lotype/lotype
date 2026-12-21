# lotype-ui

[![Crates.io](https://img.shields.io/crates/v/lotype-ui.svg)](https://crates.io/crates/lotype-ui)
[![docs.rs](https://docs.rs/lotype-ui/badge.svg)](https://docs.rs/lotype-ui)
[![Rust 1.98+](https://img.shields.io/badge/rust-1.98%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Native GPU-rendered WYSIWYG block editor for [Lotype](https://github.com/lotype/lotype), built on [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) (`gpui-pre`) and [`gpui-component`](https://crates.io/crates/gpui-component).

No DOM and no WebView: `EditorView` shapes and wraps inline text and custom inline atoms directly on the GPU, virtualizes multi-thousand-block documents, and delegates all document state and CRDT operations to [`lotype-core`](https://crates.io/crates/lotype-core).

## Capabilities

- **Built-in block & inline views**: paragraphs, headings 1–5, quotes, GitHub-styled alerts, bullet/numbered/check/toggle lists, code blocks, interactive grid tables, images, files, dividers, page breaks, links, and BlockNote-compatible text/background colors.
- **Custom block, atom & decorator hooks**: extend `EditorView` with `with_block_view`, `with_atom_content_view`, `with_text_decorator`, `with_extra_slash_items`, and `with_entry_icon` (used by [`lotype-code`](https://crates.io/crates/lotype-code), [`lotype-math`](https://crates.io/crates/lotype-math), and [`lotype-diagram`](https://crates.io/crates/lotype-diagram)).
- **Menus, toolbars & IME**: slash command menu (`/`), selection formatting & link toolbars, gutter `+` & drag-handle side menu, full UTF-16 system IME composition (`EntityInputHandler`), and lossless Loro + fenced Markdown clipboard integration.
- **Realtime collaboration & AI UI**: live collaborator text carets, block selections, and framed table cell selections (`with_presence` / `with_presence_publisher`), plus inline AI prompts, toolbar suggestions, `AiPanel`, and word-diff review overlays (`with_ai`).

## Cargo Features

| Feature | Description |
| :--- | :--- |
| *(default)* | `EditorView`, `AiPanel`, `copy_button`, and built-in block views |
| `test-support` | `EditorTestContext` and deterministic headless Metal visual regression harness (`VisualHarness`) |

## Quick Start

```rust,no_run
use gpui::Context;
use lotype_core::{Document, Editor, Schema};
use lotype_ui::EditorView;

fn build_editor(cx: &mut Context<EditorView>) -> EditorView {
    let doc = Document::new(Schema::builtin());
    EditorView::new(Editor::new(doc), cx)
}
```

Run the interactive showcase on macOS from the workspace root:

```sh
cargo run -p lotype-ui --example editor
```

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
