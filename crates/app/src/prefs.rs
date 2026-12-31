//! Cross-workspace application preferences stored in the user config directory.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Selectable editor body font family.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditorFontChoice {
    /// System sans-serif.
    #[default]
    Sans,
    /// Editorial serif.
    Serif,
    /// Monospace writing font.
    Mono,
}

impl EditorFontChoice {
    /// Human-readable label shown in UI selectors.
    pub fn label(self) -> &'static str {
        match self {
            Self::Sans => "Sans",
            Self::Serif => "Serif",
            Self::Mono => "Mono",
        }
    }

    /// CSS/GPUI font family name suited to the host OS.
    pub fn family(self) -> &'static str {
        match self {
            Self::Sans => {
                if cfg!(target_os = "macos") {
                    ".SystemUIFont"
                } else {
                    "sans-serif"
                }
            }
            Self::Serif => {
                if cfg!(target_os = "macos") {
                    "Georgia"
                } else {
                    "serif"
                }
            }
            Self::Mono => {
                if cfg!(target_os = "macos") {
                    "Menlo"
                } else {
                    "monospace"
                }
            }
        }
    }
}

/// Selectable application color theme preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreference {
    /// Follow the operating system Light / Dark appearance.
    #[default]
    System,
    /// Always use the light theme.
    Light,
    /// Always use the dark theme.
    Dark,
}

impl ThemePreference {
    /// Human-readable label shown in Settings.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// Selectable vertical block spacing preset for the editor canvas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditorSpacingChoice {
    /// Tight spacing matching the original SDK defaults.
    Compact,
    /// Balanced reading/writing rhythm.
    #[default]
    Comfortable,
    /// Airy spacing for long-form prose.
    Relaxed,
}

impl EditorSpacingChoice {
    /// Human-readable label shown in Settings.
    pub fn label(self) -> &'static str {
        match self {
            Self::Compact => "Compact",
            Self::Comfortable => "Comfortable",
            Self::Relaxed => "Relaxed",
        }
    }

    /// Converts this preference to [`lotype_ui::EditorSpacing`].
    pub fn to_spacing(self) -> lotype_ui::EditorSpacing {
        match self {
            Self::Compact => lotype_ui::EditorSpacing::compact(),
            Self::Comfortable => lotype_ui::EditorSpacing::comfortable(),
            Self::Relaxed => lotype_ui::EditorSpacing::relaxed(),
        }
    }
}

/// Release channel followed by the in-app updater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateChannel {
    /// Follow pre-release alpha/beta builds as well as stable releases.
    Alpha,
    /// Follow stable releases without a pre-release suffix only.
    Stable,
}

