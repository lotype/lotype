# lotype-server

[![Crates.io](https://img.shields.io/crates/v/lotype-server.svg)](https://crates.io/crates/lotype-server)
[![docs.rs](https://docs.rs/lotype-server/badge.svg)](https://docs.rs/lotype-server)
[![Rust 1.90+](https://img.shields.io/badge/rust-1.90%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](#license)

Embeddable [Axum](https://github.com/tokio-rs/axum) WebSocket collaboration relay for [Lotype](https://github.com/lotype/lotype) documents.

Mount `lotype_server::router(authorizer, store)` inside your own HTTP server; your application owns authentication (`Authorizer`) and persistence (`DocStore`).

## Capabilities

- **Validated store-before-broadcast rooms**: every incoming client update is imported into an in-memory Loro room off the async runtime threads, persisted via `DocStore` before broadcasting, and rejected if shallow, malformed, or sent by a `Read`-only client.
- **Panic & failure isolation**: catches Loro import panics without poisoning other rooms or persisting corrupt bytes, and tears down a room cleanly if the backing store fails so reconnecting clients resync what is durable.
- **Large document chunking**: splits outbound updates into 1 MiB `SyncMessage::Part` frames and caps reassembled inbound updates at 64 MiB.
- **Server-readdressed presence**: forwards human selections and active AI cursor blocks under server-assigned client IDs so no client can spoof another collaborator, with automatic cleanup on disconnect or backpressure timeout.

## Quick Start

```rust
use axum::Router;
use lotype_server::{Access, AuthError, Authorizer, DocId, StoreError, router};
use lotype_storage::SqliteStore;

struct AppAuth;

impl Authorizer for AppAuth {
    async fn authorize(&self, token: &str, _doc: &DocId) -> Result<Access, AuthError> {
        match token {
            "writer-secret" => Ok(Access::Write),
            "reader-secret" => Ok(Access::Read),
            _ => Err(AuthError),
        }
    }
}

fn build_app() -> Result<Router, StoreError> {
    let store = SqliteStore::open(":memory:")?;
    Ok(Router::new().nest("/collab", router(AppAuth, store)))
}
```

Clients connect to `ws://<host>/collab/<doc_id>` with `Authorization: Bearer <token>` and exchange binary `lotype_core::SyncMessage` frames.

## License

Licensed under either of [Apache License, Version 2.0](https://www.apache.org/licenses/LICENSE-2.0) or [MIT license](https://opensource.org/licenses/MIT) at your option.
