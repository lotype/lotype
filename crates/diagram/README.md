# lotype-diagram

[![Crates.io](https://img.shields.io/crates/v/lotype-diagram.svg)](https://crates.io/crates/lotype-diagram)
[![docs.rs](https://docs.rs/lotype-diagram/badge.svg)](https://docs.rs/lotype-diagram)
[![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Native Mermaid diagram blocks (` ```mermaid `) for [Lotype](https://github.com/lotype/lotype) documents, rendered in pure Rust via [`bezel-mermaid`](https://crates.io/crates/bezel-mermaid) with an optional GPUI preview, live-edit card, and fullscreen pan-zoom viewer.

## Capabilities

- **Schema & 2-way fenced Markdown**: `extend_schema` registers the `diagram` block (` ```mermaid ` round-trip, typing ```` ```mermaid ```` + Space/Enter input rule, and 2-way fenced Copy/Paste).
- **Pure-Rust Mermaid engine**: `validate`, `detect_type`, and `render_svg` across 30+ Mermaid diagram types with structured line/column/snippet `DiagramError` diagnostics and configurable `DiagramOptions`.
- **Optional GPUI view (`gpui` feature)**:
  - Theme-reactive light/dark palette resolution (with custom `DiagramOptions::with_colors` override) and `GpuiHost` font measurement so labels never clip.
  - Retina-sharp `ParsedSvg` caching, live-edit card preserving the last valid preview on syntax errors, customizable `/diagram` (`/mermaid`) slash icon, and a fullscreen modal with drag-to-pan and mouse-wheel / toolbar zoom (`25%`–`400%`).

## Cargo Features

| Feature | Description |
| :--- | :--- |
| *(default)* | Headless `block_spec`, `extend_schema`, `validate`, and `render_svg` (Rust 1.90+) |
| `gpui` | `DiagramBlocks` / `install` GPUI block view and fullscreen viewer (Rust 1.98+) |
| `test-support` | GPUI view test helpers |

## Quick Start

```rust
use lotype_core::{Document, Schema};
use lotype_diagram::{block_source, extend_schema, render_svg};

let schema = extend_schema(Schema::builtin());
let mut doc = Document::new(schema);
let ids = doc
    .insert_markdown(None, 0, "```mermaid\nflowchart LR\n  A[Core] --> B[Diagram]\n```")
    .unwrap();

let source = block_source(&doc, ids[0]).unwrap();
let drawing = render_svg(&source).unwrap();
assert!(drawing.svg.contains("<svg"));
```

With the `gpui` feature enabled, install onto an `EditorView` via `lotype_diagram::install(view, cx)` or `DiagramBlocks::new().install(view, cx)`.

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
