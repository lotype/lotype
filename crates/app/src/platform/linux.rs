//! Non-macOS (Linux) platform integration: Secret Service keyring and standard chrome.

use std::sync::{Arc, OnceLock};

use gpui::{SharedString, TitlebarOptions, WindowOptions};
use keyring_core::{CredentialStore, Entry, Error as KeyringError};

use super::{SERVICE_NAME, SecretStore};

pub struct KeyringStore;

fn entry(account: &str) -> Result<Entry, String> {
    static STORE: OnceLock<Arc<CredentialStore>> = OnceLock::new();
    let store = match STORE.get() {
        Some(store) => Arc::clone(store),
        None => {
            let created: Arc<CredentialStore> =
                zbus_secret_service_keyring_store::Store::new().map_err(|e| e.to_string())?;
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
        appears_transparent: false,
        traffic_light_position: None,
    });
}

pub fn read_clipboard_html() -> Option<String> {
    None
}
