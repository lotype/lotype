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
- **`lotype-ui`** replaces **Tiptap + BlockNote** with a GPU-rendered [GPUI](https://github.com/zed-industries/gpui) editor.

**Why it is better:**

- **No browser or WebView fragmentation** — avoids per-OS WKWebView/WebView2/WebKitGTK quirks in IME, selection, and keyboard handling.
- **No patching layers** — blocks have native IDs instead of wrapper nodes, transaction re-indexing, and position translation helpers.
- **Native performance & portability** — headless `lotype-core` stays decoupled from UI, while `lotype-ui` renders directly to the GPU.

The first release targets **Rust/GPUI applications on macOS** (Intel and Apple Silicon). See [ARCHITECTURE.md](ARCHITECTURE.md) for the design and its trade-offs.

## Install the desktop app

Lotype ships a reference desktop notes app (`lotype-app`) as a single binary for **macOS 13.0+** (Apple Silicon and Intel):

```sh
curl -fsSL https://raw.githubusercontent.com/lotype/lotype/main/scripts/install.sh | sh
```

The installer pulls the latest release (falling back to the newest pre-release), verifies the `.sha256` checksum, places the binary at `~/.local/bin/lotype`, and creates a `Lotype.app` launcher in `/Applications` (or `~/Applications`).

- Prefer manual download? Grab the archive and matching `.sha256` checksum from [GitHub Releases](https://github.com/lotype/lotype/releases):

  | Mac | Archive |
  | :--- | :--- |
  | **Apple Silicon (M-series)** (`uname -m` → `arm64`) | `lotype-aarch64-apple-darwin.tar.gz` |
  | **Intel** (`uname -m` → `x86_64`) | `lotype-x86_64-apple-darwin.tar.gz` |

  Alpha builds are ad-hoc signed only, so browser downloads may trigger Gatekeeper—allow Lotype in *System Settings → Privacy & Security* or run `xattr -d com.apple.quarantine /path/to/lotype`.
- Custom install path or CLI-only? Run `sh scripts/install.sh --help` (`--prefix`, `--no-app-bundle`).

## Using the SDK

Use the umbrella crate [`lotype`](https://crates.io/crates/lotype) to depend on only the layers you need:

```toml
[dependencies]
# Headless core only (Rust 1.90+)
lotype = "0.1.0-alpha.2"

# Or opt into sync, storage, AI, and GPUI editor views (ui requires macOS, Rust 1.98+)
# lotype = { version = "0.1.0-alpha.2", features = ["ui", "client-tls", "code", "diagram", "math", "sqlite", "autosave"] }
```

```rust
use lotype::core::{Document, Editor, Schema, block};

let mut doc = Document::new(Schema::builtin());
let id = doc.insert_block(None, 0, block::PARAGRAPH).unwrap();
doc.insert_text(id, 0, "Hello, Lotype!").unwrap();

let editor = Editor::new(doc);
assert_eq!(editor.document().plain_text(id).unwrap(), "Hello, Lotype!");
```

| Feature | What it adds |
| :--- | :--- |
| *(default)* | `lotype::core` — block tree, schema, commands, undo, Markdown, sync & presence |
| `storage`, `sqlite`, `autosave` | `DocStore` trait, bundled SQLite store, and debounced Tokio autosaver |
| `client`, `client-tls` | Tokio WebSocket sync client (`ClientSender`, optional `rustls` TLS) |
| `server` | Embeddable Axum WebSocket collaboration relay |
| `ai` | Private-draft AI editing sessions, streaming tool parser, and word diffs |
| `ui` | Native GPUI WYSIWYG `EditorView` (macOS, Rust 1.98+) |
| `code`, `diagram`, `math` | Code/Twoslash, Mermaid diagrams, and KaTeX math blocks (GPUI views when combined with `ui`) |

See [`crates/lotype/README.md`](crates/lotype/README.md) and [docs.rs/lotype](https://docs.rs/lotype) for the full feature list.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in Lotype by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
