# lotype-storage

[![Crates.io](https://img.shields.io/crates/v/lotype-storage.svg)](https://crates.io/crates/lotype-storage)
[![docs.rs](https://docs.rs/lotype-storage/badge.svg)](https://docs.rs/lotype-storage)
[![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Persistence primitives, snapshot compaction, debounced auto-save, and a bundled SQLite store for [Lotype](https://github.com/lotype/lotype) documents.

## Capabilities

- **`DocStore` trait**: async `load`, `append_update`, and transactional batch `append_updates` keyed by `DocId`.
- **Panic-guarded restoration & compaction**: `restore`, `restore_with_schema`, and `merge` compact arbitrary unordered snapshots and updates (preserving out-of-order waiting updates) while catching malformed-payload panics safely.
- **Two-layer debounced auto-save**:
  - `SaveTracker` (always available, runtime-agnostic): tracks observed vs persisted `Version`s, `debounce` + `max_wait` deadlines, in-flight batches, and exponential-backoff retries without pulling in Tokio.
  - `AutoSaver` (`autosave` feature): background Tokio worker that coalesces rapid edits into a single transactional `append_updates` call with synchronous `SaveStatus` (`Saved`, `Dirty`, `Saving`, `Failed`) and `flush()` / `shutdown()`.
- **`SqliteStore`** (`sqlite` feature): bundled SQLite implementation running blocking operations off the async executor with automatic snapshot compaction on load.

## Cargo Features

| Feature | Default | Description |
| :--- | :---: | :--- |
| `sqlite` | Yes | Bundled `SqliteStore` (`rusqlite` + `tokio`) |
| `autosave` | Yes | Tokio-driven `AutoSaver` background worker |

Disable default features (`default-features = false`) for a pure-Rust, runtime-free build containing `DocId`, `DocStore`, `SaveTracker`, `restore`, and `merge`.

## Quick Start

```rust
use std::time::Duration;
use lotype_core::{Schema, block};
use lotype_storage::{AutoSaveConfig, AutoSaver, DocId, SqliteStore, StoreError};

async fn example() -> Result<(), StoreError> {
    let store = SqliteStore::open(":memory:")?;
    let config = AutoSaveConfig::new(Duration::from_millis(500));
    let (mut doc, saver) =
        AutoSaver::open(store, DocId::new("welcome"), Schema::builtin(), config).await?;

    let p = doc.insert_block(None, 0, block::PARAGRAPH)?;
    doc.insert_text(p, 0, "Saved automatically")?;
    saver.record(&doc)?;

    saver.shutdown().await
}
```

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
