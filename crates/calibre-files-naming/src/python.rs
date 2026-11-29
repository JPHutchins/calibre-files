// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Python's string primitives as calibre's code relies on them.

use std::sync::LazyLock;

use crate::tables;

static DECIMAL_DIGITS: LazyLock<tables::Table<u32, char>> = LazyLock::new(|| {
    tables::sorted(
        tables::DECIMAL
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter_map(|(codepoint, digit)| {
                u32::from_str_radix(codepoint, 16).ok().zip(
                    digit
                        .parse::<u32>()
                        .ok()
                        .and_then(|digit| char::from_digit(digit, 10)),
                )
            }),
    )
});

/// `float(text)`, as Python reads a `str`.
pub(crate) fn float(text: &str) -> Option<f64> {
    strip(text)
        .chars()
        .map(|character| match character {
            _ if character.is_ascii() => Some(character),
            _ => DECIMAL_DIGITS
                .binary_search_by_key(&u32::from(character), |(codepoint, _)| *codepoint)
                .ok()
                .and_then(|index| DECIMAL_DIGITS.get(index))
                .map(|(_, digit)| *digit),
        })
        .collect::<Option<String>>()
        .filter(|ascii| underscores_between_digits(ascii))
        .and_then(|ascii| ascii.replace('_', "").parse().ok())
}

fn underscores_between_digits(text: &str) -> bool {
    let bytes = text.as_bytes();
    let digit_at = |index: Option<usize>| {
        index
            .and_then(|index| bytes.get(index))
            .is_some_and(u8::is_ascii_digit)
    };
    bytes
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'_')
        .all(|(index, _)| digit_at(index.checked_sub(1)) && digit_at(index.checked_add(1)))
}

/// `str.isspace`, which is also what `\s` matches in a `str` pattern.
pub(crate) fn is_space(character: char) -> bool {
    character.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&character)
}

/// `str.strip()`.
pub(crate) fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `' '.join(text.split())`, which is also `re.sub(r'\s+', ' ', text).strip()`.
pub(crate) fn collapse_whitespace(text: &str) -> String {
    text.split(is_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// calibre's `uniq`: the first of each run of equal items, in order.
pub(crate) fn uniq_by<T: Clone>(items: &[T], same: impl Fn(&T, &T) -> bool) -> Vec<T> {
    items
        .iter()
        .enumerate()
        .filter(|(index, item)| {
            !items
                .get(..*index)
                .unwrap_or_default()
                .iter()
                .any(|earlier| same(earlier, item))
        })
        .map(|(_, item)| item.clone())
        .collect()
}

/// `posixpath.splitext`: a leading run of dots never starts an extension.
pub(crate) fn splitext(path: &str) -> (&str, &str) {
    let name_start = path
        .rfind('/')
        .map_or(0, |separator| separator.saturating_add(1));
    path.rfind('.')
        .filter(|&dot| dot >= name_start)
        .filter(|&dot| {
            path.get(name_start..dot)
                .is_some_and(|leading| leading.chars().any(|character| character != '.'))
        })
        .and_then(|dot| path.get(..dot).zip(path.get(dot..)))
        .unwrap_or((path, ""))
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{DECIMAL_DIGITS, collapse_whitespace, float, splitext, strip};

    #[rstest]
    #[case("2", Some(2.0))]
    #[case(" 2.50 ", Some(2.5))]
    #[case("\u{2003}3\u{85}", Some(3.0))]
    #[case("1_0", Some(10.0))]
    #[case("1e1_0", Some(1e10))]
    #[case("1__0", None)]
    #[case("_1", None)]
    #[case("1_", None)]
    #[case("1_.5", None)]
    #[case("1._5", None)]
    #[case("1.e2", Some(100.0))]
    #[case(".5", Some(0.5))]
    #[case("-3", Some(-3.0))]
    #[case("+4", Some(4.0))]
    #[case("1e400", Some(f64::INFINITY))]
    #[case("-Infinity", Some(f64::NEG_INFINITY))]
    #[case("inf", Some(f64::INFINITY))]
    #[case("\u{662}", Some(2.0))]
    #[case("\u{661}\u{662}.\u{665}", Some(12.5))]
    #[case("\u{ff13}", Some(3.0))]
    #[case("\u{b2}", None)]
    #[case("1 2", None)]
    #[case("abc", None)]
    #[case("", None)]
    #[case("0x10", None)]
    #[case("i_nf", None)]
    fn float_reads_like_python(#[case] text: &str, #[case] read: Option<f64>) {
        assert_eq!(float(text), read);
    }

    #[test]
    fn nan_reads_as_nan() {
        assert!(float(" NaN ").is_some_and(f64::is_nan));
    }

    #[test]
    fn every_decimal_table_line_parses() {
        assert_eq!(DECIMAL_DIGITS.len(), crate::tables::DECIMAL.lines().count());
    }

    #[rstest]
    #[case("book.epub", ("book", ".epub"))]
    #[case("a.b.c", ("a.b", ".c"))]
    #[case(".hidden", (".hidden", ""))]
    #[case("..", ("..", ""))]
    #[case("... - ..", ("... - .", "."))]
    #[case("..x", ("..x", ""))]
    #[case("x.", ("x", "."))]
    #[case("dir.d/name", ("dir.d/name", ""))]
    #[case("noext", ("noext", ""))]
    fn splitext_matches_posixpath(#[case] path: &str, #[case] split: (&str, &str)) {
        assert_eq!(splitext(path), split);
    }

    #[test]
    fn whitespace_is_pythons() {
        assert_eq!(collapse_whitespace(" a\u{a0}\u{1f}b\t\nc "), "a b c");
        assert_eq!(strip("\u{2003} a \u{85}"), "a");
    }
}
