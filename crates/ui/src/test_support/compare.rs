//! Pixel comparison and golden snapshot management for visual regression tests.

use std::path::{Path, PathBuf};

use image::{Rgba, RgbaImage};

/// Environment variable that overwrites golden baselines with newly captured images.
pub const UPDATE_VISUALS_ENV: &str = "LOTYPE_UPDATE_VISUALS";

/// Environment variable that saves captured images even when assertions pass.
pub const SAVE_VISUALS_ENV: &str = "LOTYPE_SAVE_VISUALS";

/// Tolerance and output settings for comparing two RGBA screenshots.
#[derive(Clone, Debug)]
pub struct CompareConfig {
    /// Maximum per-channel delta (0..=255) ignored as subpixel/antialiasing jitter.
    pub channel_tolerance: u8,
    /// Maximum fraction of pixels allowed to exceed `channel_tolerance` (0.0..=1.0).
    pub max_diff_ratio: f64,
    /// Directory where failure or inspection artifacts (`expected.png`, `actual.png`, `diff.png`) are written.
    pub artifact_dir: PathBuf,
}

impl Default for CompareConfig {
    fn default() -> Self {
        Self {
            channel_tolerance: 4,
            max_diff_ratio: 0.002,
            artifact_dir: default_artifact_dir(),
        }
    }
}

impl CompareConfig {
    /// Sets the per-channel tolerance for antialiasing differences.
    pub fn with_channel_tolerance(mut self, tolerance: u8) -> Self {
        self.channel_tolerance = tolerance;
        self
    }

    /// Sets the maximum fraction of differing pixels allowed before failing.
    pub fn with_max_diff_ratio(mut self, ratio: f64) -> Self {
        self.max_diff_ratio = ratio;
        self
    }

    /// Sets the directory where failure and diff artifacts are written.
    pub fn with_artifact_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.artifact_dir = dir.into();
        self
    }
}

/// Summary metrics produced by [`compare_images`].
#[derive(Clone, Debug, PartialEq)]
pub struct CompareReport {
    /// Dimensions `(width, height)` of the expected golden image.
    pub expected_size: (u32, u32),
    /// Dimensions `(width, height)` of the newly captured image.
    pub actual_size: (u32, u32),
    /// Total pixels compared across the union bounding box.
    pub total_pixels: u64,
    /// Number of pixels whose max RGBA channel delta exceeded `channel_tolerance`.
    pub diff_pixels: u64,
    /// Ratio `diff_pixels / total_pixels` (or `0.0` for empty images).
    pub diff_ratio: f64,
    /// Largest single-channel delta observed across all overlapping pixels.
    pub max_channel_delta: u8,
}

impl CompareReport {
    /// Returns `true` when dimensions match and `diff_ratio <= config.max_diff_ratio`.
    pub fn passed(&self, config: &CompareConfig) -> bool {
        self.expected_size == self.actual_size && self.diff_ratio <= config.max_diff_ratio
    }
}

/// Compares `expected` and `actual` according to `config`.
///
/// Returns a [`CompareReport`] and an optional visual diff image whenever at
/// least one pixel differs or image dimensions do not match.
pub fn compare_images(
    expected: &RgbaImage,
    actual: &RgbaImage,
    config: &CompareConfig,
) -> (CompareReport, Option<RgbaImage>) {
    let expected_size = expected.dimensions();
    let actual_size = actual.dimensions();
    let width = expected_size.0.max(actual_size.0);
    let height = expected_size.1.max(actual_size.1);
    let total_pixels = u64::from(width) * u64::from(height);

    let mut diff_pixels = 0u64;
    let mut max_channel_delta = 0u8;
    let mut diff = RgbaImage::new(width, height);

    for y in 0..height {
        for x in 0..width {
            let in_expected = x < expected_size.0 && y < expected_size.1;
            let in_actual = x < actual_size.0 && y < actual_size.1;
            match (in_expected, in_actual) {
                (true, true) => {
                    let e = expected.get_pixel(x, y).0;
                    let a = actual.get_pixel(x, y).0;
                    let delta = max_delta(e, a);
                    if delta > max_channel_delta {
                        max_channel_delta = delta;
                    }
                    if delta > config.channel_tolerance {
                        diff_pixels += 1;
                        diff.put_pixel(x, y, Rgba([255, 0, 128, 255]));
                    } else {
                        diff.put_pixel(x, y, dimmed_gray(a));
                    }
                }
                _ => {
                    diff_pixels += 1;
                    max_channel_delta = 255;
                    diff.put_pixel(x, y, Rgba([255, 140, 0, 255]));
                }
            }
        }
    }

    let diff_ratio = if total_pixels == 0 {
        0.0
    } else {
        diff_pixels as f64 / total_pixels as f64
    };
    let report = CompareReport {
        expected_size,
        actual_size,
        total_pixels,
        diff_pixels,
        diff_ratio,
        max_channel_delta,
    };
    let diff_image = (diff_pixels > 0 || expected_size != actual_size).then_some(diff);
    (report, diff_image)
}

