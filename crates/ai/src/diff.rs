//! How a text differs from the one it was, a word at a time, for a view
//! to strike out what went and mark what came.

use std::ops::Range;

/// A stretch of a changed text.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Diff {
    /// In both texts: where it is in the new one.
    Kept(Range<usize>),
    /// Only in the new text.
    Added(Range<usize>),
    /// Only in the old text: where it was there.
    Removed(Range<usize>),
}

/// The words of `text` and each character between them, as byte ranges.
fn words(text: &str) -> Vec<Range<usize>> {
    let mut words: Vec<Range<usize>> = Vec::new();
    let mut in_word = false;
    for (at, character) in text.char_indices() {
        let end = at + character.len_utf8();
        let letter = character.is_alphanumeric();
        match words.last_mut() {
            Some(word) if letter && in_word => word.end = end,
            _ => words.push(at..end),
        }
        in_word = letter;
    }
    words
}

/// How `new` differs from `old`, in the order of `new`: what a change
/// removed comes before what it added, each as one stretch.
pub fn word_diff(old: &str, new: &str) -> Vec<Diff> {
    let (was, is) = (words(old), words(new));
    let same = |a: usize, b: usize| old[was[a].clone()] == new[is[b].clone()];
    let mut prefix = 0;
    while prefix < was.len() && prefix < is.len() && same(prefix, prefix) {
        prefix += 1;
    }
    let max_suffix = (was.len() - prefix).min(is.len() - prefix);
    let mut suffix = 0;
    while suffix < max_suffix && same(was.len() - 1 - suffix, is.len() - 1 - suffix) {
        suffix += 1;
    }
    let old_mid = &was[prefix..was.len() - suffix];
    let new_mid = &is[prefix..is.len() - suffix];
    let mut diff = Vec::new();
    if prefix > 0 {
        diff.push(Diff::Kept(0..is[prefix - 1].end));
    }
    if old_mid.is_empty() || new_mid.is_empty() {
        if let (Some(first), Some(last)) = (old_mid.first(), old_mid.last()) {
            diff.push(Diff::Removed(first.start..last.end));
        }
        if let (Some(first), Some(last)) = (new_mid.first(), new_mid.last()) {
            diff.push(Diff::Added(first.start..last.end));
        }
    } else if old_mid.len().saturating_mul(new_mid.len()) > 250_000 {
        // shortcut: very long changed spans are one replacement; a diff in
        // linear space when reviews of such blocks show.
        diff.push(Diff::Removed(
            old_mid[0].start..old_mid[old_mid.len() - 1].end,
        ));
        diff.push(Diff::Added(
            new_mid[0].start..new_mid[new_mid.len() - 1].end,
        ));
    } else {
        let same_mid = |a: usize, b: usize| old[old_mid[a].clone()] == new[new_mid[b].clone()];
        // How many words the rests of both from each pair of places share.
        let width = new_mid.len() + 1;
        let mut shared = vec![0u32; (old_mid.len() + 1) * width];
        for a in (0..old_mid.len()).rev() {
            for b in (0..new_mid.len()).rev() {
                shared[a * width + b] = match same_mid(a, b) {
                    true => shared[(a + 1) * width + b + 1] + 1,
                    false => shared[(a + 1) * width + b].max(shared[a * width + b + 1]),
                };
            }
        }
        let (mut removed, mut added): (Option<Range<usize>>, Option<Range<usize>>) = (None, None);
        let grow = |range: &mut Option<Range<usize>>, word: &Range<usize>| match range {
            Some(range) => range.end = word.end,
            None => *range = Some(word.clone()),
        };
        let (mut a, mut b) = (0, 0);
        while a < old_mid.len() || b < new_mid.len() {
            if a < old_mid.len() && b < new_mid.len() && same_mid(a, b) {
                diff.extend(removed.take().map(Diff::Removed));
                diff.extend(added.take().map(Diff::Added));
                match diff.last_mut() {
                    Some(Diff::Kept(kept)) => kept.end = new_mid[b].end,
                    _ => diff.push(Diff::Kept(new_mid[b].clone())),
                }
                (a, b) = (a + 1, b + 1);
            } else if b == new_mid.len()
                || a < old_mid.len() && shared[(a + 1) * width + b] >= shared[a * width + b + 1]
            {
                grow(&mut removed, &old_mid[a]);
                a += 1;
            } else {
                grow(&mut added, &new_mid[b]);
                b += 1;
            }
        }
        diff.extend(removed.map(Diff::Removed));
        diff.extend(added.map(Diff::Added));
    }
    if suffix > 0 {
        let start = is[is.len() - suffix].start;
        match diff.last_mut() {
            Some(Diff::Kept(kept)) => kept.end = new.len(),
            _ => diff.push(Diff::Kept(start..new.len())),
        }
    }
    diff
}
