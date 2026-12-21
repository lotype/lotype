//! macOS platform integration: Keychain secret storage, integrated transparent
//! title bar, and translucent window vibrancy.

use gpui::{SharedString, TitlebarOptions, WindowBackgroundAppearance, WindowOptions, point, px};

use super::{SERVICE_NAME, SecretStore};

pub struct KeyringStore;

impl SecretStore for KeyringStore {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        let entry = keyring::Entry::new(SERVICE_NAME, account).map_err(|e| e.to_string())?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.to_string()),
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(SERVICE_NAME, account).map_err(|e| e.to_string())?;
        entry.set_password(value).map_err(|e| e.to_string())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        let entry = keyring::Entry::new(SERVICE_NAME, account).map_err(|e| e.to_string())?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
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
