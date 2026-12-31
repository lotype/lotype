//! Thin platform abstraction layer so macOS-specific chrome and secret storage
//! stay isolated behind `#[cfg(target_os = "...")]` without hardcoding macOS.

#[cfg(not(target_os = "macos"))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

use std::sync::Arc;

use gpui::{WindowOptions, px, size};

/// Keychain / OS secret storage identifier namespace.
pub const SERVICE_NAME: &str = "dev.lotype.desktop";

/// OS-backed storage for per-workspace secrets (such as LLM API keys).
pub trait SecretStore: Send + Sync {
    /// Reads a secret stored under `account`.
    fn get(&self, account: &str) -> Result<Option<String>, String>;
    /// Saves or overwrites a secret under `account`.
    fn set(&self, account: &str, value: &str) -> Result<(), String>;
    /// Deletes a secret stored under `account` if present.
    fn delete(&self, account: &str) -> Result<(), String>;
}

/// Default secret store for the current OS (Keychain on macOS, Secret Service on Linux).
pub fn default_secret_store() -> Arc<dyn SecretStore> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::KeyringStore)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(linux::KeyringStore)
    }
}

/// Default window options adapted to the host platform (integrated title bar on macOS).
pub fn window_options(title: &str) -> WindowOptions {
    let mut opts = WindowOptions {
        window_min_size: Some(size(px(820.), px(540.))),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    {
        macos::configure_window(&mut opts, title);
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::configure_window(&mut opts, title);
    }
    opts
}

/// Left padding (in px) reserved for native window traffic lights in the top bar.
pub fn traffic_light_inset() -> f32 {
    #[cfg(target_os = "macos")]
    {
        80.0
    }
    #[cfg(not(target_os = "macos"))]
    {
        12.0
    }
}

/// Reads rich `text/html` content from the host clipboard when supported.
pub fn read_clipboard_html() -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        macos::read_clipboard_html()
    }
    #[cfg(not(target_os = "macos"))]
    {
        linux::read_clipboard_html()
    }
}

/// Caps decoded clipboard HTML reads to 4 MiB (8 MiB of hex).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MAX_HTML_HEX: usize = 8 << 20;

/// Parses `osascript -e 'the clipboard as «class HTML»'` output into UTF-8 HTML.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn parse_osascript_html_hex(output: &str) -> Option<String> {
    let trimmed = output.trim();
    let inner = trimmed.strip_prefix("«data HTML")?.strip_suffix('»')?;
    if inner.is_empty() || inner.len() > MAX_HTML_HEX {
        return None;
    }
    let bytes = hex::decode(inner).ok()?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::parse_osascript_html_hex;

    #[test]
    fn parses_osascript_html_hex_payload() {
        let html = "<h2>Hello</h2>";
        let payload = format!("«data HTML{}»\n", hex::encode(html));
        assert_eq!(parse_osascript_html_hex(&payload).as_deref(), Some(html));
        assert_eq!(parse_osascript_html_hex("«data HTML»"), None);
        assert_eq!(parse_osascript_html_hex("«data RTFD00»"), None);
        assert_eq!(parse_osascript_html_hex("«data HTMLzz»"), None);
    }
}