/// Checks `actual` against `<golden_dir>/<name>.png`, honoring
/// [`UPDATE_VISUALS_ENV`] and [`SAVE_VISUALS_ENV`].
pub fn check_visual(
    name: &str,
    actual: &RgbaImage,
    golden_dir: &Path,
    config: &CompareConfig,
) -> Result<CompareReport, String> {
    check_visual_with_modes(
        name,
        actual,
        golden_dir,
        config,
        env_flag(UPDATE_VISUALS_ENV),
        env_flag(SAVE_VISUALS_ENV),
    )
}

/// Checks `actual` against `<golden_dir>/<name>.png` with explicit update/save flags.
pub fn check_visual_with_modes(
    name: &str,
    actual: &RgbaImage,
    golden_dir: &Path,
    config: &CompareConfig,
    update_goldens: bool,
    save_actual: bool,
) -> Result<CompareReport, String> {
    let golden_path = golden_dir.join(format!("{name}.png"));
    if update_goldens {
        save_png(&golden_path, actual)?;
        if save_actual {
            save_png(&config.artifact_dir.join(name).join("actual.png"), actual)?;
        }
        let dims = actual.dimensions();
        return Ok(CompareReport {
            expected_size: dims,
            actual_size: dims,
            total_pixels: u64::from(dims.0) * u64::from(dims.1),
            diff_pixels: 0,
            diff_ratio: 0.0,
            max_channel_delta: 0,
        });
    }

    if !golden_path.exists() {
        let actual_path = config.artifact_dir.join(name).join("actual.png");
        let _ = save_png(&actual_path, actual);
        return Err(format!(
            "missing visual golden for `{name}` at {}\n\
             saved captured image to {}\n\
             re-run with {UPDATE_VISUALS_ENV}=1 to create the baseline",
            golden_path.display(),
            actual_path.display(),
        ));
    }

    let expected = image::open(&golden_path)
        .map_err(|err| format!("failed to read golden {}: {err}", golden_path.display()))?
        .to_rgba8();
    let (report, diff) = compare_images(&expected, actual, config);

    if report.passed(config) {
        if save_actual {
            save_png(&config.artifact_dir.join(name).join("actual.png"), actual)?;
        }
        return Ok(report);
    }

    let out_dir = config.artifact_dir.join(name);
    let expected_out = out_dir.join("expected.png");
    let actual_out = out_dir.join("actual.png");
    let diff_out = out_dir.join("diff.png");
    let _ = save_png(&expected_out, &expected);
    let _ = save_png(&actual_out, actual);
    if let Some(diff_img) = &diff {
        let _ = save_png(&diff_out, diff_img);
    }

    Err(format!(
        "visual regression in `{name}`:\n\
         expected {:?}, actual {:?}\n\
         diff pixels: {} / {} ({:.4}%, limit {:.4}%), max channel delta: {} (tolerance {})\n\
         expected: {}\n\
         actual:   {}\n\
         diff:     {}\n\
         re-run with {UPDATE_VISUALS_ENV}=1 if the visual change is intentional",
        report.expected_size,
        report.actual_size,
        report.diff_pixels,
        report.total_pixels,
        report.diff_ratio * 100.0,
        config.max_diff_ratio * 100.0,
        report.max_channel_delta,
        config.channel_tolerance,
        expected_out.display(),
        actual_out.display(),
        diff_out.display(),
    ))
}

/// Asserts that `actual` matches `<golden_dir>/<name>.png`, panicking with
/// diff metrics and artifact paths on regression.
pub fn assert_visual(name: &str, actual: &RgbaImage, golden_dir: &Path, config: &CompareConfig) {
    if let Err(message) = check_visual(name, actual, golden_dir, config) {
        panic!("{message}");
    }
}

fn max_delta(a: [u8; 4], b: [u8; 4]) -> u8 {
    a.into_iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(y))
        .max()
        .unwrap_or(0)
}

fn dimmed_gray(px: [u8; 4]) -> Rgba<u8> {
    let luma = (u16::from(px[0]) * 30 + u16::from(px[1]) * 59 + u16::from(px[2]) * 11) / 100;
    let dimmed = (luma / 2 + 64).min(255) as u8;
    Rgba([dimmed, dimmed, dimmed, 255])
}

fn save_png(path: &Path, img: &RgbaImage) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    img.save(path)
        .map_err(|err| format!("failed to save {}: {err}", path.display()))
}

