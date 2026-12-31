//! Pure-Rust in-app updater helpers: SemVer comparison, `releases.atom` parsing,
//! SHA-256 verification, safe `.tar.gz` extraction, and atomic executable replacement.

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tar::Archive;

use crate::prefs::UpdateChannel;

/// Repository slug used for release feed and archive downloads.
pub const REPO_SLUG: &str = "lotype/lotype";

/// Releases Atom feed URL (avoids GitHub REST API rate limits on shared IPs).
pub const RELEASES_FEED_URL: &str = "https://github.com/lotype/lotype/releases.atom";

/// GitHub Releases page URL shown as a manual fallback.
pub const RELEASES_PAGE_URL: &str = "https://github.com/lotype/lotype/releases";

/// Cooldown between silent startup update checks (24 hours).
pub const AUTO_CHECK_COOLDOWN_SECS: u64 = 24 * 60 * 60;

/// Maximum uncompressed binary size accepted when extracting a release archive.
const MAX_BINARY_BYTES: u64 = 256 * 1024 * 1024;

/// Maximum plain-text length shown for inline release notes inside Settings.
const MAX_NOTES_CHARS: usize = 360;

/// Metadata for a release entry parsed from `releases.atom`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    /// Git tag name (for example, `v0.1.0-alpha.3`).
    pub tag: String,
    /// Release version string without a leading `v`.
    pub version: String,
    /// HTML URL of the release on GitHub.
    pub url: String,
    /// Short plain-text summary extracted from the release notes HTML.
    pub summary: String,
}

impl ReleaseInfo {
    /// Returns the archive filename for the given platform target, if supported.
    pub fn archive_name(target: &str) -> String {
        format!("lotype-{target}.tar.gz")
    }

    /// Returns the direct download URL for the release archive.
    pub fn archive_url(&self, target: &str) -> String {
        format!(
            "https://github.com/{REPO_SLUG}/releases/download/{}/{}",
            self.tag,
            Self::archive_name(target)
        )
    }

    /// Returns the direct download URL for the SHA-256 checksum file.
    pub fn checksum_url(&self, target: &str) -> String {
        format!("{}.sha256", self.archive_url(target))
    }
}

/// Returns the release target triple for the host platform, or `None` when
/// prebuilt release archives are not published for this OS/architecture.
pub fn current_release_target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("aarch64-apple-darwin"),
        ("macos", "x86_64") => Some("x86_64-apple-darwin"),
        _ => None,
    }
}

/// Parsed SemVer version supporting numeric and alphanumeric pre-release identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<PreId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreId {
    Num(u64),
    Alpha(String),
}

