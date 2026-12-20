//! Local Metal headless visual regression tests for `lotype-ui` and built-in
//! renderer blocks (`lotype-code`, `lotype-math`).
//!
//! Run against existing baselines:
//! ```sh
//! cargo test -p lotype-ui --test visual -- --ignored
//! ```
//!
//! Regenerate baselines after intentional visual changes:
//! ```sh
//! LOTYPE_UPDATE_VISUALS=1 cargo test -p lotype-ui --test visual -- --ignored
//! ```

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{HeadlessAppContext, PlatformTextSystem};
use lotype_core::{Document, Editor, Schema, block};
use lotype_ui::EditorView;
use lotype_ui::test_support::{
    CompareConfig, VisualCase, VisualConfig, VisualHarness, VisualTheme, run_visual_suite,
};

const TYPOGRAPHY_AND_ALERTS: &str = r#"# Visual Regression Baseline

Paragraph with **bold**, *italic*, ~~struck~~, `inline code`, and a [hyperlink](https://lotype.dev).

## Quotes and Alerts

> A clean blockquote for verifying border, indent, and line wrapping in headless Metal captures.

> [!TIP]
> Alerts render tinted backgrounds, semantic accent borders, and Lucide icons.

> [!WARNING]
> Dark mode and light mode baselines are tracked separately.

---

Trailing paragraph after a horizontal divider.
"#;

const LISTS_AND_TABLE: &str = r#"## Lists and Tables

- First bullet item
  - Nested bullet item
- Second bullet item

1. Numbered step one
2. Numbered step two

- [x] Completed task
- [ ] Pending task

- Toggle heading item
  - Nested child inside toggle

| Feature | Engine | Status |
| --- | --- | --- |
| CRDT blocks | Loro | Ready |
| Math blocks | KaTeX native | Ready |
| Diagrams | bezel-mermaid | Planned |
"#;

const CODE_AND_MATH: &str = r#"## Code and Equations

Inline math like $E = mc^2$ and $\frac{1}{\sqrt{2\pi\sigma^2}} e^{-\frac{(x-\mu)^2}{2\sigma^2}}$ sits on the text baseline.

$$
\int_{-\infty}^{\infty} e^{-x^2}\,dx = \sqrt{\pi} \tag{1}
$$

```ts twoslash title="src/sample.ts"
interface Metric {
  label: string
  ms: number
}

function summarize(m: Metric) {
  return `${m.label}: ${m.ms}ms` // [!code ++]
}
```
"#;

const DIAGRAMS: &str = r#"## Mermaid Diagrams

```mermaid
flowchart LR
  Core["lotype-core (Loro)"] --> UI["lotype-ui (GPUI)"]
  Core --> Diagram["lotype-diagram"]
  Diagram --> UI
```

```mermaid
sequenceDiagram
  participant User
  participant Editor
  participant Mermaid
  User->>Editor: Paste fenced block
  Editor->>Mermaid: Parse & render SVG
  Mermaid-->>Editor: Cached Retina bitmap
```
"#;

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/visual_refs")
}

fn headless_context() -> HeadlessAppContext {
    thread_local! {
        static TEXT_SYSTEM: Arc<dyn PlatformTextSystem> =
            gpui_platform::current_platform(true).text_system();
    }
    let text_system = TEXT_SYSTEM.with(Arc::clone);
    HeadlessAppContext::with_platform(
        text_system,
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    )
}

fn assert_non_blank(image: &image::RgbaImage) {
    let first = image.get_pixel(0, 0).0;
    let has_content = image.pixels().any(|px| px.0 != first);
    assert!(
        has_content,
        "captured screenshot ({}x{}) is a solid blank color {:?}",
        image.width(),
        image.height(),
        first
    );
}

fn editor_from_markdown(markdown: &str, with_extensions: bool) -> Editor {
    let schema = if with_extensions {
        lotype_diagram::extend_schema(lotype_math::extend_schema(Schema::builtin()))
    } else {
        Schema::builtin()
    };
    let mut doc = Document::new(schema);
    doc.insert_markdown(None, 0, markdown)
        .expect("visual fixture markdown must parse");
    Editor::new(doc)
}

