//! Deterministic headless GPU screenshot harness for visual regression tests.

use std::path::Path;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, HeadlessAppContext, Pixels, Render,
    Size, Window, WindowHandle, div, prelude::*, px, size,
};
use gpui_component::{ActiveTheme as _, Theme, ThemeMode};
use image::RgbaImage;

use crate::EditorView;

use super::compare::{
    CompareConfig, CompareReport, UPDATE_VISUALS_ENV, assert_visual, check_visual,
};

/// Environment variable that runs `harness = false` visual suites without `--ignored`.
pub const RUN_VISUALS_ENV: &str = "LOTYPE_RUN_VISUALS";

/// A single named visual regression test case executed by [`run_visual_suite`].
pub struct VisualCase {
    /// Stable snapshot and test name.
    pub name: &'static str,
    /// Case body (typically creates a [`VisualHarness`] and asserts a snapshot).
    pub run: fn(),
}

/// Runs a `harness = false` visual regression test suite on the OS main thread.
///
/// Matches Cargo's `--ignored` convention: without `--ignored`,
/// `LOTYPE_RUN_VISUALS=1`, or `LOTYPE_UPDATE_VISUALS=1`, every case is reported
/// as ignored so `cargo test` stays fast and headless-safe. Non-flag CLI
/// arguments filter cases by substring.
pub fn run_visual_suite(cases: &[VisualCase]) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let list_only = args.iter().any(|arg| arg == "--list");
    let run_ignored = args
        .iter()
        .any(|arg| arg == "--ignored" || arg == "--include-ignored")
        || env_truthy(RUN_VISUALS_ENV)
        || env_truthy(UPDATE_VISUALS_ENV);
    let filters = parse_filters(&args);

    let selected: Vec<&VisualCase> = cases
        .iter()
        .filter(|case| {
            filters.is_empty() || filters.iter().any(|needle| case.name.contains(needle))
        })
        .collect();

    if list_only {
        for case in &selected {
            println!("{}: test", case.name);
        }
        return;
    }

    if !run_ignored {
        println!("\nrunning {} visual tests", selected.len());
        for case in &selected {
            println!("test {} ... ignored, pass `-- --ignored` to run", case.name);
        }
        println!(
            "\ntest result: ok. 0 passed; 0 failed; {} ignored\n",
            selected.len()
        );
        return;
    }

    println!("\nrunning {} visual tests", selected.len());
    let mut passed = 0usize;
    let mut failures: Vec<(&str, String)> = Vec::new();
    for case in &selected {
        print!("test {} ... ", case.name);
        match std::panic::catch_unwind(case.run) {
            Ok(()) => {
                println!("ok");
                passed += 1;
            }
            Err(payload) => {
                println!("FAILED");
                let message = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                    .unwrap_or_else(|| "panic with non-string payload".to_owned());
                failures.push((case.name, message));
            }
        }
    }

    if !failures.is_empty() {
        println!("\nfailures:\n");
        for (name, message) in &failures {
            println!("---- {name} ----\n{message}\n");
        }
        println!(
            "test result: FAILED. {passed} passed; {} failed; 0 ignored\n",
            failures.len()
        );
        std::process::exit(1);
    }

    println!("\ntest result: ok. {passed} passed; 0 failed; 0 ignored\n");
}

fn env_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        })
        .unwrap_or(false)
}

/// Extracts positional test-name substring filters from `args`, skipping the
/// value arguments of space-separated Cargo/libtest options like `--test-threads 1`.
fn parse_filters(args: &[String]) -> Vec<&str> {
    const VALUE_FLAGS: &[&str] = &[
        "--test-threads",
        "--skip",
        "--color",
        "--format",
        "--logfile",
        "-Z",
    ];
    let mut filters = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if VALUE_FLAGS.contains(&arg.as_str()) {
            let _ = iter.next();
            continue;
        }
        if !arg.starts_with('-') {
            filters.push(arg.as_str());
        }
    }
    filters
}

/// Theme appearance applied to the visual test surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VisualTheme {
    /// Light mode (`ThemeMode::Light`).
    #[default]
    Light,
    /// Dark mode (`ThemeMode::Dark`).
    Dark,
}

impl VisualTheme {
    fn mode(self) -> ThemeMode {
        match self {
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
        }
    }
}

/// Deterministic viewport and appearance configuration for [`VisualHarness`].
#[derive(Clone, Debug)]
pub struct VisualConfig {
    /// Logical window dimensions in GPUI pixels.
    pub size: Size<Pixels>,
    /// Outer padding around the editor inside the screenshot frame.
    pub padding: Pixels,
    /// Theme applied before rendering.
    pub theme: VisualTheme,
    /// Whether to focus the editor (shows the static caret when focused).
    pub focus_editor: bool,
}

impl Default for VisualConfig {
    fn default() -> Self {
        Self {
            size: size(px(760.0), px(900.0)),
            padding: px(20.0),
            theme: VisualTheme::Light,
            focus_editor: false,
        }
    }
}

impl VisualConfig {
    /// Sets the logical viewport size in pixels.
    pub fn with_size(mut self, width: f32, height: f32) -> Self {
        self.size = size(px(width), px(height));
        self
    }

    /// Sets the outer page padding in pixels.
    pub fn with_padding(mut self, padding: f32) -> Self {
        self.padding = px(padding);
        self
    }

    /// Sets the theme (`Light` or `Dark`).
    pub fn with_theme(mut self, theme: VisualTheme) -> Self {
        self.theme = theme;
        self
    }

