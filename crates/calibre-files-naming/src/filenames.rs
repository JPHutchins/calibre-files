// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2008 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2008-2026 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's src/calibre/__init__.py (sanitize_file_name) and
// src/calibre/utils/filenames.py (ascii_filename, shorten_component, limit_component,
// shorten_components_to), as they behave on Linux.

use crate::python::{is_space, splitext, strip};
use crate::unihandecode::ascii_text;

const SUBSTITUTE: char = '_';
const COMPONENT_LIMIT: usize = 254;

fn is_unsafe(character: char) -> bool {
    matches!(
        character,
        '\\' | '|' | '?' | '*' | '<' | '"' | ':' | '>' | '+' | '/'
    ) || u32::from(character) < 32
}

/// calibre's `sanitize_file_name`, which neutralises separators, `..` and edge dots and spaces.
///
/// ```
/// use calibre_files_naming::sanitize_file_name;
///
/// assert_eq!(sanitize_file_name("a/b:c?.epub"), "a_b_c_.epub");
/// assert_eq!(sanitize_file_name(" .hidden "), "_hidden");
/// assert_eq!(sanitize_file_name("..."), "_");
/// assert_eq!(sanitize_file_name("a..b.epub"), "a_b.epub");
/// assert_eq!(sanitize_file_name("a..b"), "a..b");
/// assert_eq!(sanitize_file_name("Etc..."), "Etc__");
/// ```
#[must_use]
pub fn sanitize_file_name(name: &str) -> String {
    let replaced: String = name
        .chars()
        .map(|character| match character {
            _ if is_unsafe(character) => SUBSTITUTE,
            _ if is_space(character) => ' ',
            _ => character,
        })
        .collect();
    let (stem, extension) = splitext(strip(&replaced));
    let stem = if stem.chars().all(|character| character == '.') && !stem.is_empty() {
        SUBSTITUTE.to_string()
    } else {
        stem.to_owned()
    };
    let joined = format!(
        "{stem}{extension}",
        stem = stem.replace("..", &SUBSTITUTE.to_string())
    );
    let trailing_fixed = match joined.chars().next_back() {
        Some(last @ ('.' | ' ')) => format!(
            "{kept}{SUBSTITUTE}",
            kept = joined
                .get(..joined.len().saturating_sub(last.len_utf8()))
                .unwrap_or_default()
        ),
        _ => joined,
    };
    match trailing_fixed.strip_prefix('.') {
        Some(rest) => format!("{SUBSTITUTE}{rest}"),
        None => trailing_fixed,
    }
}

/// calibre's `ascii_filename`: transliterate, then sanitize.
///
/// ```
/// use calibre_files_naming::ascii_filename;
///
/// assert_eq!(ascii_filename("测试 😀?"), "Ce Shi  __");
/// ```
#[must_use]
pub fn ascii_filename(original: &str) -> String {
    sanitize_file_name(
        &ascii_text(original)
            .chars()
            .map(|character| match character {
                '?' => SUBSTITUTE,
                _ if u32::from(character) < 32 => SUBSTITUTE,
                _ => character,
            })
            .collect::<String>(),
    )
}

fn char_count(text: &str) -> usize {
    text.chars().count()
}

fn first_chars(text: &str, count: usize) -> &str {
    text.char_indices()
        .nth(count)
        .map_or(text, |(end, _)| text.get(..end).unwrap_or(text))
}

fn last_chars(text: &str, count: usize) -> &str {
    text.char_indices()
        .rev()
        .nth(count.saturating_sub(1))
        .filter(|_| count > 0)
        .map_or("", |(start, _)| text.get(start..).unwrap_or_default())
}

/// Cuts the middle of `text`, keeping `(length - by) / 2` chars from each end.
fn shorten_component(text: &str, by: usize) -> String {
    let length = char_count(text);
    let keep = length.checked_sub(by).map_or(0, |left| left / 2);
    if length < by || keep == 0 {
        text.to_owned()
    } else {
        format!(
            "{head}{tail}",
            head = first_chars(text, keep),
            tail = last_chars(text, keep)
        )
    }
}

fn limit_component(component: &str) -> String {
    core::iter::successors(Some(component.to_owned()), |limited| {
        (limited.len() > COMPONENT_LIMIT)
            .then(|| {
                shorten_component(
                    limited,
                    (limited.len().saturating_sub(COMPONENT_LIMIT) / 2).max(2),
                )
            })
            .filter(|shortened| shortened.len() < limited.len())
    })
    .last()
    .unwrap_or_default()
}