impl SemVer {
    /// Parses a SemVer string with an optional leading `v` and optional `+build` metadata.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let no_build = s.split('+').next()?;
        let (core, pre_str) = match no_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (no_build, None),
        };
        let mut nums = core.split('.');
        let major = nums.next()?.parse().ok()?;
        let minor = nums.next()?.parse().ok()?;
        let patch = nums.next()?.parse().ok()?;
        if nums.next().is_some() {
            return None;
        }
        let mut pre = Vec::new();
        if let Some(p) = pre_str {
            if p.is_empty() {
                return None;
            }
            for part in p.split('.') {
                if part.is_empty() {
                    return None;
                }
                if part.bytes().all(|b| b.is_ascii_digit()) {
                    pre.push(PreId::Num(part.parse().ok()?));
                } else {
                    pre.push(PreId::Alpha(part.to_owned()));
                }
            }
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    /// Returns whether this version has a pre-release suffix.
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A release without pre-release identifiers outranks a pre-release.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        let ord = match (a, b) {
                            (PreId::Num(x), PreId::Num(y)) => x.cmp(y),
                            (PreId::Num(_), PreId::Alpha(_)) => Ordering::Less,
                            (PreId::Alpha(_), PreId::Num(_)) => Ordering::Greater,
                            (PreId::Alpha(x), PreId::Alpha(y)) => x.cmp(y),
                        };
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Finds the highest release in `releases.atom` XML matching `channel`.
pub fn parse_latest_release(xml: &str, channel: UpdateChannel) -> Option<ReleaseInfo> {
    let mut best: Option<(SemVer, ReleaseInfo)> = None;
    let mut rest = xml;
    while let Some(start) = rest.find("<entry>") {
        let after_start = &rest[start + "<entry>".len()..];
        let Some(end) = after_start.find("</entry>") else {
            break;
        };
        let entry = &after_start[..end];
        rest = &after_start[end + "</entry>".len()..];

        let Some(url) = extract_link_href(entry) else {
            continue;
        };
        let Some(tag) = url
            .rsplit("/releases/tag/")
            .next()
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        if tag.contains('/') || tag.contains('?') {
            continue;
        }
        let Some(parsed) = SemVer::parse(tag) else {
            continue;
        };
        if channel == UpdateChannel::Stable && parsed.is_prerelease() {
            continue;
        }
        let version = tag.strip_prefix('v').unwrap_or(tag).to_owned();
        let summary = extract_tag_text(entry, "content")
            .map(|html| summarize_html_notes(&html))
            .unwrap_or_default();
        let info = ReleaseInfo {
            tag: tag.to_owned(),
            version,
            url,
            summary,
        };
        if best.as_ref().is_none_or(|(cur, _)| parsed > *cur) {
            best = Some((parsed, info));
        }
    }
    best.map(|(_, info)| info)
}

/// Returns `Some(release)` when `latest` is strictly newer than `current`.
pub fn select_newer_release(current: &str, latest: ReleaseInfo) -> Option<ReleaseInfo> {
    let cur = SemVer::parse(current)?;
    let cand = SemVer::parse(&latest.tag)?;
    (cand > cur).then_some(latest)
}

fn extract_link_href(entry: &str) -> Option<String> {
    let marker = "href=\"";
    let mut search = entry;
    while let Some(idx) = search.find("<link ") {
        let tail = &search[idx..];
        let end = tail.find('>')?;
        let tag = &tail[..end];
        if let Some(h) = tag.find(marker) {
            let val = &tag[h + marker.len()..];
            let close = val.find('"')?;
            let href = &val[..close];
            if href.contains("/releases/tag/") {
                return Some(href.to_owned());
            }
        }
        search = &tail[end + 1..];
    }
    None
}

fn extract_tag_text(entry: &str, name: &str) -> Option<String> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let start = entry.find(&open)?;
    let after_open = &entry[start + open.len()..];
    let gt = after_open.find('>')?;
    let body = &after_open[gt + 1..];
    let end = body.find(&close)?;
    Some(body[..end].to_owned())
}

fn summarize_html_notes(escaped_html: &str) -> String {
    let html = unescape_xml(escaped_html);
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => {
                in_tag = true;
                if !text.ends_with('\n') && !text.is_empty() {
                    text.push(' ');
                }
            }
            '>' => in_tag = false,
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = compact.strip_prefix("What's Changed ").unwrap_or(&compact);
    if trimmed.chars().count() <= MAX_NOTES_CHARS {
        trimmed.to_owned()
    } else {
        let cut: String = trimmed.chars().take(MAX_NOTES_CHARS).collect();
        format!("{}…", cut.trim_end())
    }
}

fn unescape_xml(input: &str) -> String {
    input
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Verifies `data` against a `<sha256>  <filename>` checksum file.
pub fn verify_sha256(data: &[u8], checksum_file: &str) -> Result<(), String> {
    let expected = checksum_file
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Checksum file is empty or malformed.".to_owned());
    }
    let digest = Sha256::digest(data);
    let actual = hex::encode(digest);
    if actual != expected {
        return Err("SHA-256 checksum mismatch; update aborted.".to_owned());
    }
    Ok(())
}

