//! GPUI state and async orchestration for the one-click in-app updater.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use gpui::{Context, Task, Window};

use super::AppWindow;
use crate::prefs::UpdateChannel;
use crate::updater::{
    AUTO_CHECK_COOLDOWN_SECS, RELEASES_FEED_URL, ReleaseInfo, ReplaceGuard, check_replace_target,
    current_release_target, extract_lotype_binary, parse_latest_release, replace_executable_atomic,
    select_newer_release, verify_sha256,
};

/// Current lifecycle state displayed by the Settings `Updates` section and sidebar pill.
#[derive(Debug, Clone)]
pub enum UpdateStatus {
    /// No check has run yet in this session.
    Idle,
    /// Fetching `releases.atom`.
    Checking,
    /// Running binary is already on the latest matching release.
    UpToDate,
    /// Running on `Stable` channel while no stable release exists yet.
    NoStableRelease,
    /// A newer release is available for download.
    Available(ReleaseInfo),
    /// Downloading and verifying the release archive.
    Downloading {
        /// Release being downloaded.
        release: ReleaseInfo,
        /// Bytes downloaded so far.
        downloaded: u64,
        /// Total expected bytes from `Content-Length`, if sent by the server.
        total: Option<u64>,
    },
    /// Verifying SHA-256, extracting binary, and replacing the executable on disk.
    Installing(ReleaseInfo),
    /// Replacement succeeded; relaunching will run the new version.
    ReadyToRestart(ReleaseInfo),
    /// Replace cannot run in place (dev build, unwritable folder, or unsupported OS).
    Blocked {
        /// Release that was detected.
        release: ReleaseInfo,
        /// Human-readable reason in-place install is disabled.
        reason: String,
    },
    /// Last check, download, or install failed.
    Failed(String),
}

/// Interactive state for the in-app updater.
pub struct UpdaterState {
    pub(crate) status: UpdateStatus,
    pub(crate) cancel_flag: Option<Arc<AtomicBool>>,
    pub(crate) _task: Option<Task<()>>,
}

impl Default for UpdaterState {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            cancel_flag: None,
            _task: None,
        }
    }
}

impl UpdaterState {
    /// Returns the detected release when an update is actionable or being applied.
    pub(crate) fn visible_release(&self, skipped: Option<&str>) -> Option<&ReleaseInfo> {
        match &self.status {
            UpdateStatus::Available(info) | UpdateStatus::Blocked { release: info, .. }
                if skipped != Some(info.tag.as_str()) =>
            {
                Some(info)
            }
            UpdateStatus::Downloading { release, .. }
            | UpdateStatus::Installing(release)
            | UpdateStatus::ReadyToRestart(release) => Some(release),
            _ => None,
        }
    }
}

enum DownloadEvent {
    Progress { downloaded: u64, total: Option<u64> },
    Installing,
    Done,
    Cancelled,
    Error(String),
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn build_http_client(total_timeout: Option<Duration>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("lotype-desktop/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15));
    if let Some(t) = total_timeout {
        builder = builder.timeout(t);
    }
    builder
        .build()
        .map_err(|e| format!("Failed creating HTTP client: {e}"))
}

impl AppWindow {
    /// Triggers a silent startup update check if enabled and past the 24-hour cooldown.
    pub(crate) fn maybe_auto_check_updates(&mut self, cx: &mut Context<Self>) {
        if !self.prefs.auto_check_updates {
            return;
        }
        let now = now_secs();
        if let Some(last) = self.prefs.last_update_check
            && now.saturating_sub(last) < AUTO_CHECK_COOLDOWN_SECS
        {
            return;
        }
        self.check_for_updates(false, cx);
    }

    /// Checks `releases.atom` for a newer release matching the configured channel.
    pub(crate) fn check_for_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.updater.status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Installing(_)
        ) {
            return;
        }
        if manual {
            self.updater.status = UpdateStatus::Checking;
            cx.notify();
        }
        let channel = self.prefs.update_channel;
        let rt = self.runtime.clone();
        let current = env!("CARGO_PKG_VERSION");

        let task = cx.spawn(async move |this, cx| {
            let res = rt
                .spawn(async move {
                    let client = build_http_client(Some(Duration::from_secs(20)))?;
                    let body = client
                        .get(RELEASES_FEED_URL)
                        .send()
                        .await
                        .map_err(|e| format!("Update check failed: {e}"))?
                        .error_for_status()
                        .map_err(|e| format!("Update feed returned error: {e}"))?
                        .text()
                        .await
                        .map_err(|e| format!("Failed reading update feed: {e}"))?;
                    Ok::<_, String>(parse_latest_release(&body, channel))
                })
                .await
                .unwrap_or_else(|e| Err(format!("Update task failed: {e}")));

            let _ = this.update(cx, |view, cx| {
                if let Ok(latest) = res {
                    view.prefs.last_update_check = Some(now_secs());
                    let _ = view.prefs.save();
                    view.updater.status = match latest {
                        None if channel == UpdateChannel::Stable => UpdateStatus::NoStableRelease,
                        None => UpdateStatus::UpToDate,
                        Some(info) => match select_newer_release(current, info) {
                            None => UpdateStatus::UpToDate,
                            Some(newer) => classify_available_release(newer),
                        },
                    };
                } else if manual && let Err(err) = res {
                    view.updater.status = UpdateStatus::Failed(err);
                }
                cx.notify();
            });
        });
        self.updater._task = Some(task);
    }

