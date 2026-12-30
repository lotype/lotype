# Security Policy

## Supported Versions

Only the latest release on the current alpha line and the `main` branch receive security fixes.

| Version | Supported |
| :--- | :--- |
| `0.1.x` (alpha) / `main` | Yes |
| Older tags | No |

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues, discussions, or pull requests.

Preferred method:
1. Open a private advisory via **Security → Advisories → Report a vulnerability** on this repository (GitHub Private Vulnerability Reporting).

Fallback contact:
- Email: <email@wildan.dev>

When reporting, please include:
- The affected crate(s) and version or commit SHA.
- A clear description of the vulnerability and its potential impact.
- Minimal reproduction steps or a proof of concept.

## Response Timeline

We aim to acknowledge reports within **72 hours** and share an initial assessment once reproduced. Please allow reasonable time to develop and release a fix before public disclosure.

## Security Architecture & Checks

- **Memory safety:** Headless SDK crates (`lotype-core`, `lotype-storage`, `lotype-ai`, `lotype-server`) enforce `#![forbid(unsafe_code)]`.
- **Untrusted CRDT input:** `lotype-server` imports updates inside a panic guard before persisting or relaying, and `lotype_storage::restore` guards stored update imports. Direct peer-to-peer callers of `Document::import` / `Editor::import` should apply the same boundary when handling untrusted bytes.
- **Auth & secrets:** `lotype-server` expects consumer-provided `Authorizer` bearer token verification. `lotype-app` stores sensitive credentials through the OS secret store abstraction.
- **Automated checks:**
  - Dependency advisories, licenses, bans, and sources via `cargo deny check` (`.github/workflows/ci.yml`).
  - Static analysis (CodeQL for Rust and GitHub Actions) and secret scanning (`gitleaks`) via `.github/workflows/security.yml`.
  - Binary protocol decoders (`SyncMessage`, `Presence`) and Markdown parsing are candidates for dedicated `cargo-fuzz` targets.