/// Extracts only the `lotype` executable from a `.tar.gz` release archive.
pub fn extract_lotype_binary(archive_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let decoder = GzDecoder::new(Cursor::new(archive_bytes));
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| format!("Invalid update archive: {e}"))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("Invalid archive entry: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("Invalid entry path: {e}"))?
            .into_owned();
        if !is_expected_binary_path(&path) {
            continue;
        }
        if !entry.header().entry_type().is_file() {
            return Err("Archive entry 'lotype' is not a regular file.".to_owned());
        }
        let size = entry.size();
        if size == 0 || size > MAX_BINARY_BYTES {
            return Err("Archive binary size is out of bounds.".to_owned());
        }
        let mut buf = Vec::with_capacity(size as usize);
        (&mut entry)
            .take(MAX_BINARY_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("Failed reading binary from archive: {e}"))?;
        if buf.len() as u64 > MAX_BINARY_BYTES {
            return Err("Archive binary exceeded maximum allowed size.".to_owned());
        }
        return Ok(buf);
    }
    Err("Release archive does not contain a 'lotype' binary.".to_owned())
}

fn is_expected_binary_path(path: &Path) -> bool {
    let mut parts = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir));
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(name)), None) if name == "lotype"
    )
}

/// Reason why the current executable cannot be safely replaced in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplaceGuard {
    /// Safe to write a sibling temp file and rename over `target`.
    Allowed(PathBuf),
    /// Cannot auto-replace; show message and offer manual Releases link.
    Blocked(String),
}

/// Checks whether `exe_path` looks safe to replace in place.
pub fn check_replace_target(exe_path: &Path) -> ReplaceGuard {
    if is_cargo_dev_build(exe_path) {
        return ReplaceGuard::Blocked(
            "Running a local Cargo build (target/debug or target/release); update manually."
                .to_owned(),
        );
    }
    let Some(parent) = exe_path.parent() else {
        return ReplaceGuard::Blocked("Could not determine install directory.".to_owned());
    };
    let probe = parent.join(format!(".lotype-write-probe-{}", std::process::id()));
    match File::create(&probe) {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            ReplaceGuard::Allowed(exe_path.to_path_buf())
        }
        Err(_) => ReplaceGuard::Blocked(format!(
            "Install directory is not writable ({}). Download the update manually.",
            parent.display()
        )),
    }
}

fn is_cargo_dev_build(exe_path: &Path) -> bool {
    let components: Vec<String> = exe_path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    components
        .windows(2)
        .any(|w| w[0] == "target" && (w[1] == "debug" || w[1] == "release"))
}

