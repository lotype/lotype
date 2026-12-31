<div align="center">

<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/lotype-dark.svg">
    <img alt="Lotype" src="assets/lotype.svg" width="336">
  </picture>
</h1>

<p>
  A native Rust SDK for block-based document editors.<br/>
  WYSIWYM engine with realtime collaboration on Loro, and a GPUI WYSIWYG editor — no browser, no WebView.
</p>

<p>
  <a href="https://github.com/lotype/lotype/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/lotype/lotype/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://www.rust-lang.org"><img alt="Rust 1.90+" src="https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust"></a>
  <a href="#license"><img alt="License: MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue"></a>
  <a href="https://github.com/lotype/lotype/releases"><img alt="Status" src="https://img.shields.io/github/v/release/lotype/lotype?include_prereleases&amp;label=status"></a>
</p>

<p>
  <a href="https://lotype.dev">Website</a> ·
  <a href="https://docs.lotype.dev">Docs</a> ·
  <a href="ARCHITECTURE.md">Architecture</a>
</p>

</div>

## Why I built Lotype

**Lotype** is named after the *line-o'-type* machine, which cast a whole line of text as one solid metal slug. It replaces the **Tauri + React + Tiptap/BlockNote (ProseMirror + Yjs)** stack with two native Rust layers:

- **`lotype-core`** replaces **ProseMirror + Yjs** with a native block tree and stable IDs built on the [Loro](https://github.com/loro-dev/loro) CRDT.
- **`lotype-ui`** replaces **Tiptap + BlockNote** with a GPU-rendered [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) editor.

**Why it is better:**

- **No browser or WebView fragmentation** — avoids per-OS WKWebView/WebView2/WebKitGTK quirks in IME, selection, and keyboard handling.
- **No patching layers** — blocks have native IDs instead of wrapper nodes, transaction re-indexing, and position translation helpers.
- **Native performance & portability** — headless `lotype-core` stays decoupled from UI, while `lotype-ui` renders directly to the GPU.

The first release targets **Rust/GPUI applications on macOS** (Intel and Apple Silicon). See [ARCHITECTURE.md](ARCHITECTURE.md) for the design and its trade-offs.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Lotype by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