    /// Downloads, verifies SHA-256, extracts, and atomically installs the available release.
    pub(crate) fn download_and_install_update(&mut self, cx: &mut Context<Self>) {
        let release = match &self.updater.status {
            UpdateStatus::Available(info) => info.clone(),
            _ => return,
        };
        let Some(target) = current_release_target() else {
            self.updater.status = UpdateStatus::Blocked {
                release,
                reason: format!(
                    "No prebuilt binary for {}-{}. Download manually from GitHub Releases.",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            };
            cx.notify();
            return;
        };
        let exe_path = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                self.updater.status =
                    UpdateStatus::Failed(format!("Could not locate executable: {e}"));
                cx.notify();
                return;
            }
        };
        let install_target = match check_replace_target(&exe_path) {
            ReplaceGuard::Allowed(path) => path,
            ReplaceGuard::Blocked(reason) => {
                self.updater.status = UpdateStatus::Blocked { release, reason };
                cx.notify();
                return;
            }
        };

        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        self.updater.cancel_flag = Some(cancel);
        self.updater.status = UpdateStatus::Downloading {
            release: release.clone(),
            downloaded: 0,
            total: None,
        };
        cx.notify();

        let (tx, rx) = async_channel::unbounded::<DownloadEvent>();
        let rel_worker = release.clone();
        self.runtime.spawn(async move {
            let outcome =
                run_download_and_install(&rel_worker, target, install_target, cancel_worker, &tx)
                    .await;
            match outcome {
                Ok(true) => {
                    let _ = tx.send(DownloadEvent::Done).await;
                }
                Ok(false) => {
                    let _ = tx.send(DownloadEvent::Cancelled).await;
                }
                Err(err) => {
                    let _ = tx.send(DownloadEvent::Error(err)).await;
                }
            }
        });

