# lotype-math

[![Crates.io](https://img.shields.io/crates/v/lotype-math.svg)](https://crates.io/crates/lotype-math)
[![docs.rs](https://docs.rs/lotype-math/badge.svg)](https://docs.rs/lotype-math)
[![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Native LaTeX display (`$$...$$` / ` ```math `) and inline (`$...$`) equations for [Lotype](https://github.com/lotype/lotype) documents, typeset natively with KaTeX (`katex-native`) and an optional baseline-aligned GPUI vector view.

## Capabilities

- **Display blocks & inline atoms**: `extend_schema` registers both `math` blocks (`$$ ` input rule and `$$...$$` / ` ```math ` Markdown round-trip) and `inline_math` inline atoms (`$...$` input rule and plain-text/Markdown preservation).
- **Native KaTeX typesetting & SVG export**: `typeset`, `typeset_with`, `validate`, `to_svg`, and `to_svg_display` with custom macro definitions and `MathOptions` — zero JavaScript runtime or browser engine.
- **Optional GPUI vector view (`gpui` feature)**:
  - Draws KaTeX glyphs, rules, and radical/delimiter vector paths directly onto GPUI's GPU scene with bundled KaTeX fonts (resolution-independent at any display scale).
  - Typographic baseline alignment for inline formulas inside prose, click-to-edit inline equation popover, live-preview display equation card with `\tag` support, and customizable `/math` (`/equation`) slash icon.

## Cargo Features

| Feature | Description |
| :--- | :--- |
| *(default)* | Headless `block_spec`, `inline_spec`, `extend_schema`, KaTeX layout, and SVG export (Rust 1.90+) |
| `gpui` | `MathBlocks` / `install` GPUI vector block view, inline atom view, and edit popover (Rust 1.98+) |
| `test-support` | GPUI view test helpers |

## Quick Start

```rust
use lotype_core::{Document, Schema};
use lotype_math::{block_tex, extend_schema, to_svg_display};

let schema = extend_schema(Schema::builtin());
let mut doc = Document::new(schema);
let ids = doc
    .insert_markdown(None, 0, "$$\n\\int_{-\\infty}^{\\infty} e^{-x^2}\\,dx = \\sqrt{\\pi}\n$$")
    .unwrap();

let tex = block_tex(&doc, ids[0]).unwrap();
let svg = to_svg_display(&tex).unwrap();
assert!(svg.contains("<svg"));
```

With the `gpui` feature enabled, install onto an `EditorView` via `lotype_math::install(view, cx)` or `MathBlocks::new().install(view, cx)`.

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