/// Atomically writes `binary` over `target`, sets `+x`, and ensures an ad-hoc
/// signature on macOS when the binary is not already validly signed.
pub fn replace_executable_atomic(target: &Path, binary: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| "Target executable has no parent directory.".to_owned())?;
    let tmp = parent.join(format!(".lotype.update.{}.tmp", std::process::id()));
    let write_res = (|| {
        let mut file =
            File::create(&tmp).map_err(|e| format!("Failed creating temp update file: {e}"))?;
        file.write_all(binary)
            .map_err(|e| format!("Failed writing update binary: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("Failed flushing update binary: {e}"))?;
        drop(file);
        set_executable_permissions(&tmp)?;
        ensure_macos_signature(&tmp);
        fs::rename(&tmp, target).map_err(|e| format!("Failed replacing executable: {e}"))?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

#[cfg(unix)]
fn set_executable_permissions(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mut perms = fs::metadata(path)
        .map_err(|e| format!("Failed reading temp binary metadata: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms)
        .map_err(|e| format!("Failed setting executable permissions: {e}"))
}

#[cfg(not(unix))]
fn set_executable_permissions(_path: &Path) -> Result<(), String> {
    Ok(())
}

fn ensure_macos_signature(path: &Path) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let already_signed = Command::new("codesign")
        .args(["--verify", "--strict"])
        .arg(path)
        .status()
        .is_ok_and(|s| s.success());
    if !already_signed {
        let _ = Command::new("codesign")
            .args([
                "--force",
                "--sign",
                "-",
                "--identifier",
                "dev.lotype.desktop",
            ])
            .arg(path)
            .status();
    }
}

/// Formats a byte count in human-readable megabytes.
pub fn format_mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    #[test]
    fn semver_orders_prereleases_and_stable_correctly() {
        let a2 = SemVer::parse("v0.1.0-alpha.2").unwrap();
        let a10 = SemVer::parse("0.1.0-alpha.10").unwrap();
        let b1 = SemVer::parse("v0.1.0-beta.1").unwrap();
        let rel = SemVer::parse("v0.1.0").unwrap();
        assert!(a2 < a10);
        assert!(a10 < b1);
        assert!(b1 < rel);
        assert!(a2.is_prerelease());
        assert!(!rel.is_prerelease());
        assert!(SemVer::parse("not-a-version").is_none());
    }

    #[test]
    fn parses_releases_atom_and_filters_by_channel() {
        let xml = r#"
        <feed>
          <entry>
            <link rel="alternate" href="https://github.com/lotype/lotype/releases/tag/v0.1.0-alpha.10"/>
            <content type="html">&lt;h2&gt;What&#39;s Changed&lt;/h2&gt;&lt;li&gt;fix: updater&lt;/li&gt;</content>
          </entry>
          <entry>
            <link rel="alternate" href="https://github.com/lotype/lotype/releases/tag/v0.1.0-alpha.2"/>
            <content type="html">&lt;p&gt;Old alpha&lt;/p&gt;</content>
          </entry>
        </feed>"#;
        let alpha = parse_latest_release(xml, UpdateChannel::Alpha).unwrap();
        assert_eq!(alpha.tag, "v0.1.0-alpha.10");
        assert!(alpha.summary.contains("fix: updater"));
        assert!(parse_latest_release(xml, UpdateChannel::Stable).is_none());
        assert!(select_newer_release("0.1.0-alpha.2", alpha.clone()).is_some());
        assert!(select_newer_release("0.1.0-alpha.10", alpha).is_none());
    }

    #[test]
    fn verifies_sha256_and_rejects_mismatch() {
        let data = b"hello lotype";
        let digest = hex::encode(Sha256::digest(data));
        let file = format!("{digest}  lotype-aarch64-apple-darwin.tar.gz\n");
        assert!(verify_sha256(data, &file).is_ok());
        assert!(verify_sha256(b"tampered", &file).is_err());
        assert!(verify_sha256(data, "bad-checksum").is_err());
    }

    #[test]
    fn extracts_only_lotype_binary_and_rejects_traversal() {
        let mut tar_bytes = Vec::new();
        {
            let gz = GzEncoder::new(&mut tar_bytes, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let payload = b"fake-lotype-binary";
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "./lotype", &payload[..])
                .unwrap();
            let gz = builder.into_inner().unwrap();
            gz.finish().unwrap();
        }
        assert_eq!(
            extract_lotype_binary(&tar_bytes).unwrap(),
            b"fake-lotype-binary"
        );

        let mut bad_tar = Vec::new();
        {
            let gz = GzEncoder::new(&mut bad_tar, Compression::default());
            let mut builder = tar::Builder::new(gz);
            let payload = b"evil";
            let mut header = tar::Header::new_gnu();
            header.set_size(payload.len() as u64);
            header.set_cksum();
            builder
                .append_data(&mut header, "other/lotype", &payload[..])
                .unwrap();
            let gz = builder.into_inner().unwrap();
            gz.finish().unwrap();
        }
        assert!(extract_lotype_binary(&bad_tar).is_err());
    }

    #[test]
    fn guards_dev_builds_and_replaces_atomically() {
        assert!(matches!(
            check_replace_target(Path::new("/tmp/lotype/target/debug/lotype")),
            ReplaceGuard::Blocked(_)
        ));
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("lotype");
        fs::write(&target, b"old").unwrap();
        assert_eq!(
            check_replace_target(&target),
            ReplaceGuard::Allowed(target.clone())
        );
        replace_executable_atomic(&target, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }
}
