//! Pure-Rust collaboration helpers: Keychain account naming, session cursor colors,
//! and human-readable status labels/details.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use lotype_client::SyncStatus;
use lotype_workspace::PageId;

/// Distinct, high-contrast cursor colors sampled randomly per collaboration session.
const SESSION_COLORS: [u32; 8] = [
    0x25_63eb, 0x05_9669, 0xd9_7706, 0xdc_2626, 0x7c_3aed, 0x08_91b2, 0xdb_2777, 0x4f_46e5,
];

/// Derives a stable OS secret-store account name for a workspace page's bearer token.
pub fn collab_secret_account(workspace_root: &Path, page_id: &PageId) -> String {
    let canonical =
        std::fs::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    let key = format!("{}\0{}", canonical.to_string_lossy(), page_id.as_str());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("collab-token-{hash:016x}")
}

/// Picks a cursor color pseudo-randomly for a session using the current clock.
pub fn random_session_color() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    SESSION_COLORS[(nanos as usize) % SESSION_COLORS.len()]
}

/// Short human-readable label for a [`SyncStatus`].
pub fn status_label(status: &SyncStatus) -> &'static str {
    match status {
        SyncStatus::Connecting => "Connecting…",
        SyncStatus::Connected => "Live",
        SyncStatus::Reconnecting { .. } => "Reconnecting…",
        SyncStatus::Unauthorized => "Unauthorized",
        SyncStatus::UpgradeRequired => "Upgrade required",
        SyncStatus::PolicyClosed => "Closed (1008)",
        SyncStatus::Disconnected => "Offline",
        _ => "Unknown",
    }
}

/// User-facing explanation for terminal or transient collaboration errors.
pub fn status_detail(status: &SyncStatus) -> Option<&'static str> {
    match status {
        SyncStatus::Unauthorized => {
            Some("Bearer token was rejected (HTTP 401). Update the token and reconnect.")
        }
        SyncStatus::UpgradeRequired => {
            Some("Relay protocol version mismatch (HTTP 426). Update Lotype or the relay.")
        }
        SyncStatus::PolicyClosed => {
            Some("Closed by relay (1008). Your token may be read-only or a frame was rejected.")
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collab_secret_account_is_scoped_per_page_and_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("Notes");
        std::fs::create_dir_all(&ws).unwrap();
        let a = collab_secret_account(&ws, &PageId::new("page-a"));
        let b = collab_secret_account(&ws, &PageId::new("page-b"));
        assert!(a.starts_with("collab-token-"));
        assert_ne!(a, b);
    }

    #[test]
    fn status_helpers_return_clear_labels_and_details() {
        assert_eq!(status_label(&SyncStatus::Connected), "Live");
        assert!(status_detail(&SyncStatus::PolicyClosed).is_some());
        assert!(status_detail(&SyncStatus::Unauthorized).is_some());
        assert!(status_detail(&SyncStatus::Connected).is_none());
    }
}
