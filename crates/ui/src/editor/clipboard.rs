//! Copy, cut and paste. The clipboard holds the selection as Markdown (or
//! plain tab-separated text for table cells / raw text for single code blocks)
//! for other applications, and whole as a Loro document snapshot for editors
//! like this one so underline, colors, and atoms round-trip losslessly.

use std::rc::Rc;

use gpui::{ClipboardItem, Context};
use lotype_core::{Role, Selection, looks_like_markdown};
use lotype_storage::restore_with_schema;

use super::EditorView;

type HtmlReader = Rc<dyn Fn() -> Option<String>>;

/// Optional platform HTML clipboard reader configured by the host application.
#[derive(Default)]
pub(super) struct Clipboard {
    html_reader: Option<HtmlReader>,
}

/// Starts the document kept with the text, as Loro bytes in hex. Every
/// GPUI application keeps its metadata under the same pasteboard type,
/// Zed its own JSON.
const TAG: &str = "lotype/loro\n";

/// The most copied bytes read back, in hex: any application can put
/// metadata on the clipboard, and Loro's blocks unpack to any size.
const MAX_HEX: usize = 64 << 20;

impl EditorView {
    /// Supplies an optional reader for rich `text/html` clipboard content on
    /// platforms where GPUI's clipboard item only exposes plain text (for
    /// example macOS `NSPasteboard` HTML).
    ///
    /// Ignored when Loro metadata is present, when the plain text already
    /// looks like block-level Markdown, or on `Mod-Shift-V` plain paste.
    pub fn with_html_clipboard_reader(
        mut self,
        reader: impl Fn() -> Option<String> + 'static,
    ) -> Self {
        self.clipboard.html_reader = Some(Rc::new(reader));
        self
    }

    /// Puts the selected text on the clipboard. Returns whether there was some.
    pub(crate) fn copy(&mut self, cx: &mut Context<Self>) -> bool {
        let doc = self.editor.document();
        let selection = self.editor.selection().cloned();
        let (slice, raw_plain) = match &selection {
            Some(Selection::Text { anchor, head }) if anchor != head => {
                let single_code =
                    anchor.block == head.block && doc.role(anchor.block) == Role::Code;
                (doc.slice(*anchor, *head), single_code)
            }
            Some(Selection::Blocks(blocks)) => (doc.slice_blocks(blocks), false),
            Some(Selection::Cells { anchor, head }) => (doc.slice_cells(*anchor, *head), true),
            _ => return false,
        };
        let Ok(slice) = slice else {
            return false;
        };
        let Ok(bytes) = slice.export_snapshot() else {
            return false;
        };
        // A cut can only proceed if its complete contents can be pasted back.
        if bytes.len() > MAX_HEX / 2 {
            return false;
        }
        let text = if raw_plain {
            slice.to_plain_text()
        } else {
            let md = slice.to_markdown();
            let trimmed = md.trim_end_matches('\n');
            if trimmed.is_empty() {
                slice.to_plain_text()
            } else {
                trimmed.to_owned()
            }
        };
        let mut metadata = String::with_capacity(TAG.len() + bytes.len() * 2);
        metadata.push_str(TAG);
        for byte in bytes {
            metadata.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
            metadata.push(char::from_digit(u32::from(byte & 0xf), 16).unwrap_or('0'));
        }
        cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(text, metadata));
        true
    }

    pub(crate) fn cut(&mut self, cx: &mut Context<Self>) {
        if self.copy(cx) {
            self.delete_selection();
        }
    }

    /// Pastes what this or another editor of ours copied, whole; external
    /// Markdown blocks or registered fenced blocks as structured blocks; rich
    /// HTML via [`Self::with_html_clipboard_reader`]; and anything else as
    /// plain text. Copied bytes are read as a peer's update is: what the
    /// schema lacks is left out.
    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        let item = cx.read_from_clipboard();
        let copied = item.as_ref().and_then(|item| {
            let metadata = item.metadata()?;
            let hex = metadata
                .strip_prefix(TAG)
                .filter(|hex| hex.len() <= MAX_HEX)?;
            let schema = self.editor.document().schema().clone();
            restore_with_schema(schema, [from_hex(hex)?]).ok()
        });
        // A copy that cannot go here, as blocks too deep for it, goes in
        // as Markdown, rich HTML, or plain text.
        if copied.is_some_and(|copied| self.editor.paste_document(&copied).is_ok()) {
            return;
        }
        let text = item.and_then(|item| item.text());
        if let Some(ref text) = text {
            if self.editor.paste_fenced(text).unwrap_or(false) {
                return;
            }
            if looks_like_markdown(text) && self.editor.paste_smart(text).unwrap_or(false) {
                return;
            }
        }
        if let Some(reader) = &self.clipboard.html_reader
            && let Some(html) = reader()
            && self.editor.paste_html(&html).unwrap_or(false)
        {
            return;
        }
        if let Some(text) = text {
            self.editor.paste_text(&text).ok();
        }
    }

    /// Pastes clipboard text verbatim without interpreting Loro metadata,
    /// Markdown, or HTML.
    pub(crate) fn paste_plain_text(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.editor.paste_text(&text).ok();
        }
    }
}

fn from_hex(hex: &str) -> Option<Vec<u8>> {
    let digits = hex.as_bytes().chunks(2);
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok();
    hex.len()
        .is_multiple_of(2)
        .then(|| digits.map(byte).collect())?
}
