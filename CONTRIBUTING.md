# Contributing to Lotype

Thanks for checking out Lotype! Whether you are fixing a typo, sharpening a doc comment, tightening a test, or building a new block extension, you are very welcome here.

> [!NOTE]
> Code, identifiers, comments, commit messages, and documentation are written in **English**. Before starting a large change, consider opening an [issue](https://github.com/lotype/lotype/issues) first so we can align on scope and design.

## Quick Flow: Fork to Pull Request

If this is your first contribution, here is the whole journey at a glance:

| Step | What to do |
| :--- | :--- |
| **1. Fork** | Fork [`lotype/lotype`](https://github.com/lotype/lotype) to your GitHub account. |
| **2. Clone & setup** | Clone your fork, add `upstream`, and install the commit-message hook. |
| **3. Branch** | Create a focused branch off `main` (e.g. `fix/cursor-offset` or `docs/readme-links`). |
| **4. Edit & commit** | Keep changes small and follow [Conventional Commits](#commit-messages). |
| **5. Verify** | Run the local checks for the crates you touched. |
| **6. Push & open PR** | Push to your fork and open a pull request against `lotype/lotype:main`. |
| **7. CI & merge** | Wait for required CI checks to turn green; address any feedback and merge! |

### 1. Fork, clone, and sync

```sh
git clone https://github.com/<your-username>/lotype.git
cd lotype
git remote add upstream https://github.com/lotype/lotype.git
```

Install the local commit hook so commit messages are validated before they hit CI:

```sh
cargo install committed --version 1.1.12 --locked
git config core.hooksPath .githooks
```

### 2. Create a branch off the latest `main`

```sh
git fetch upstream
git switch -c feat/my-change upstream/main
```

<details>
<summary>Already have a fork? How to keep it up to date</summary>

```sh
git fetch upstream
git switch main
git merge --ff-only upstream/main
git push origin main
```

</details>

### 3. Build, test, and verify

The toolchain is pinned in `rust-toolchain.toml` (`1.100.0`, with `rustfmt` and `clippy`); `rustup` installs it automatically when you run Cargo.

| Crate group | Crates | MSRV | Notes |
| :--- | :--- | :--- | :--- |
| **Headless SDK & workspace** | `lotype`, `lotype-core`, `lotype-storage`, `lotype-ai`, `lotype-client`, `lotype-server`, `lotype-code`, `lotype-diagram`, `lotype-math`, `lotype-workspace` | `1.90+` | Tested in Linux CI |
| **Export** | `lotype-export` | `1.92+` | Uses Typst for PDF export |
| **UI & desktop app** | `lotype-ui`, `lotype-app` | `1.98+` | `gpui =0.3.0`, `gpui-component =1.2.0`, macOS `13.0+` |

Run the standard headless checks before pushing:

```sh
cargo fmt --all --check
cargo clippy --workspace --exclude lotype-ui --exclude lotype-app --all-targets -- -D warnings
cargo test --workspace --exclude lotype-ui --exclude lotype-app
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --exclude lotype-ui --exclude lotype-app --no-deps
find crates -name '*.rs' -exec wc -l {} + | awk '$2 != "total" && $1 > 600 { print; bad = 1 } END { exit bad }'
```

> [!TIP]
> Aim to keep Rust source files under **500 lines**. Anything over **600 lines** fails CI—splitting a growing module early saves a late refactor.

If you touch `lotype-ui`, `lotype-app`, or a renderer crate's `gpui` feature, check them on macOS too:

```sh
MACOSX_DEPLOYMENT_TARGET=13.0 cargo check -p lotype-ui -p lotype-app --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p lotype-ui -p lotype-app
```

<details>
<summary>Optional extra checks (run automatically by CI)</summary>

```sh
# Advisories, licenses, and dependency sources (configured in deny.toml)
cargo deny check

# Verify headless SDK crates stay compatible with MSRV 1.90
cargo +1.90 check --workspace --exclude lotype-ui --exclude lotype-app --exclude lotype-export
```

</details>

### 4. Commit messages

Lotype uses [Conventional Commits](https://www.conventionalcommits.org), checked by `committed` using `committed.toml`:

```text
<type>(<optional scope>): <imperative, lowercase summary>
```

> [!IMPORTANT]
> Subject lines must be **lowercase**, **72 characters or fewer**, and have **no trailing period**. Body lines have no length cap (`line_length = 0`).

| Type | When to use it | Example |
| :--- | :--- | :--- |
| `feat` | New feature or public API | `feat(client): add ClientSender handle` |
| `fix` | Bug fix | `fix(app): import AppContext` |
| `docs` | Documentation only | `docs: update contributing guide` |
| `refactor` | Code change with no behavior change | `refactor(core): split manifest helpers` |
| `test` | Adding or updating tests | `test(workspace): cover collab link restore` |
| `perf` | Performance improvement | `perf(core): avoid cloning sibling list` |
| `chore` | Maintenance or dependency bumps | `chore(deps): bump loro to 1.21.4` |
| `ci` | GitHub Actions or CI config | `ci: add macos check job` |
| `build` | Build system or Cargo changes | `build: tighten docs.rs features` |
| `style` | Formatting only (no logic change) | `style: apply rustfmt` |
| `revert` | Reverting a previous commit | `revert: undo experimental flag` |

Use the crate name without the `lotype-` prefix as the scope (e.g. `core`, `ui`, `app`, `client`, `workspace`).

### 5. Push and open a Pull Request

```sh
git push -u origin feat/my-change
```

Open a PR targeting `lotype/lotype:main`, explain **what changed and why**, and note any checks you could not run locally (for example, macOS checks if you are contributing from Linux—CI's `macos` job will still type-check them for you).

**Quick PR checklist**

- [ ] Changes stay focused on one topic
- [ ] Commit messages pass `committed` (`committed.toml`)
- [ ] New public items have concise `///` doc comments (`-D warnings` in rustdoc CI)
- [ ] Every `.rs` file is `<= 600` lines
- [ ] Formatting, clippy, and relevant tests pass

> [!TIP]
> Don't worry if you miss a detail—CI will catch formatting, docs, line counts, and macOS compilation issues quickly, and you can push follow-up commits straight to the same branch.

## CI, Security & Releases

Here is what runs automatically across `.github/workflows/`:

| Workflow | Jobs | What it checks / does |
| :--- | :--- | :--- |
| **`ci.yml`** | `test`, `commits`, `deny`, `msrv`, `semver`, `macos` | Formatting, Clippy, tests, rustdoc (`-D warnings`), 600-line limit, commit style, `deny.toml` advisories/licenses, MSRV `1.90`, `cargo-semver-checks`, and `macos-latest` check of `lotype-ui`/`lotype-app` |
| **`security.yml`** | `CodeQL (rust)`, `CodeQL (actions)`, `Secret scanning (gitleaks)` | Static security analysis and secret scanning |
| **`release.yml`** | `build`, `publish-release`, `publish-crates` | On `v*` tag pushes: builds macOS `aarch64`/`x86_64` archives, creates the GitHub Release, and publishes the 10 SDK crates to crates.io using `CARGO_REGISTRY_TOKEN` |

Internal crates (`lotype-app`, `lotype-export`, and `lotype-workspace`) stay `publish = false`.

<details>
<summary>Crate publish order used by <code>release.yml</code></summary>

`lotype-core` → `lotype-storage` → `lotype-ai` → `lotype-server` → `lotype-client` → `lotype-ui` → `lotype-code` → `lotype-diagram` → `lotype-math` → `lotype`

</details>

## Need Help or Want to Learn More?

| Resource | Purpose |
| :--- | :--- |
| [ARCHITECTURE.md](ARCHITECTURE.md) | System design, crate boundaries, milestones, and code conventions |
| [SECURITY.md](SECURITY.md) | Reporting vulnerabilities privately |
| [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) | Community expectations |
| [GitHub Issues](https://github.com/lotype/lotype/issues) | Bug reports, feature requests, and questions |
