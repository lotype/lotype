//! Native GPUI workspace shell: sidebar, tabs, page header, right inspector,
//! command palette, export dialog, settings dialog, and welcome picker.

mod app_features;
mod app_keys;
mod app_page;
mod app_window;
mod app_workspace;
mod collab;
mod collab_helpers;
mod collab_panel;
mod command_palette;
mod emoji_picker;
mod export_dialog;
mod inspector;
mod page_cache;
mod page_menu;
mod settings_dialog;
mod sidebar;
mod tabs;
mod trash_section;
mod updater;
mod updater_panel;
mod vault_menu;
mod welcome;

use lotype_core::{BlockId, Document, Schema, block};

pub use app_keys::{CloseWindow, MinimizeWindow, Quit};
pub use app_window::AppWindow;

/// Active tab inside the right inspector drawer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InspectorTab {
    /// Heading outline extracted from the active page.
    #[default]
    Outline,
    /// Built-in metadata editor (title, icon, tags, favorite, timestamps).
    Properties,
    /// Incoming wikilinks indexed in SQLite.
    Backlinks,
    /// Whole-document AI chat panel.
    Ai,
    /// Per-page realtime collaboration settings, status, and collaborators.
    Collab,
}

impl InspectorTab {
    /// Ordered tabs shown in the inspector header.
    pub const ALL: [Self; 5] = [
        Self::Outline,
        Self::Properties,
        Self::Backlinks,
        Self::Ai,
        Self::Collab,
    ];

    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Outline => "Outline",
            Self::Properties => "Properties",
            Self::Backlinks => "Backlinks",
            Self::Ai => "AI",
            Self::Collab => "Collab",
        }
    }
}

/// One heading entry shown in the Outline inspector tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineEntry {
    /// Target block ID in the active document.
    pub block: BlockId,
    /// Heading level (`1..=5`).
    pub level: u8,
    /// Plain-text heading label.
    pub text: String,
}

/// Builds the full Lotype desktop schema (built-in blocks, math, diagram, and `page_link` atoms).
pub fn build_schema() -> Schema {
    lotype_workspace::wikilink::extend_schema(lotype_diagram::extend_schema(
        lotype_math::extend_schema(Schema::builtin()),
    ))
}

/// Extracts heading entries in document order for the Outline panel.
pub fn extract_outline(doc: &Document) -> Vec<OutlineEntry> {
    doc.blocks()
        .into_iter()
        .filter_map(|id| {
            if doc.block_type(id).ok().as_deref() != Some(block::HEADING) {
                return None;
            }
            let level = doc.heading_level(id).clamp(1, 5) as u8;
            let text = doc.plain_text(id).unwrap_or_default();
            Some(OutlineEntry {
                block: id,
                level,
                text: if text.trim().is_empty() {
                    "Untitled heading".to_owned()
                } else {
                    text
                },
            })
        })
        .collect()
}

/// Formats a Unix millisecond timestamp as a short readable label.
pub fn format_timestamp(ms: i64) -> String {
    if ms <= 0 {
        return "—".to_owned();
    }
    let secs = ms / 1000;
    let days = secs / 86_400;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Converts days since Unix epoch to `(year, month, day)` (Howard Hinnant algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    (y, m as u32, d as u32)
}

/// Formats a short word count for a document.
pub fn word_count(doc: &Document) -> usize {
    lotype_workspace::wikilink::inline_content_blocks(doc)
        .into_iter()
        .filter_map(|id| doc.plain_text(id).ok())
        .map(|text| text.split_whitespace().count())
        .sum()
}
