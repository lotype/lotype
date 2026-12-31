# Contributing

## Setup

The Rust toolchain is pinned in `rust-toolchain.toml` (currently `1.100.0`, with `rustfmt` and `clippy`); `rustup` installs it automatically.

Minimum supported Rust versions (MSRV):
- **Headless SDK crates** (`lotype`, `lotype-core`, `lotype-storage`, `lotype-ai`, `lotype-client`, `lotype-server`, `lotype-code`, `lotype-diagram`, `lotype-math`, `lotype-workspace`): Rust `1.90+`
- **`lotype-export`** (Typst): Rust `1.92+`
- **`lotype-ui` & `lotype-app`** (`gpui =0.3.0`, `gpui-component =1.2.0`): Rust `1.98+`, targeting macOS `13.0+`

Commit messages are checked locally and in CI by [committed](https://github.com/crate-ci/committed):

```sh
cargo install committed --version 1.1.12 --locked
git config core.hooksPath .githooks
```

## Commit messages

[Conventional Commits](https://www.conventionalcommits.org), enforced by `committed.toml` (`subject_length = 72`, `line_length = 0`, `subject_capitalized = false`):

```text
<type>(<optional scope>): <imperative, lowercase summary, max 72 chars, no trailing period>
```

Types: `build`, `chore`, `ci`, `docs`, `feat`, `fix`, `perf`, `refactor`, `revert`, `style`, `test`.
Scope is the crate without the `lotype-` prefix, e.g. `feat(core): add block tree` or `fix(app): import AppContext`.

## Before pushing

Headless checks (run in Linux CI):

```sh
cargo fmt --all --check
cargo clippy --workspace --exclude lotype-ui --exclude lotype-app --all-targets -- -D warnings
cargo test --workspace --exclude lotype-ui --exclude lotype-app
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --exclude lotype-ui --exclude lotype-app --no-deps
find crates -name '*.rs' -exec wc -l {} + | awk '$2 != "total" && $1 > 600 { print; bad = 1 } END { exit bad }'
```

On macOS (also checked by the `macos` CI job):

```sh
MACOSX_DEPLOYMENT_TARGET=13.0 cargo check -p lotype-ui -p lotype-app --all-targets
```

Run `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test -p lotype-ui -p lotype-app` locally on macOS when touching UI or desktop app code.

Additional CI checks you can run locally:

```sh
cargo deny check
cargo +1.90 check --workspace --exclude lotype-ui --exclude lotype-app --exclude lotype-export
```

## Workflows

- **`.github/workflows/ci.yml`**: `test`, `commits`, `deny` (`deny.toml`), `msrv` (`1.90`), `semver` (`cargo-semver-checks`), and `macos` (`macos-latest` check of `lotype-ui` and `lotype-app`).
- **`.github/workflows/security.yml`**: `CodeQL (rust)`, `CodeQL (actions)`, and `Secret scanning (gitleaks)`.
- **`.github/workflows/release.yml`**: triggered on `v*` tag pushes — builds macOS `aarch64-apple-darwin` and `x86_64-apple-darwin` archives, publishes the GitHub Release, and runs `publish-crates` using the `CARGO_REGISTRY_TOKEN` secret to publish the 10 SDK crates in dependency order (`lotype-core` → `lotype-storage` → `lotype-ai` → `lotype-server` → `lotype-client` → `lotype-ui` → `lotype-code` → `lotype-diagram` → `lotype-math` → `lotype`). `lotype-app`, `lotype-export`, and `lotype-workspace` remain `publish = false`.

## More information

- Design and code conventions: [ARCHITECTURE.md](ARCHITECTURE.md)
- Security reporting: [SECURITY.md](SECURITY.md)
- Community guidelines: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)
