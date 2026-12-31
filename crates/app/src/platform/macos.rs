//! macOS platform integration: Keychain secret storage, integrated transparent
//! title bar, and translucent window vibrancy.

use std::sync::{Arc, OnceLock};

use gpui::{SharedString, TitlebarOptions, WindowBackgroundAppearance, WindowOptions, point, px};
use keyring_core::{CredentialStore, Entry, Error as KeyringError};

use super::{SERVICE_NAME, SecretStore};

pub struct KeyringStore;

fn entry(account: &str) -> Result<Entry, String> {
    static STORE: OnceLock<Arc<CredentialStore>> = OnceLock::new();
    let store = match STORE.get() {
        Some(store) => Arc::clone(store),
        None => {
            let created: Arc<CredentialStore> =
                apple_native_keyring_store::keychain::Store::new().map_err(|e| e.to_string())?;
            Arc::clone(STORE.get_or_init(|| created))
        }
    };
    Entry::new_in_store(&store, SERVICE_NAME, account).map_err(|e| e.to_string())
}

impl SecretStore for KeyringStore {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        let entry = entry(account)?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        let entry = entry(account)?;
        entry.set_password(value).map_err(|e| e.to_string())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        let entry = entry(account)?;
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(err) => Err(err.to_string()),
        }
    }
}

pub fn configure_window(opts: &mut WindowOptions, title: &str) {
    opts.titlebar = Some(TitlebarOptions {
        title: Some(SharedString::from(title.to_owned())),
        appears_transparent: true,
        // Centered vertically inside the 40px top bar.
        traffic_light_position: Some(point(px(14.), px(13.))),
    });
    // Keep the window opaque so macOS renders desaturated gray inactive traffic
    // lights with reliable contrast instead of washing out behind BlurredView.
    opts.window_background = WindowBackgroundAppearance::Opaque;
}

/// Reads `NSPasteboard`'s HTML flavor without `unsafe` FFI by querying
/// `osascript` for `«class HTML»` and hex-decoding the UTF-8 payload.
pub fn read_clipboard_html() -> Option<String> {
    let output = std::process::Command::new("osascript")
        .args(["-e", "the clipboard as «class HTML»"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = std::str::from_utf8(&output.stdout).ok()?;
    super::parse_osascript_html_hex(stdout)
}
