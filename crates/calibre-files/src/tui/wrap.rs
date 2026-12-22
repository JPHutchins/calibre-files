// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Word wrapping, for panes that need to know how many rows a text takes.

/// `text` in rows of at most `width` columns, broken at spaces, or within a word wider than a row.
/// A character wider than `width` still gets a row.
pub(super) fn wrapped(text: &str, width: u16) -> Vec<&str> {
    let width = usize::from(width).max(1);
    core::iter::successors(first_row(text, width), |(_, rest)| first_row(rest, width))
        .map(|(row, _)| row)
        .collect()
}

/// The first row and what follows it, unless only spaces are left.
fn first_row(text: &str, width: usize) -> Option<(&str, &str)> {
    let text = text.trim();
    let fits = longest_fit(text, width)?;
    let (row, rest) = text.split_at_checked(if fits == text.len() {
        fits
    } else {
        text.match_indices(char::is_whitespace)
            .map(|(space, _)| space)
            .take_while(|space| *space <= fits)
            .last()
            .unwrap_or(fits)
    })?;
    Some((row.trim_end(), rest))
}

/// Where the longest prefix of `text` that fits `width` ends, or else its first character.
fn longest_fit(text: &str, width: usize) -> Option<usize> {
    let ends = || {
        text.char_indices()
            .map(|(start, character)| start.saturating_add(character.len_utf8()))
    };
    ends()
        .take_while(|end| {
            text.get(..*end)
                .is_some_and(|prefix| columns(prefix) <= width)
        })
        .last()
        .or_else(|| ends().next())
}

pub(super) fn columns(text: &str) -> usize {
    ratatui::text::Span::raw(text).width()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{columns, wrapped};

    #[rstest]
    #[case::fits("one two", 7, &["one two"])]
    #[case::breaks_at_a_space("one two three", 8, &["one two", "three"])]
    #[case::breaks_a_wide_word("a abcdefgh b", 3, &["a", "abc", "def", "gh", "b"])]
    #[case::wide_characters("書籍書籍", 4, &["書籍", "書籍"])]
    #[case::a_wide_character_wider_than_the_row("書籍", 1, &["書", "籍"])]
    #[case::a_run_of_spaces_in_a_row("one   two three", 10, &["one   two", "three"])]
    #[case::a_run_of_spaces_at_a_break("one    two", 5, &["one", "two"])]
    #[case::spaces_around("  one  ", 4, &["one"])]
    #[case::only_spaces("   ", 2, &[])]
    #[case::no_room("ab c", 0, &["a", "b", "c"])]
    #[case::an_accent_stays_with_its_letter("e\u{301}a", 0, &["e\u{301}", "a"])]
    #[case::nothing("", 5, &[])]
    fn rows_break_at_spaces_when_they_can(
        #[case] text: &str,
        #[case] width: u16,
        #[case] rows: &[&str],
    ) {
        assert_eq!(wrapped(text, width), rows);
        assert!(
            rows.iter()
                .all(|row| columns(row) <= usize::from(width).max(1) || row.chars().count() == 1)
        );
    }
}
