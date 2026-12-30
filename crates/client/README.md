# lotype-client

Headless WebSocket sync client connecting `lotype-core` documents to `lotype-server`.

- Negotiates `x-lotype-protocol: 1` and optional `x-lotype-capabilities: schema-manifest` during HTTP upgrade (backward-compatible with `v0.1.0-alpha.1` relays).
- Splits outbound updates into 1 MiB parts via `SyncMessage::parts` and reassembles inbound updates via `SyncParts`.
- Reconnects with exponential backoff on transient failures while stopping on `401 Unauthorized`, `426 Upgrade Required`, and `1008 Policy`.
- Zero GPUI dependency; runs in Linux CI and bridges cleanly to UI threads via channels.