impl UpdateChannel {
    /// Human-readable label shown in Settings.
    pub fn label(self) -> &'static str {
        match self {
            Self::Alpha => "Alpha",
            Self::Stable => "Stable",
        }
    }

    /// Default channel matching the currently running binary version.
    pub fn for_current_version() -> Self {
        if env!("CARGO_PKG_VERSION").contains('-') {
            Self::Alpha
        } else {
            Self::Stable
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_update_channel() -> UpdateChannel {
    UpdateChannel::for_current_version()
}

/// Persistent preferences shared across workspaces.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPrefs {
    /// Recently opened `.lotypews/` directories (most recent first).
    pub recent_workspaces: Vec<PathBuf>,
    /// Last opened workspace directory.
    pub last_workspace: Option<PathBuf>,
    /// Application color theme preference (`System` follows OS Light/Dark).
    #[serde(default)]
    pub theme_preference: ThemePreference,
    /// Selected editor font family.
    pub editor_font: EditorFontChoice,
    /// Selected vertical spacing between editor blocks.
    #[serde(default)]
    pub editor_spacing: EditorSpacingChoice,
    /// Maximum centered reading column width in pixels.
    pub reading_width: f32,
    /// Collaboration display name entered on first Share/Connect.
    #[serde(default)]
    pub collab_display_name: Option<String>,
    /// Whether to silently check for updates on launch (24h cooldown).
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    /// Release channel checked by the in-app updater.
    #[serde(default = "default_update_channel")]
    pub update_channel: UpdateChannel,
    /// Unix timestamp (seconds) of the last completed update check.
    #[serde(default)]
    pub last_update_check: Option<u64>,
    /// Release tag dismissed via "Skip this version".
    #[serde(default)]
    pub skipped_update_version: Option<String>,
}

impl Default for AppPrefs {
    fn default() -> Self {
        Self {
            recent_workspaces: Vec::new(),
            last_workspace: None,
            theme_preference: ThemePreference::System,
            editor_font: EditorFontChoice::Sans,
            editor_spacing: EditorSpacingChoice::Comfortable,
            reading_width: 720.0,
            collab_display_name: None,
            auto_check_updates: true,
            update_channel: UpdateChannel::for_current_version(),
            last_update_check: None,
            skipped_update_version: None,
        }
    }
}

impl AppPrefs {
    /// Default preferences file path (`<config_dir>/lotype/prefs.json`).
    pub fn default_path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("lotype").join("prefs.json"))
    }

    /// Loads preferences from disk, falling back to defaults when missing or unreadable,
    /// and pruning recent workspace entries whose bundle no longer exists.
    pub fn load() -> Self {
        let mut prefs = Self::default_path()
            .and_then(|path| Self::load_from(&path).ok())
            .unwrap_or_default();
        if prefs.prune_missing_workspaces() {
            let _ = prefs.save();
        }
        prefs
    }

    /// Loads preferences from a specific file path.
    pub fn load_from(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| e.to_string())
    }

    /// Saves preferences to the default config file path.
    pub fn save(&self) -> Result<(), String> {
        let Some(path) = Self::default_path() else {
            return Ok(());
        };
        self.save_to(&path)
    }

    /// Saves preferences to a specific file path.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| e.to_string())
    }

    /// Moves `path` to the front of `recent_workspaces` (canonicalized, capped at 12 entries).
    pub fn record_workspace(&mut self, path: PathBuf) {
        let canonical = fs::canonicalize(&path).unwrap_or(path);
        self.recent_workspaces
            .retain(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()) != canonical);
        self.recent_workspaces.insert(0, canonical.clone());
        self.recent_workspaces.truncate(12);
        self.last_workspace = Some(canonical);
    }

    /// Removes `path` from `recent_workspaces` and clears `last_workspace` if it matched.
    pub fn remove_workspace(&mut self, path: &Path) {
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.recent_workspaces
            .retain(|p| p != path && fs::canonicalize(p).unwrap_or_else(|_| p.clone()) != target);
        if self.last_workspace.as_deref() == Some(path)
            || self
                .last_workspace
                .as_ref()
                .is_some_and(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()) == target)
        {
            self.last_workspace = self.recent_workspaces.first().cloned();
        }
    }

    /// Drops recent workspace entries whose `workspace.db` no longer exists on disk.
    /// Returns `true` if any entry was removed.
    pub fn prune_missing_workspaces(&mut self) -> bool {
        let before = self.recent_workspaces.len();
        let mut seen = Vec::new();
        self.recent_workspaces.retain(|p| {
            if !p.join("workspace.db").exists() {
                return false;
            }
            let key = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            if seen.contains(&key) {
                return false;
            }
            seen.push(key);
            true
        });
        if self
            .last_workspace
            .as_ref()
            .is_some_and(|p| !p.join("workspace.db").exists())
        {
            self.last_workspace = self.recent_workspaces.first().cloned();
        }
        self.recent_workspaces.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_recent_dedup() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prefs.json");
        let mut prefs = AppPrefs::default();
        prefs.record_workspace(PathBuf::from("/tmp/a.lotypews"));
        prefs.record_workspace(PathBuf::from("/tmp/b.lotypews"));
        prefs.record_workspace(PathBuf::from("/tmp/a.lotypews"));
        prefs.editor_font = EditorFontChoice::Serif;
        prefs.save_to(&file).unwrap();

        let loaded = AppPrefs::load_from(&file).unwrap();
        assert_eq!(loaded.editor_font, EditorFontChoice::Serif);
        assert_eq!(loaded.recent_workspaces.len(), 2);
        assert_eq!(
            loaded.recent_workspaces[0],
            PathBuf::from("/tmp/a.lotypews")
        );
    }

    #[test]
    fn prunes_missing_workspaces_and_removes_explicitly() {
        let dir = tempfile::tempdir().unwrap();
        let valid = dir.path().join("Valid.lotypews");
        std::fs::create_dir_all(&valid).unwrap();
        std::fs::write(valid.join("workspace.db"), b"").unwrap();
        let missing = dir.path().join("Deleted.lotypews");

        let mut prefs = AppPrefs::default();
        prefs.record_workspace(missing.clone());
        prefs.record_workspace(valid.clone());
        prefs.last_workspace = Some(missing);
        assert!(prefs.prune_missing_workspaces());
        assert_eq!(prefs.recent_workspaces.len(), 1);
        assert_eq!(
            prefs.last_workspace,
            prefs.recent_workspaces.first().cloned()
        );

        prefs.remove_workspace(&valid);
        assert!(prefs.recent_workspaces.is_empty());
        assert!(prefs.last_workspace.is_none());
    }
}
