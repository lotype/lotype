# lotype-core

[![Crates.io](https://img.shields.io/crates/v/lotype-core.svg)](https://crates.io/crates/lotype-core)
[![docs.rs](https://docs.rs/lotype-core/badge.svg)](https://docs.rs/lotype-core)
[![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Headless WYSIWYM block document engine with realtime collaboration for [Lotype](https://github.com/lotype/lotype), built natively on the [Loro](https://github.com/loro-dev/loro) CRDT.

`lotype-core` plays the role of ProseMirror + Yjs in a single Rust layer with zero UI, Tokio, or OS dependencies.

## Capabilities

- **Native block tree with stable IDs**: blocks are `LoroTree` nodes (`BlockId`) with rich inline `LoroText`, marks, and inline `Atom`s; trash-node tombstoning preserves block identity across local undo/redo and concurrent peer edits.
- **Extensible schema**: `Schema`, `BlockSpec`, `InlineSpec`, and `MarkSpec` with roles, fenced Markdown tags (`written_as_fence`), and read-time tolerance for unknown peer block types or marks.
- **Concurrent grid tables**: rows as tree blocks and columns as a `LoroMovableList`, with mergeable per-cell `LoroText` containers so concurrent row and column insertions never leave jagged rows.
- **Editing engine**: `Editor` with staged atomic transactions, CRDT-anchored `Selection` (`Text`, `Blocks`, `Cells`), local-only undo/redo, Markdown & fenced input rules, slash menu queries, keymap data, and rich clipboard slicing.
- **Markdown interchange**: CommonMark + GFM tables, alerts, task lists, toggle lists, math, and custom tagged fenced blocks (`insert_markdown` / `to_markdown`).
- **Transport-agnostic sync & awareness**: `export_snapshot`, `export_updates`, `SyncMessage` chunking, and cursor-anchored `Presence`.

## Cargo Features

| Feature | Description |
| :--- | :--- |
| *(default)* | Core document model, editor, sync, presence, and Markdown |
| `test-support` | ProseMirror-style `blocks!`, `p!`, `b!` builders and `<a>`/`<b>` selection markers |

## Quick Start

```rust
use lotype_core::{Document, Editor, Pos, Schema, Selection};

let mut doc = Document::new(Schema::builtin());
let ids = doc
    .insert_markdown(None, 0, "# Notes\n\nCollaborative **blocks** in Rust.")
    .unwrap();

let mut editor = Editor::new(doc);
editor
    .set_selection(Some(Selection::caret(Pos::new(ids[0], 5))))
    .unwrap();
editor.insert_text(" & Ideas").unwrap();

assert!(editor.document().to_markdown().unwrap().starts_with("# Notes & Ideas"));
```

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
