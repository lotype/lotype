use lotype_ai::{Diff, word_diff};

/// The diff as text: `[-gone-]`, `{+come+}`, and the rest as it is.
fn marked(old: &str, new: &str) -> String {
    let mut out = String::new();
    for part in word_diff(old, new) {
        match part {
            Diff::Kept(range) => out.push_str(&new[range]),
            Diff::Added(range) => out.push_str(&format!("{{+{}+}}", &new[range])),
            Diff::Removed(range) => out.push_str(&format!("[-{}-]", &old[range])),
            other => panic!("unexpected diff variant: {other:?}"),
        }
    }
    out
}

#[test]
fn a_changed_word_is_struck_before_what_took_its_place() {
    assert_eq!(
        marked("in the pilot chanel.", "in the pilot channel."),
        "in the pilot [-chanel-]{+channel+}."
    );
    assert_eq!(
        marked("opens on Thursday.", "opens on Friday, 14 March."),
        "opens on [-Thursday-]{+Friday, 14 March+}."
    );
}

#[test]
fn text_only_added_or_only_removed_is_one_stretch() {
    assert_eq!(marked("one two", "one two three"), "one two{+ three+}");
    assert_eq!(marked("one two three", "one three"), "one [-two -]three");
    assert_eq!(marked("", "new"), "{+new+}");
    assert_eq!(marked("old", ""), "[-old-]");
    assert_eq!(marked("same text", "same text"), "same text");
}

#[test]
fn words_of_any_script_are_cut_between_characters() {
    assert_eq!(marked("naïve café", "naïve thé"), "naïve [-café-]{+thé+}");
    assert_eq!(marked("日本語", "日本"), "[-日本語-]{+日本+}");
}

#[test]
fn long_paragraphs_keep_common_prefix_and_suffix_without_full_replace() {
    let prefix = "alpha ".repeat(150);
    let suffix = " omega".repeat(150);
    let old = format!("{prefix}chanel{suffix}");
    let new = format!("{prefix}channel{suffix}");
    assert_eq!(
        word_diff(&old, &new),
        vec![
            Diff::Kept(0..prefix.len()),
            Diff::Removed(prefix.len()..prefix.len() + "chanel".len()),
            Diff::Added(prefix.len()..prefix.len() + "channel".len()),
            Diff::Kept(prefix.len() + "channel".len()..new.len()),
        ]
    );
    assert_eq!(word_diff(&old, &old), vec![Diff::Kept(0..old.len())]);
    assert_eq!(word_diff("", &new), vec![Diff::Added(0..new.len())]);
    assert_eq!(word_diff(&old, ""), vec![Diff::Removed(0..old.len())]);
}