fn run_scene(
    name: &str,
    config: VisualConfig,
    build: impl FnOnce(&mut gpui::Context<EditorView>) -> EditorView,
) {
    let mut harness = VisualHarness::new(headless_context(), config, build);
    let captured = harness.capture();
    assert_non_blank(&captured);
    lotype_ui::test_support::assert_visual(
        name,
        &captured,
        &golden_dir(),
        &CompareConfig::default(),
    );
}

fn typography_and_alerts_light() {
    let editor = editor_from_markdown(TYPOGRAPHY_AND_ALERTS, false);
    run_scene(
        "typography_and_alerts_light",
        VisualConfig::default()
            .with_size(720.0, 620.0)
            .with_theme(VisualTheme::Light),
        |cx| EditorView::new(editor, cx),
    );
}

fn typography_and_alerts_dark() {
    let editor = editor_from_markdown(TYPOGRAPHY_AND_ALERTS, false);
    run_scene(
        "typography_and_alerts_dark",
        VisualConfig::default()
            .with_size(720.0, 620.0)
            .with_theme(VisualTheme::Dark),
        |cx| EditorView::new(editor, cx),
    );
}

fn lists_and_table_light() {
    let mut doc = Document::new(Schema::builtin());
    doc.insert_markdown(None, 0, LISTS_AND_TABLE)
        .expect("visual fixture markdown must parse");
    let toggle = doc
        .blocks()
        .into_iter()
        .find(|block| {
            doc.plain_text(*block)
                .is_ok_and(|text| text.starts_with("Toggle heading"))
        })
        .expect("toggle item exists");
    doc.set_block_type(toggle, block::TOGGLE_LIST_ITEM)
        .expect("bullet turns into toggle");
    let editor = Editor::new(doc);

    run_scene(
        "lists_and_table_light",
        VisualConfig::default()
            .with_size(720.0, 620.0)
            .with_theme(VisualTheme::Light),
        |cx| EditorView::new(editor, cx),
    );
}

fn code_and_math_light() {
    let editor = editor_from_markdown(CODE_AND_MATH, true);
    run_scene(
        "code_and_math_light",
        VisualConfig::default()
            .with_size(720.0, 560.0)
            .with_theme(VisualTheme::Light),
        |cx| {
            let view = EditorView::new(editor, cx);
            let view = lotype_code::install(view, cx);
            lotype_math::install(view, cx)
        },
    );
}

fn code_and_math_dark() {
    let editor = editor_from_markdown(CODE_AND_MATH, true);
    run_scene(
        "code_and_math_dark",
        VisualConfig::default()
            .with_size(720.0, 560.0)
            .with_theme(VisualTheme::Dark),
        |cx| {
            let view = EditorView::new(editor, cx);
            let view = lotype_code::install(view, cx);
            lotype_math::install(view, cx)
        },
    );
}

fn diagrams_light() {
    let editor = editor_from_markdown(DIAGRAMS, true);
    run_scene(
        "diagrams_light",
        VisualConfig::default()
            .with_size(720.0, 680.0)
            .with_theme(VisualTheme::Light),
        |cx| {
            let view = EditorView::new(editor, cx);
            lotype_diagram::install(view, cx)
        },
    );
}

fn diagrams_dark() {
    let editor = editor_from_markdown(DIAGRAMS, true);
    run_scene(
        "diagrams_dark",
        VisualConfig::default()
            .with_size(720.0, 680.0)
            .with_theme(VisualTheme::Dark),
        |cx| {
            let view = EditorView::new(editor, cx);
            lotype_diagram::install(view, cx)
        },
    );
}

fn main() {
    run_visual_suite(&[
        VisualCase {
            name: "typography_and_alerts_light",
            run: typography_and_alerts_light,
        },
        VisualCase {
            name: "typography_and_alerts_dark",
            run: typography_and_alerts_dark,
        },
        VisualCase {
            name: "lists_and_table_light",
            run: lists_and_table_light,
        },
        VisualCase {
            name: "code_and_math_light",
            run: code_and_math_light,
        },
        VisualCase {
            name: "code_and_math_dark",
            run: code_and_math_dark,
        },
        VisualCase {
            name: "diagrams_light",
            run: diagrams_light,
        },
        VisualCase {
            name: "diagrams_dark",
            run: diagrams_dark,
        },
    ]);
}
