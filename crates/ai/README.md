# lotype-ai

[![Crates.io](https://img.shields.io/crates/v/lotype-ai.svg)](https://crates.io/crates/lotype-ai)
[![docs.rs](https://docs.rs/lotype-ai/badge.svg)](https://docs.rs/lotype-ai)
[![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Headless, runtime-agnostic AI document editing and review engine for [Lotype](https://github.com/lotype/lotype).

Models never mutate the live collaborative document directly. Instead, `AiSession` snapshots a private fork, streams partial-JSON tool calls (`add`, `update`, `delete`, or range-bound `replace_selected_text`) into that fork for live preview and word-level diffing, and replays accepted edits onto the live `Editor` as a single undo step while skipping blocks concurrently modified by collaborators.

## Capabilities

- **Schema-driven prompts**: builds system instructions dynamically from every `BlockSpec` and `InlineSpec` registered on the document's `Schema` (including custom blocks such as equations or Mermaid diagrams).
- **Streaming partial-JSON tool reader**: previews edits incrementally as tool arguments stream in, rolling back incomplete or invalid calls cleanly on error or abort.
- **Three entry scopes**: inline writing at the caret (`AiSession::new`), range-locked selection suggestions (`AiSession::for_selection`), and whole-document chat (`AiSession::for_document`).
- **Word-level review diffs & transcripts**: `word_diff`, `Change` tracking, active AI cursor anchors for collaborator presence, and `AiSessionStore` persistence hooks.
- **Bring your own LLM**: implement the single `LlmProvider` trait (`futures_core::Stream`), with zero Tokio or HTTP client lock-in.

## Cargo Features

| Feature | Description |
| :--- | :--- |
| *(default)* | `AiSession`, `LlmProvider`, tool schemas, partial streaming, and `word_diff` |
| `test-support` | Deterministic scripted `MockProvider` for testing AI editing flows |

## Quick Start

```rust
use lotype_ai::{AiSession, AiState};
use lotype_core::{Document, Editor, Schema, block};

let mut doc = Document::new(Schema::builtin());
let p = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
doc.insert_text(p, 0, "Draft paragraph.").unwrap();

let mut editor = Editor::new(doc);
let mut session = AiSession::new(&editor).unwrap();
assert_eq!(session.state(), &AiState::UserInput);

let request = session.prompt("Tighten the wording.").unwrap();
assert!(!request.tools.is_empty());
```

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