        let task = cx.spawn(async move |this, cx| {
            while let Ok(evt) = rx.recv().await {
                let keep = this
                    .update(cx, |view, cx| {
                        match evt {
                            DownloadEvent::Progress { downloaded, total } => {
                                view.updater.status = UpdateStatus::Downloading {
                                    release: release.clone(),
                                    downloaded,
                                    total,
                                };
                            }
                            DownloadEvent::Installing => {
                                view.updater.status = UpdateStatus::Installing(release.clone());
                            }
                            DownloadEvent::Done => {
                                view.updater.cancel_flag = None;
                                view.updater.status = UpdateStatus::ReadyToRestart(release.clone());
                            }
                            DownloadEvent::Cancelled => {
                                view.updater.cancel_flag = None;
                                view.updater.status = UpdateStatus::Available(release.clone());
                            }
                            DownloadEvent::Error(err) => {
                                view.updater.cancel_flag = None;
                                view.updater.status = UpdateStatus::Failed(err);
                            }
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !keep {
                    break;
                }
            }
        });
        self.updater._task = Some(task);
    }

    /// Cancels an active update download.
    pub(crate) fn cancel_update_download(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.updater.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    /// Dismisses the sidebar pill for the currently available release tag.
    pub(crate) fn skip_available_update(&mut self, cx: &mut Context<Self>) {
        let tag = match &self.updater.status {
            UpdateStatus::Available(info) | UpdateStatus::Blocked { release: info, .. } => {
                Some(info.tag.clone())
            }
            _ => None,
        };
        if let Some(tag) = tag {
            self.prefs.skipped_update_version = Some(tag);
            let _ = self.prefs.save();
            cx.notify();
        }
    }

    /// Toggles automatic silent startup update checks.
    pub(crate) fn toggle_auto_check_updates(&mut self, cx: &mut Context<Self>) {
        self.prefs.auto_check_updates = !self.prefs.auto_check_updates;
        let _ = self.prefs.save();
        cx.notify();
    }

    /// Switches between `Alpha` (includes pre-releases) and `Stable` release channels.
    pub(crate) fn set_update_channel(&mut self, channel: UpdateChannel, cx: &mut Context<Self>) {
        if self.prefs.update_channel == channel {
            return;
        }
        self.prefs.update_channel = channel;
        self.prefs.skipped_update_version = None;
        let _ = self.prefs.save();
        self.check_for_updates(true, cx);
    }

    /// Flushes dirty saves, relaunches the updated executable, and quits this instance.
    pub(crate) fn restart_to_update(&mut self, cx: &mut Context<Self>) {
        let waiters = self.flush_dirty_and_waiters(cx);
        let exe = std::env::current_exe().ok();
        cx.spawn(async move |_, cx| {
            for rx in waiters {
                let _ = rx.recv().await;
            }
            if let Some(path) = exe {
                let _ = Command::new(path).spawn();
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    /// Opens the Settings dialog (where the `Updates` section lives).
    pub(crate) fn open_updates_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(window, cx);
    }
}

fn classify_available_release(info: ReleaseInfo) -> UpdateStatus {
    if current_release_target().is_none() {
        return UpdateStatus::Blocked {
            release: info,
            reason: format!(
                "No prebuilt binary for {}-{}.",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        };
    }
    match std::env::current_exe() {
        Ok(exe) => match check_replace_target(&exe) {
            ReplaceGuard::Allowed(_) => UpdateStatus::Available(info),
            ReplaceGuard::Blocked(reason) => UpdateStatus::Blocked {
                release: info,
                reason,
            },
        },
        Err(e) => UpdateStatus::Blocked {
            release: info,
            reason: format!("Could not locate executable: {e}"),
        },
    }
}

async fn run_download_and_install(
    release: &ReleaseInfo,
    target: &str,
    install_target: PathBuf,
    cancel: Arc<AtomicBool>,
    tx: &async_channel::Sender<DownloadEvent>,
) -> Result<bool, String> {
    let checksum_client = build_http_client(Some(Duration::from_secs(20)))?;
    let checksum_text = checksum_client
        .get(release.checksum_url(target))
        .send()
        .await
        .map_err(|e| format!("Failed downloading checksum: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Checksum file unavailable: {e}"))?
        .text()
        .await
        .map_err(|e| format!("Failed reading checksum: {e}"))?;

    if cancel.load(Ordering::Relaxed) {
        return Ok(false);
    }

    let dl_client = build_http_client(None)?;
    let resp = dl_client
        .get(release.archive_url(target))
        .send()
        .await
        .map_err(|e| format!("Failed downloading update: {e}"))?
        .error_for_status()
        .map_err(|e| format!("Update archive unavailable: {e}"))?;
    let total = resp.content_length();
    let mut bytes = Vec::with_capacity(total.unwrap_or(0).min(128 * 1024 * 1024) as usize);
    let mut stream = resp.bytes_stream();
    let mut last_reported = 0u64;

    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let chunk = chunk.map_err(|e| format!("Download interrupted: {e}"))?;
        bytes.extend_from_slice(&chunk);
        let downloaded = bytes.len() as u64;
        if downloaded.saturating_sub(last_reported) >= 128 * 1024 || Some(downloaded) == total {
            last_reported = downloaded;
            let _ = tx.send(DownloadEvent::Progress { downloaded, total }).await;
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return Ok(false);
    }

    let _ = tx.send(DownloadEvent::Installing).await;
    tokio::task::spawn_blocking(move || {
        verify_sha256(&bytes, &checksum_text)?;
        let binary = extract_lotype_binary(&bytes)?;
        replace_executable_atomic(&install_target, &binary)
    })
    .await
    .map_err(|e| format!("Install task failed: {e}"))??;
    Ok(true)
}