pub(super) fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            )
        })
        .unwrap_or(false)
}

fn default_artifact_dir() -> PathBuf {
    if let Ok(target) = std::env::var("CARGO_TARGET_DIR") {
        return PathBuf::from(target).join("visual-diffs");
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/visual-diffs")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lotype-visual-{}-{}-{id}",
            std::process::id(),
            label
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn solid(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(color))
    }

    #[test]
    fn identical_images_pass_with_zero_diff() {
        let img = solid(16, 16, [32, 64, 96, 255]);
        let cfg = CompareConfig::default();
        let (report, diff) = compare_images(&img, &img, &cfg);
        assert!(report.passed(&cfg));
        assert_eq!(report.diff_pixels, 0);
        assert_eq!(report.max_channel_delta, 0);
        assert!(diff.is_none());
    }

    #[test]
    fn jitter_within_channel_tolerance_passes() {
        let expected = solid(10, 10, [100, 100, 100, 255]);
        let mut actual = expected.clone();
        actual.put_pixel(3, 4, Rgba([103, 98, 104, 255]));
        let cfg = CompareConfig::default().with_channel_tolerance(4);
        let (report, diff) = compare_images(&expected, &actual, &cfg);
        assert!(report.passed(&cfg));
        assert_eq!(report.diff_pixels, 0);
        assert_eq!(report.max_channel_delta, 4);
        assert!(diff.is_none());
    }

    #[test]
    fn regression_exceeding_ratio_fails_and_builds_diff() {
        let expected = solid(10, 10, [255, 255, 255, 255]);
        let mut actual = expected.clone();
        for x in 0..5 {
            actual.put_pixel(x, 0, Rgba([0, 0, 0, 255]));
        }
        let cfg = CompareConfig::default()
            .with_channel_tolerance(4)
            .with_max_diff_ratio(0.01);
        let (report, diff) = compare_images(&expected, &actual, &cfg);
        assert!(!report.passed(&cfg));
        assert_eq!(report.diff_pixels, 5);
        assert_eq!(report.max_channel_delta, 255);
        let diff = diff.expect("diff image should be generated");
        assert_eq!(diff.get_pixel(0, 0).0, [255, 0, 128, 255]);
        assert_ne!(diff.get_pixel(9, 9).0, [255, 0, 128, 255]);
    }

    #[test]
    fn size_mismatch_fails_even_with_high_ratio_limit() {
        let expected = solid(8, 8, [10, 20, 30, 255]);
        let actual = solid(10, 8, [10, 20, 30, 255]);
        let cfg = CompareConfig::default().with_max_diff_ratio(1.0);
        let (report, diff) = compare_images(&expected, &actual, &cfg);
        assert!(!report.passed(&cfg));
        assert_eq!(report.expected_size, (8, 8));
        assert_eq!(report.actual_size, (10, 8));
        let diff = diff.expect("diff image for size mismatch");
        assert_eq!(diff.dimensions(), (10, 8));
        assert_eq!(diff.get_pixel(9, 0).0, [255, 140, 0, 255]);
    }

    #[test]
    fn update_and_verify_golden_round_trip() {
        let root = temp_dir("roundtrip");
        let goldens = root.join("goldens");
        let artifacts = root.join("artifacts");
        let cfg = CompareConfig::default().with_artifact_dir(&artifacts);
        let img = solid(12, 12, [40, 80, 120, 255]);

        // Missing golden reports instructions and writes actual.png.
        let err = check_visual_with_modes("sample", &img, &goldens, &cfg, false, false)
            .expect_err("missing golden must fail");
        assert!(err.contains(UPDATE_VISUALS_ENV));
        assert!(artifacts.join("sample/actual.png").exists());

        // Update mode writes golden baseline.
        let ok = check_visual_with_modes("sample", &img, &goldens, &cfg, true, false)
            .expect("update mode writes golden");
        assert_eq!(ok.diff_pixels, 0);
        assert!(goldens.join("sample.png").exists());

        // Subsequent check against golden passes.
        let verified = check_visual_with_modes("sample", &img, &goldens, &cfg, false, false)
            .expect("identical image passes");
        assert_eq!(verified.diff_pixels, 0);

        // Modified image fails and saves expected, actual, and diff PNGs.
        let changed = solid(12, 12, [200, 10, 10, 255]);
        let err = check_visual_with_modes("sample", &changed, &goldens, &cfg, false, false)
            .expect_err("changed image must fail");
        assert!(err.contains("visual regression"));
        assert!(artifacts.join("sample/expected.png").exists());
        assert!(artifacts.join("sample/actual.png").exists());
        assert!(artifacts.join("sample/diff.png").exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
