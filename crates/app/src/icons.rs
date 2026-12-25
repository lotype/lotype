//! Embedded Lucide SVG icons (ISC, `assets/icons/LICENSE-LUCIDE`) so the
//! single binary requires no external asset source at runtime.

use gpui_component::Icon;

macro_rules! icons {
    ($($name:ident = $file:literal),* $(,)?) => {
        $(pub const $name: &[u8] = include_bytes!(concat!("../assets/icons/", $file, ".svg"));)*
    };
}

icons! {
    CHECK = "check",
    CHEVRONS_UP_DOWN = "chevrons-up-down",
    CHEVRON_DOWN = "chevron-down",
    CHEVRON_RIGHT = "chevron-right",
    FOLDER_OPEN = "folder-open",
    X = "x",
    SETTINGS = "settings",
    SEARCH = "search",
    PLUS = "plus",
    PENCIL = "pencil",
    TRASH = "trash-2",
    UNDO = "undo-2",
    REDO = "redo-2",
    STAR = "star",
    FILE_TEXT = "file-text",
    FILE_CODE = "file-code",
    PANEL_LEFT_CLOSE = "panel-left-close",
    PANEL_LEFT_OPEN = "panel-left-open",
    PANEL_RIGHT = "panel-right",
    REFRESH_CW = "refresh-cw",
    PRINTER = "printer",
    ELLIPSIS = "ellipsis",
    MAXIMIZE = "maximize-2",
    MINIMIZE = "minimize-2",
}

/// Constructs an [`Icon`] rendered from embedded Lucide SVG bytes.
pub fn icon(svg: &'static [u8]) -> Icon {
    Icon::default().data(svg)
}
