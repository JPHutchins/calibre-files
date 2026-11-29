// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Python's string primitives as calibre's code relies on them.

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

    use super::{collapse_whitespace, splitext, strip};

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