/// calibre's `shorten_components_to`: cut each component in proportion to its length until the
/// `/`-joined path fits `length`.
#[must_use]
pub fn shorten_components_to(
    length: usize,
    components: &[String],
    last_has_extension: bool,
) -> Vec<String> {
    shorten_components_by(length, components, 0, last_has_extension)
}

fn shorten_components_by(
    length: usize,
    components: &[String],
    more_to_take: usize,
    last_has_extension: bool,
) -> Vec<String> {
    let components: Vec<String> = components
        .iter()
        .map(String::as_str)
        .map(limit_component)
        .collect();
    let total = char_count(&components.join("/"));
    let extra = total.saturating_sub(length.saturating_sub(more_to_take));
    if extra < 1 || total == 0 {
        return components;
    }
    let last = components.len().saturating_sub(1);
    let shortened: Vec<String> = components
        .iter()
        .enumerate()
        .map(|(index, component)| {
            let delta = calibre_delta(char_count(component), total, extra);
            let is_last = index == last;
            match (delta > char_count(component), is_last) {
                (true, true) => first_chars(component, 1).to_owned(),
                (true, false) => String::new(),
                (false, _) => {
                    let cut = match (last_has_extension && is_last, splitext(component)) {
                        (true, (stem, extension)) => {
                            let extension = if extension == "." { "" } else { extension };
                            let cut =
                                format!("{stem}{extension}", stem = shorten_component(stem, delta));
                            if cut.starts_with('.') {
                                format!("{first}{cut}", first = first_chars(component, 1))
                            } else {
                                cut
                            }
                        }
                        (false, _) => shorten_component(component, delta),
                    };
                    match strip(&cut) {
                        "" => first_chars(strip(component), 1)
                            .chars()
                            .next()
                            .map_or_else(|| String::from("x"), String::from),
                        stripped => stripped.to_owned(),
                    }
                }
            }
        })
        .collect();
    if char_count(&shortened.join("/")) > length && more_to_take < length {
        shorten_components_by(length, &components, more_to_take.saturating_add(2), true)
    } else {
        shortened
    }
}

/// `int(ceil(len(x) / float(len(filepath)) * extra))`: the exact ceiling, except that a product
/// landing on an integer can round up past it in floating point.
fn calibre_delta(length: usize, total: usize, extra: usize) -> usize {
    let product = length.saturating_mul(extra);
    let exact = product.div_ceil(total);
    let float = |value: usize| u32::try_from(value).map_or(f64::MAX, f64::from);
    if product.is_multiple_of(total) && float(length) / float(total) * float(extra) > float(exact) {
        exact.saturating_add(1)
    } else {
        exact
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{calibre_delta, shorten_component, shorten_components_to};

    #[rstest]
    #[case(7, 25, 25, 8)]
    #[case(7, 25, 24, 7)]
    #[case(10, 10, 3, 3)]
    fn deltas_round_like_calibres_floats(
        #[case] length: usize,
        #[case] total: usize,
        #[case] extra: usize,
        #[case] delta: usize,
    ) {
        assert_eq!(calibre_delta(length, total, extra), delta);
    }

    #[test]
    fn an_impossible_length_stops_instead_of_recursing() {
        assert_eq!(shorten_components_to(0, &["abc".into()], true).len(), 1);
        assert_eq!(
            shorten_components_to(1, &["a".into(), "b".into()], false).len(),
            2
        );
    }

    #[rstest]
    #[case("abcdefghij", 4, "abchij")]
    #[case("abcdefghij", 11, "abcdefghij")]
    #[case("abc", 2, "abc")]
    #[case("abcdefgh", 2, "abcfgh")]
    fn shorten_component_cuts_the_middle(
        #[case] text: &str,
        #[case] by: usize,
        #[case] shortened: &str,
    ) {
        assert_eq!(shorten_component(text, by), shortened);
    }

    #[test]
    fn a_single_component_fits_the_length() {
        let shortened = shorten_components_to(20, &["a".repeat(30) + ".epub"], true);
        assert!(shortened[0].len() <= 20);
        assert_eq!(
            shortened[0]
                .rsplit_once('.')
                .map(|(_, extension)| extension),
            Some("epub")
        );
    }
}
