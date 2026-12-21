//! Built-in emoji picker and `:shortcode:` resolver for page icons in Properties.

use gpui::{AnyElement, Context, MouseButton, SharedString, div, prelude::*, px};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};

use super::AppWindow;
use crate::icons::{self, icon};

/// One selectable emoji: `(glyph, shortcode, space_separated_keywords)`.
pub type EmojiEntry = (&'static str, &'static str, &'static str);

const EMOJIS: &[EmojiEntry] = &[
    // Smileys & reactions
    ("😀", "grinning", "happy face smile"),
    ("😄", "smile", "happy grinning joy face"),
    ("😁", "grin", "happy teeth face"),
    ("😂", "joy", "laugh lol tears funny"),
    ("🤣", "rofl", "laugh funny tears"),
    ("😊", "blush", "warm happy smile"),
    ("😉", "wink", "flirt play smile"),
    ("😍", "heart_eyes", "love crush adore"),
    ("🥰", "smiling_hearts", "love adore warm"),
    ("😎", "sunglasses", "cool awesome"),
    ("🤓", "nerd", "glasses smart study"),
    ("🤔", "thinking", "hmm wonder idea question"),
    ("🧐", "monocle", "inspect review analyze"),
    ("🤩", "star_struck", "wow excited amazed"),
    ("🥳", "partying", "party celebrate birthday"),
    ("😇", "innocent", "angel halo good"),
    ("😴", "sleeping", "sleep tired zzz"),
    ("🤯", "mind_blown", "wow explode genius"),
    ("😅", "sweat_smile", "relief nervous"),
    ("😭", "sob", "cry sad tears"),
    ("👍", "thumbsup", "like ok yes approve +1"),
    ("👎", "thumbsdown", "dislike no -1"),
    ("👏", "clap", "applause bravo congrats"),
    ("🙌", "raised_hands", "hooray celebrate praise"),
    ("🙏", "pray", "thanks please gratitude"),
    ("👋", "wave", "hello hi bye welcome"),
    ("💪", "muscle", "strong gym power"),
    ("🤝", "handshake", "deal agree partner"),
    ("👀", "eyes", "look watch see review"),
    ("❤️", "heart", "love red favorite"),
    ("🧡", "orange_heart", "love orange warm"),
    ("💙", "blue_heart", "love blue calm"),
    ("💚", "green_heart", "love green nature"),
    ("💜", "purple_heart", "love purple"),
    ("💯", "100", "perfect score hundred"),
    // Highlights & energy
    ("🔥", "fire", "hot flame lit trending"),
    ("✨", "sparkles", "magic new shine clean ai"),
    ("⭐", "star", "favorite best highlight"),
    ("🌟", "glowing_star", "shine featured"),
    ("💡", "bulb", "idea tip light brainstorm"),
    ("⚡", "zap", "fast lightning energy power"),
    ("🚀", "rocket", "launch ship deploy fast"),
    ("🎉", "tada", "party celebrate congrats"),
    ("🎊", "confetti", "party celebrate"),
    ("🎯", "target", "goal focus okr aim"),
    ("🏆", "trophy", "win award achievement"),
    ("🥇", "medal", "first gold winner"),
    ("👑", "crown", "king queen top best"),
    ("💎", "gem", "diamond crystal valuable"),
    ("🧠", "brain", "think smart mind knowledge ai"),
    // Docs, notes & work
    ("📝", "memo", "note write doc edit"),
    ("📄", "page", "document file text"),
    ("📃", "page_curl", "doc paper draft"),
    ("📑", "bookmark_tabs", "index tabs reference"),
    ("📓", "notebook", "journal diary notes"),
    ("📒", "ledger", "notes yellow log"),
    ("📔", "notebook_cover", "journal diary"),
    ("📕", "book", "read red guide manual"),
    ("📗", "green_book", "read guide"),
    ("📘", "blue_book", "read docs manual"),
    ("📚", "books", "library study learn wiki"),
    ("📖", "open_book", "read story handbook"),
    ("🔖", "bookmark", "save mark tag"),
    ("📁", "folder", "directory files project"),
    ("📂", "open_folder", "directory files"),
    ("🗂️", "card_dividers", "organize archive index"),
    ("📋", "clipboard", "checklist plan tasks"),
    ("📌", "pushpin", "pin important sticky"),
    ("📎", "paperclip", "attach link file"),
    ("✏️", "pencil", "edit write draft"),
    ("🖊️", "pen", "write sign author"),
    ("📊", "bar_chart", "chart analytics stats data"),
    ("📈", "chart_up", "growth metrics report"),
    ("📉", "chart_down", "decline metrics"),
    ("📅", "calendar", "date schedule plan event"),
    ("🗓️", "spiral_calendar", "schedule roadmap"),
    ("⏰", "alarm", "time reminder deadline"),
    ("⏱️", "stopwatch", "timer sprint speed"),
    ("⏳", "hourglass", "wait pending time"),
    ("🧭", "compass", "explore guide direction"),
    ("🗺️", "map", "roadmap plan overview"),
    ("🔍", "search", "find zoom lookup magnifier"),
    ("🏷️", "label", "tag category price"),
    ("🔗", "link", "url reference chain"),
    ("🚩", "flag", "milestone mark report"),
    ("📣", "megaphone", "announce news release"),
    ("🔔", "bell", "notify alert reminder"),
    ("📥", "inbox", "incoming email queue"),
    ("✉️", "mail", "email message letter"),
    ("💬", "speech", "chat comment talk"),
    ("🔒", "lock", "private secure auth"),
    ("🔓", "unlock", "open public"),
    ("🔑", "key", "secret token access password"),
    ("🛡️", "shield", "security safe guard"),
    ("⚙️", "gear", "settings config system"),
    ("🔧", "wrench", "tool fix maintain"),
    ("🔨", "hammer", "build craft make"),
    ("🧰", "toolbox", "tools kit utils"),
    ("📦", "package", "box release ship crate"),
    ("🧪", "test_tube", "experiment lab test"),
    ("🔬", "microscope", "research science inspect"),
    // Tech & dev
    ("💻", "laptop", "code dev computer tech"),
    ("🖥️", "desktop", "computer screen monitor"),
    ("⌨️", "keyboard", "type shortcut input"),
    ("🐛", "bug", "issue error fix debug"),
    ("🤖", "robot", "ai bot automation agent"),
    ("🌐", "globe", "web world internet global"),
    ("☁️", "cloud", "server sync backup"),
    ("🗄️", "database", "storage archive cabinet"),
    ("💾", "floppy", "save disk storage"),
    ("🧩", "puzzle", "plugin module extension"),
    ("🔌", "plug", "api connect integration"),
    ("🔋", "battery", "power energy charge"),
    ("📡", "satellite", "signal api network"),
    ("⚛️", "atom", "science physics core"),
    // Status & color dots
    ("✅", "check", "done ok yes complete"),
    ("☑️", "ballot_check", "done task checkbox"),
    ("❌", "x", "no cancel error close"),
    ("⚠️", "warning", "alert caution danger"),
    ("ℹ️", "info", "help note details"),
    ("❓", "question", "help faq ask"),
    ("❗", "exclamation", "important alert"),
    ("➕", "plus", "add new create"),
    ("♻️", "recycle", "reuse refresh loop"),
    ("🔴", "red_circle", "dot urgent stop"),
    ("🟠", "orange_circle", "dot warning"),
    ("🟡", "yellow_circle", "dot pending"),
    ("🟢", "green_circle", "dot active ok done"),
    ("🔵", "blue_circle", "dot info"),
    ("🟣", "purple_circle", "dot"),
    // Nature, food & lifestyle
    ("☀️", "sun", "light day bright morning"),
    ("🌙", "moon", "night dark sleep"),
    ("🌈", "rainbow", "color pride"),
    ("❄️", "snowflake", "cold winter ice"),
    ("💧", "droplet", "water rain drop"),
    ("🌱", "seedling", "grow start new plant"),
    ("🌿", "herb", "leaf plant nature"),
    ("🍃", "leaf", "nature wind green"),
    ("🌲", "tree", "forest nature evergreen"),
    ("🌵", "cactus", "desert plant"),
    ("🌸", "cherry_blossom", "flower pink spring"),
    ("🌹", "rose", "flower red love"),
    ("☕", "coffee", "drink cafe morning brew"),
    ("🍵", "tea", "drink green matcha"),
    ("🍎", "apple", "fruit food red"),
    ("🍕", "pizza", "food lunch party"),
    ("🎂", "cake", "birthday party dessert"),
    ("🏠", "house", "home personal"),
    ("🏢", "office", "work company building"),
    ("✈️", "airplane", "travel trip flight"),
    ("🚗", "car", "drive travel auto"),
    ("🎨", "art", "design palette paint ui"),
    ("🎵", "music", "song audio note"),
    ("🎧", "headphones", "audio podcast focus"),
    ("📷", "camera", "photo image picture"),
    ("🎬", "video", "movie film media"),
    ("🎮", "gamepad", "game play fun"),
    ("💰", "money", "finance cash budget"),
    ("💵", "dollar", "finance price money"),
    ("💳", "credit_card", "payment billing"),
];

/// Normalizes a shortcode query by trimming whitespace and surrounding colons.
fn normalize_query(raw: &str) -> String {
    raw.trim().trim_matches(':').to_lowercase()
}

/// Resolves an exact shortcode such as `:smile:`, `:smile`, or `smile`.
pub fn resolve_shortcode(raw: &str) -> Option<&'static str> {
    let key = normalize_query(raw);
    if key.is_empty() {
        return None;
    }
    EMOJIS
        .iter()
        .find(|(_, code, _)| *code == key)
        .map(|(glyph, _, _)| *glyph)
}