    /// Controls whether the editor receives keyboard focus during capture.
    pub fn with_focus(mut self, focus: bool) -> Self {
        self.focus_editor = focus;
        self
    }
}

struct VisualPage {
    editor: Entity<EditorView>,
    padding: Pixels,
}

impl Render for VisualPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p(self.padding)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.editor.clone())
    }
}

/// Headless GPU window hosting an [`EditorView`] for deterministic screenshot
/// capture and golden comparison.
pub struct VisualHarness {
    cx: HeadlessAppContext,
    window: WindowHandle<VisualPage>,
    /// The hosted editor view entity.
    pub view: Entity<EditorView>,
}

impl VisualHarness {
    /// Opens a headless window with the [`EditorView`] produced by `build`,
    /// freezes caret blinking, applies `config.theme`, and settles initial frames.
    pub fn new(
        mut cx: HeadlessAppContext,
        config: VisualConfig,
        build: impl FnOnce(&mut Context<EditorView>) -> EditorView,
    ) -> Self {
        let mut build = Some(build);
        let mut editor_slot: Option<Entity<EditorView>> = None;
        let padding = config.padding;
        let mode = config.theme.mode();
        let focus_editor = config.focus_editor;

        let window = cx
            .open_window(config.size, |window, cx| {
                gpui_component::init(cx);
                Theme::change(mode, Some(window), cx);
                let build = build.take().expect("window builder runs once");
                let editor = cx.new(|cx| {
                    let mut view = build(cx);
                    // Disable caret blinking so screenshots are deterministic across timings.
                    view.take_frames_as_dear();
                    view
                });
                if focus_editor {
                    window.focus(&editor.focus_handle(cx), cx);
                }
                editor_slot = Some(editor.clone());
                cx.new(|_| VisualPage { editor, padding })
            })
            .expect("failed to open headless visual window");

        let view = editor_slot.expect("editor view initialized");
        let mut harness = Self { cx, window, view };
        harness.settle();
        harness
    }

    /// Runs pending tasks and draws frames until the scene stabilizes.
    pub fn settle(&mut self) {
        let handle = self.window.into();
        for _ in 0..12 {
            self.cx.run_until_parked();
            let pending = self
                .cx
                .update_window(handle, |_, window, cx| window.simulate_next_frame(cx))
                .expect("window stays open during settle");
            if pending == 0 {
                break;
            }
        }
        self.cx.run_until_parked();
        self.cx
            .update_window(handle, |_, window, cx| {
                let _ = window.draw(cx);
            })
            .expect("window draws final scene");
    }

    /// Runs a mutation or query against the hosted [`EditorView`] and window.
    pub fn update_editor<R>(
        &mut self,
        f: impl FnOnce(&mut EditorView, &mut Window, &mut Context<EditorView>) -> R,
    ) -> R {
        let view = self.view.clone();
        let handle = self.window.into();
        self.cx
            .update_window(handle, |_, window, cx| {
                view.update(cx, |editor, cx| f(editor, window, cx))
            })
            .expect("window stays open during update_editor")
    }

    /// Runs a closure with direct access to the [`App`] context.
    pub fn update_app<R>(&mut self, f: impl FnOnce(&mut App) -> R) -> R {
        self.cx.update(f)
    }

    /// Advances the deterministic simulated clock and settles pending frames.
    pub fn advance_clock(&mut self, duration: Duration) {
        self.cx.advance_clock(duration);
        self.settle();
    }

    /// Switches between [`VisualTheme::Light`] and [`VisualTheme::Dark`] and redraws.
    pub fn set_theme(&mut self, theme: VisualTheme) {
        let handle = self.window.into();
        self.cx
            .update_window(handle, |_, window, cx| {
                Theme::change(theme.mode(), Some(window), cx);
                window.refresh();
            })
            .expect("window stays open during set_theme");
        self.settle();
    }

    /// Resizes the headless viewport and redraws.
    pub fn resize(&mut self, width: f32, height: f32) {
        let handle = self.window.into();
        self.cx
            .update_window(handle, |_, window, _| {
                window.resize(size(px(width), px(height)));
                window.refresh();
            })
            .expect("window stays open during resize");
        self.settle();
    }

    /// Settles the window and captures the current GPU-rendered scene as an RGBA image.
    pub fn capture(&mut self) -> RgbaImage {
        self.settle();
        self.cx
            .capture_screenshot(self.window.into())
            .expect("headless renderer failed to capture screenshot")
    }

    /// Captures a screenshot and compares it against `<golden_dir>/<name>.png`.
    pub fn check_snapshot(
        &mut self,
        name: &str,
        golden_dir: &Path,
        config: &CompareConfig,
    ) -> Result<CompareReport, String> {
        let image = self.capture();
        check_visual(name, &image, golden_dir, config)
    }

    /// Captures a screenshot and asserts it matches `<golden_dir>/<name>.png`.
    pub fn assert_snapshot(&mut self, name: &str, golden_dir: &Path, config: &CompareConfig) {
        let image = self.capture();
        assert_visual(name, &image, golden_dir, config);
    }
}

#[cfg(test)]
mod tests {
    use super::parse_filters;

    #[test]
    fn parse_filters_skips_values_of_space_separated_libtest_flags() {
        let args: Vec<String> = [
            "--ignored",
            "--test-threads",
            "1",
            "--color",
            "always",
            "--nocapture",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert!(parse_filters(&args).is_empty());

        let with_filter: Vec<String> = ["--ignored", "--test-threads", "1", "diagrams", "--exact"]
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(parse_filters(&with_filter), vec!["diagrams"]);
    }
}
