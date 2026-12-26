//! Per-workspace AI configuration (API key lives only in the OS secret store).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Non-secret OpenAI-compatible endpoint settings persisted in `workspace_meta`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiConfig {
    /// Base API URL without trailing slash (e.g. `https://api.openai.com/v1`).
    pub base_url: String,
    /// Currently selected model identifier fetched from `/models`.
    pub model: String,
}

impl AiConfig {
    /// Workspace metadata key storing serialized [`AiConfig`].
    pub const META_KEY: &str = "ai_config";

    /// Returns the normalized endpoint base URL without trailing slashes.
    pub fn normalized_base_url(&self) -> String {
        self.base_url.trim().trim_end_matches('/').to_owned()
    }

    /// Loads `AiConfig` from JSON or returns the default.
    pub fn from_json(raw: Option<&str>) -> Self {
        raw.and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default()
    }

    /// Serializes this config to JSON.
    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| e.to_string())
    }
}

/// Derives a stable OS secret-store account name scoped to `workspace_root`
/// (canonicalized when present so relative or symlinked opens share the key).
pub fn secret_account_for_workspace(workspace_root: &Path) -> String {
    let canonical =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let key = canonical.to_string_lossy();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("ai-api-key-{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::secret_account_for_workspace;

    #[test]
    fn secret_account_normalizes_relative_and_symlink_paths() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("Notes");
        std::fs::create_dir_all(&real).unwrap();
        let relative = dir.path().join(".").join("Notes");
        let canonical = std::fs::canonicalize(&real).unwrap();
        assert_eq!(
            secret_account_for_workspace(&relative),
            secret_account_for_workspace(&canonical)
        );

        #[cfg(unix)]
        {
            let link = dir.path().join("NotesLink");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert_eq!(
                secret_account_for_workspace(&link),
                secret_account_for_workspace(&canonical)
            );
        }
    }
}