/// Searches emojis by shortcode prefix, shortcode substring, or keywords.
pub fn search_emojis(raw: &str) -> Vec<EmojiEntry> {
    let q = normalize_query(raw);
    if q.is_empty() {
        return EMOJIS.to_vec();
    }
    let mut prefix = Vec::new();
    let mut other = Vec::new();
    for &entry in EMOJIS {
        let (_, code, keywords) = entry;
        if code.starts_with(&q) {
            prefix.push(entry);
        } else if code.contains(&q) || keywords.contains(&q) {
            other.push(entry);
        }
    }
    prefix.extend(other);
    prefix
}

/// Renders the Properties `ICON` trigger and inline emoji picker grid.
pub fn render_emoji_control(
    view: &AppWindow,
    current_icon: Option<&str>,
    muted: gpui::Hsla,
    cx: &mut Context<AppWindow>,
) -> AnyElement {
    let border = cx.theme().border;
    let current = current_icon.filter(|s| !s.is_empty());
    let has_icon = current.is_some();

    let trigger = h_flex()
        .id("prop-icon-trigger")
        .w_full()
        .h(px(32.))
        .px_2p5()
        .gap_2()
        .items_center()
        .rounded_md()
        .border_1()
        .border_color(if view.emoji_picker_open {
            cx.theme().primary
        } else {
            border
        })
        .bg(cx.theme().background)
        .cursor_pointer()
        .hover(|s| s.bg(cx.theme().list_hover))
        .on_click(cx.listener(|this, _, window, cx| {
            this.toggle_emoji_picker(window, cx);
        }))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap_2()
                .items_center()
                .child(match current {
                    Some(glyph) => div().text_base().child(glyph.to_owned()).into_any_element(),
                    None => icon(icons::PLUS)
                        .xsmall()
                        .text_color(muted)
                        .into_any_element(),
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(if has_icon {
                            cx.theme().foreground
                        } else {
                            muted
                        })
                        .truncate()
                        .child(if has_icon {
                            "Change icon"
                        } else {
                            "Pick icon or :smile"
                        }),
                ),
        )
        .when(has_icon, |row| {
            row.child(
                div()
                    .id("prop-icon-clear")
                    .p_0p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(cx.theme().muted))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.apply_page_icon(None, window, cx);
                    }))
                    .child(icon(icons::X).xsmall().text_color(muted)),
            )
        });

    let mut container = v_flex().gap_1p5().child(trigger);

    if view.emoji_picker_open {
        let query = view.icon_input.read(cx).value().to_string();
        let matches = search_emojis(&query);
        let grid: AnyElement = if matches.is_empty() {
            div()
                .py_3()
                .text_xs()
                .text_color(muted)
                .child("No matching emoji.")
                .into_any_element()
        } else {
            let mut cells = h_flex().flex_wrap().gap_1();
            for (emoji, code, _) in matches {
                let selected = current == Some(emoji);
                cells = cells.child(
                    div()
                        .id(SharedString::from(format!("emoji-{code}")))
                        .w(px(30.))
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .text_base()
                        .cursor_pointer()
                        .bg(if selected {
                            cx.theme().list_active
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| s.bg(cx.theme().list_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_page_icon(Some(emoji.to_owned()), window, cx);
                        }))
                        .child(emoji),
                );
            }
            div()
                .id("emoji-grid-scroll")
                .max_h(px(196.))
                .overflow_y_scroll()
                .child(cells)
                .into_any_element()
        };

        let panel = v_flex()
            .w_full()
            .p_2()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(cx.theme().popover)
            .child(Input::new(&view.icon_input).xsmall())
            .child(grid)
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child("Type :smile or click an emoji"),
            );
        container = container.child(panel);
    }

    container.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_shortcodes_with_or_without_colons() {
        assert_eq!(resolve_shortcode(":smile:"), Some("😄"));
        assert_eq!(resolve_shortcode(":smile"), Some("😄"));
        assert_eq!(resolve_shortcode("ROCKET"), Some("🚀"));
        assert_eq!(resolve_shortcode(":unknown_emoji:"), None);
        assert_eq!(resolve_shortcode("  "), None);
    }

    #[test]
    fn searches_prefix_before_keywords() {
        let hits = search_emojis(":smile");
        assert!(!hits.is_empty());
        assert_eq!(hits[0].1, "smile");
        let by_keyword = search_emojis("brainstorm");
        assert!(by_keyword.iter().any(|(_, code, _)| *code == "bulb"));
    }
}
