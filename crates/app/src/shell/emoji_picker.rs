//! Full Unicode emoji picker (via `emojis`) with category tabs and
//! `:shortcode:` search/resolution for page icons in Properties.

use emojis::{Emoji, Group};
use gpui::{AnyElement, Context, MouseButton, SharedString, div, prelude::*, px};
use gpui_component::input::Input;
use gpui_component::{ActiveTheme, Sizable, h_flex, v_flex};

use super::AppWindow;
use crate::icons::{self, icon};

/// Maximum search matches displayed at once so filtering stays instant.
const MAX_SEARCH_RESULTS: usize = 120;

/// UI state for the inline Properties emoji picker.
#[derive(Debug, Clone, Copy)]
pub struct EmojiPickerState {
    /// Whether the inline picker panel is expanded.
    pub open: bool,
    /// Active Unicode emoji category tab when the search query is empty.
    pub group: Group,
}

impl Default for EmojiPickerState {
    fn default() -> Self {
        Self {
            open: false,
            group: Group::SmileysAndEmotion,
        }
    }
}

/// Ordered category tabs mapping each Unicode [`Group`] to a representative glyph and label.
const GROUP_TABS: &[(Group, &str, &str)] = &[
    (Group::SmileysAndEmotion, "😀", "Smileys & Emotion"),
    (Group::PeopleAndBody, "👋", "People & Body"),
    (Group::AnimalsAndNature, "🌿", "Animals & Nature"),
    (Group::FoodAndDrink, "☕", "Food & Drink"),
    (Group::TravelAndPlaces, "🚀", "Travel & Places"),
    (Group::Activities, "🎯", "Activities"),
    (Group::Objects, "📝", "Objects"),
    (Group::Symbols, "✨", "Symbols"),
    (Group::Flags, "🚩", "Flags"),
];

fn group_label(group: Group) -> &'static str {
    GROUP_TABS
        .iter()
        .find(|(g, _, _)| *g == group)
        .map(|(_, _, label)| *label)
        .unwrap_or("Emoji")
}

/// Normalizes a shortcode query by trimming whitespace and surrounding colons.
fn normalize_query(raw: &str) -> String {
    raw.trim().trim_matches(':').to_lowercase()
}

/// Resolves an exact shortcode such as `:smile:`, `:rocket`, or `book`.
pub fn resolve_shortcode(raw: &str) -> Option<&'static str> {
    let key = normalize_query(raw);
    if key.is_empty() {
        return None;
    }
    emojis::get_by_shortcode(&key).map(Emoji::as_str)
}

/// Searches all Unicode emojis by shortcode prefix first, then shortcode/name substring.
pub fn search_emojis(raw: &str) -> Vec<&'static Emoji> {
    let q = normalize_query(raw);
    if q.is_empty() {
        return Vec::new();
    }
    let mut prefix = Vec::new();
    let mut other = Vec::new();
    for emoji in emojis::iter() {
        let code_prefix = emoji.shortcodes().any(|s| s.starts_with(&q));
        if code_prefix {
            prefix.push(emoji);
        } else if emoji.shortcodes().any(|s| s.contains(&q))
            || emoji.name().to_lowercase().contains(&q)
        {
            other.push(emoji);
        }
        if prefix.len() >= MAX_SEARCH_RESULTS {
            break;
        }
    }
    prefix.extend(other);
    prefix.truncate(MAX_SEARCH_RESULTS);
    prefix
}

/// Renders the Properties `ICON` trigger and inline Unicode emoji picker panel.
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
        .border_color(if view.emoji_picker.open {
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

    if view.emoji_picker.open {
        let query = view.icon_input.read(cx).value().to_string();
        let searching = !normalize_query(&query).is_empty();
        let active_group = view.emoji_picker.group;
        let entries: Vec<&'static Emoji> = if searching {
            search_emojis(&query)
        } else {
            active_group.emojis().collect()
        };

        let mut tabs = h_flex()
            .w_full()
            .gap_0p5()
            .pb_1()
            .border_b_1()
            .border_color(border)
            .justify_between();
        for &(group, glyph, _) in GROUP_TABS {
            let selected = !searching && group == active_group;
            tabs = tabs.child(
                div()
                    .id(SharedString::from(format!("emoji-tab-{glyph}")))
                    .w(px(24.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .text_sm()
                    .cursor_pointer()
                    .opacity(if selected { 1.0 } else { 0.55 })
                    .bg(if selected {
                        cx.theme().list_active
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| s.bg(cx.theme().list_hover).opacity(1.0))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.emoji_picker.group = group;
                        if !this.icon_input.read(cx).value().is_empty() {
                            this.syncing_inputs = true;
                            this.icon_input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                            this.syncing_inputs = false;
                        }
                        cx.notify();
                    }))
                    .child(glyph),
            );
        }

        let grid: AnyElement = if entries.is_empty() {
            div()
                .py_3()
                .text_xs()
                .text_color(muted)
                .child("No matching emoji.")
                .into_any_element()
        } else {
            let mut cells = h_flex().flex_wrap().gap_0p5();
            for (idx, emoji) in entries.into_iter().enumerate() {
                let glyph = emoji.as_str();
                let selected = current == Some(glyph);
                cells = cells.child(
                    div()
                        .id(SharedString::from(format!("emoji-cell-{idx}")))
                        .w(px(28.))
                        .h(px(28.))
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
                            this.apply_page_icon(Some(glyph.to_owned()), window, cx);
                        }))
                        .child(glyph),
                );
            }
            div()
                .id("emoji-grid-scroll")
                .max_h(px(210.))
                .overflow_y_scroll()
                .child(cells)
                .into_any_element()
        };

        let section_label = if searching {
            "SEARCH RESULTS"
        } else {
            group_label(active_group)
        };

        let panel = v_flex()
            .w_full()
            .p_2()
            .gap_1p5()
            .rounded_md()
            .border_1()
            .border_color(border)
            .bg(cx.theme().popover)
            .child(Input::new(&view.icon_input).xsmall())
            .child(tabs)
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(section_label.to_uppercase()),
            )
            .child(grid);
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
        assert_eq!(resolve_shortcode(":rocket"), Some("🚀"));
        assert_eq!(resolve_shortcode("FIRE"), Some("🔥"));
        assert_eq!(resolve_shortcode(":definitely_not_an_emoji:"), None);
        assert_eq!(resolve_shortcode("   "), None);
    }

    #[test]
    fn searches_prefix_and_name_and_caps_results() {
        let hits = search_emojis(":smile");
        assert!(!hits.is_empty());
        assert!(hits[0].shortcodes().any(|s| s.starts_with("smile")));
        assert!(search_emojis("rocket").iter().any(|e| e.as_str() == "🚀"));
        assert!(search_emojis("a").len() <= MAX_SEARCH_RESULTS);
    }

    #[test]
    fn group_tabs_all_have_emojis() {
        for &(group, _, _) in GROUP_TABS {
            assert!(group.emojis().next().is_some(), "empty group: {group:?}");
        }
    }
}
