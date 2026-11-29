// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2008 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2008 Ashish Kulkarni <kulkarni.ashish@gmail.com>
// SPDX-FileCopyrightText: 2006 Søren Roug, European Environment Agency
// SPDX-FileCopyrightText: 2010 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's src/calibre/ebooks/metadata/__init__.py (string_to_authors,
// authors_to_string, remove_bracketed_text, author_to_author_sort, title_sort) with the default
// tweaks of resources/default_tweaks.py.

use crate::articles::{self, Article};
use crate::language::canonicalize_lang;
use crate::python::{is_space, strip};

const AUTHOR_NAME_SUFFIXES: [&str; 13] = [
    "Jr", "Sr", "Inc", "Ph.D", "Phd", "MD", "M.D", "I", "II", "III", "IV", "Junior", "Senior",
];
const AUTHOR_NAME_PREFIXES: [&str; 5] = ["Mr", "Mrs", "Ms", "Dr", "Prof"];
const AUTHOR_NAME_COPYWORDS: [&str; 17] = [
    "Agency",
    "Corporation",
    "Company",
    "Co.",
    "Council",
    "Committee",
    "Inc.",
    "Institute",
    "National",
    "Society",
    "Club",
    "Team",
    "Software",
    "Games",
    "Entertainment",
    "Media",
    "Studios",
];
const ESCAPED_AMPERSAND: char = '\u{ffff}';

/// calibre's author list from one string: split on `&`, and on `and` or `with` between spaces.
///
/// ```
/// use calibre_files_naming::string_to_authors;
///
/// assert_eq!(string_to_authors("Jane Doe & John Smith"), ["Jane Doe", "John Smith"]);
/// assert_eq!(string_to_authors("Jane Doe, AND John Smith"), ["Jane Doe", "John Smith"]);
/// assert_eq!(string_to_authors("Jane Doe with John"), ["Jane Doe", "John"]);
/// assert_eq!(string_to_authors("Simon && Schuster"), ["Simon & Schuster"]);
/// assert_eq!(string_to_authors("Sandy Andrews"), ["Sandy Andrews"]);
/// assert_eq!(string_to_authors(" & "), Vec::<String>::new());
/// ```
#[must_use]
pub fn string_to_authors(raw: &str) -> Vec<String> {
    split_on_conjunctions(&raw.replace("&&", &ESCAPED_AMPERSAND.to_string()))
        .split('&')
        .map(|author| strip(author).replace(ESCAPED_AMPERSAND, "&"))
        .filter(|author| !author.is_empty())
        .collect()
}

/// `re.sub(r'(?i),?\s+(and|with)\s+', '&', raw)`.
fn split_on_conjunctions(raw: &str) -> String {
    let step = |rest: &str| {
        conjunction_length(rest).unwrap_or_else(|| rest.chars().next().map_or(1, char::len_utf8))
    };
    core::iter::successors(Some(raw).filter(|raw| !raw.is_empty()), |rest| {
        rest.get(step(rest)..).filter(|next| !next.is_empty())
    })
    .map(|rest| match conjunction_length(rest) {
        Some(_) => "&",
        None => rest.get(..step(rest)).unwrap_or_default(),
    })
    .collect()
}

fn conjunction_length(text: &str) -> Option<usize> {
    let after_comma = text.strip_prefix(',').unwrap_or(text);
    let after_space = after_comma.trim_start_matches(is_space);
    (after_space.len() < after_comma.len()).then_some(())?;
    let after_word = ["and", "with"].iter().find_map(|word| {
        after_space
            .get(..word.len())
            .filter(|head| head.eq_ignore_ascii_case(word))
            .and_then(|_| after_space.get(word.len()..))
    })?;
    let after = after_word.trim_start_matches(is_space);
    (after.len() < after_word.len()).then(|| text.len().saturating_sub(after.len()))
}

/// ```
/// use calibre_files_naming::authors_to_string;
///
/// assert_eq!(authors_to_string(&["A & B".into(), String::new(), "C".into()]), "A && B & C");
/// ```
#[must_use]
pub fn authors_to_string(authors: &[String]) -> String {
    authors
        .iter()
        .filter(|author| !author.is_empty())
        .map(|author| author.replace('&', "&&"))
        .collect::<Vec<_>>()
        .join(" & ")
}

fn remove_bracketed_text(source: &str) -> String {
    const OPENING: [char; 3] = ['(', '[', '{'];
    const CLOSING: [char; 3] = [')', ']', '}'];
    source
        .chars()
        .scan([0_usize; 3], |open, character| {
            let opening = OPENING.iter().position(|bracket| *bracket == character);
            let closing = CLOSING.iter().position(|bracket| *bracket == character);
            Some(match (opening, closing) {
                (Some(kind), _) => {
                    if let Some(count) = open.get_mut(kind) {
                        *count = count.saturating_add(1);
                    }
                    None
                }
                (None, Some(kind)) => {
                    if let Some(count) = open.get_mut(kind).filter(|count| **count > 0) {
                        *count = count.saturating_sub(1);
                    }
                    None
                }
                (None, None) => (open.iter().sum::<usize>() == 0).then_some(character),
            })
        })
        .flatten()
        .collect()
}

/// calibre's default author sort: `Last, First Middle Suffix`, unless the name has a comma,
/// one word, a company word, or nothing but prefixes or suffixes.
///
/// ```
/// use calibre_files_naming::author_to_author_sort;
///
/// assert_eq!(author_to_author_sort("J. R. R. Tolkien"), "Tolkien, J. R. R.");
/// assert_eq!(author_to_author_sort("John Smith Jr."), "Smith, John Jr.");
/// assert_eq!(author_to_author_sort("Dr. John Smith"), "Smith, John");
/// assert_eq!(author_to_author_sort("John (Jack) Smith"), "Smith, John");
/// assert_eq!(author_to_author_sort("Doe, Jane"), "Doe, Jane");
/// assert_eq!(author_to_author_sort("Plato"), "Plato");
/// assert_eq!(author_to_author_sort("Acme Software"), "Acme Software");
/// assert_eq!(author_to_author_sort("Dr. Prof."), "Dr. Prof.");
/// ```
#[must_use]
pub fn author_to_author_sort(author: &str) -> String {
    let bracketless = remove_bracketed_text(author);
    let sauthor = strip(&bracketless);
    let tokens: Vec<&str> = sauthor
        .split(is_space)
        .filter(|token| !token.is_empty())
        .collect();
    let lowered =
        |words: &[&str]| -> Vec<String> { words.iter().map(|word| word.to_lowercase()).collect() };
    let dotted = |words: &[&str]| -> Vec<String> {
        lowered(words)
            .into_iter()
            .flat_map(|word| [format!("{word}."), word])
            .collect()
    };
    let copywords = lowered(&AUTHOR_NAME_COPYWORDS);
    let prefixes = dotted(&AUTHOR_NAME_PREFIXES);
    let suffixes = dotted(&AUTHOR_NAME_SUFFIXES);
    let first = tokens
        .iter()
        .position(|token| !prefixes.contains(&token.to_lowercase()));
    let last = first.and_then(|first| {
        tokens
            .iter()
            .enumerate()
            .skip(first)
            .rev()
            .find(|(_, token)| !suffixes.contains(&token.to_lowercase()))
            .map(|(last, _)| last)
    });
    match (first, last) {
        _ if author.is_empty() => String::new(),
        _ if sauthor.contains(',') || tokens.len() < 2 => author.to_owned(),
        _ if tokens
            .iter()
            .any(|token| copywords.contains(&token.to_lowercase())) =>
        {
            author.to_owned()
        }
        (Some(first), Some(last)) => {
            let surname = tokens.get(last..=last).unwrap_or_default();
            let given = tokens.get(first..last).unwrap_or_default();
            let suffix = tokens
                .get(last.saturating_add(1)..)
                .unwrap_or_default()
                .join(" ");
            let surname = if given.is_empty() {
                surname.join(" ")
            } else {
                format!("{surname},", surname = surname.join(" "))
            };
            [surname]
                .into_iter()
                .chain(given.iter().map(|token| (*token).to_owned()))
                .chain((!suffix.is_empty()).then_some(suffix))
                .collect::<Vec<_>>()
                .join(" ")
        }
        _ => author.to_owned(),
    }
}

const QUOTE_PAIRS: [(char, &[char]); 16] = [
    ('"', &['"']),
    ('\'', &['\'']),
    ('“', &['”', '“']),
    ('”', &['”', '”']),
    ('„', &['”', '“']),
    ('‚', &['’', '‘']),
    ('’', &['’', '‘']),
    ('‘', &['’', '‘']),
    ('‹', &['›']),
    ('›', &['‹']),
    ('《', &['》']),
    ('〈', &['〉']),
    ('»', &['«', '»']),
    ('«', &['«', '»']),
    ('「', &['」']),
    ('『', &['』']),
];

fn unquote(title: &str) -> &str {
    title
        .chars()
        .next()
        .and_then(|first| QUOTE_PAIRS.iter().find(|(opening, _)| *opening == first))
        .map_or(title, |(opening, closings)| {
            let inner = title.get(opening.len_utf8()..).unwrap_or_default();
            inner
                .chars()
                .next_back()
                .filter(|last| closings.contains(last))
                .and_then(|last| inner.get(..inner.len().saturating_sub(last.len_utf8())))
                .unwrap_or(inner)
        })
}

/// calibre's library-order sort title: a leading article of the book's language moves to the end.
///
/// ```
/// use calibre_files_naming::title_sort;
///
/// assert_eq!(title_sort("The Hobbit", None), "Hobbit, The");
/// assert_eq!(title_sort("The Hobbit", Some("deu")), "The Hobbit");
/// assert_eq!(title_sort("Der Prozess", Some("de")), "Prozess, Der");
/// assert_eq!(title_sort("L'Étranger", Some("fra")), "Étranger, L'");
/// assert_eq!(title_sort("De La Terre", Some("fra")), "Terre, De La");
/// assert_eq!(title_sort("“The Hobbit”", Some("eng")), "Hobbit, The");
/// assert_eq!(title_sort("A Czas", Some("pol")), "A Czas");
/// assert_eq!(title_sort("Theory", Some("xx")), "Theory");
/// ```
#[must_use]
pub fn title_sort(title: &str, language: Option<&str>) -> String {
    let unquoted = unquote(strip(title));
    let articles = language
        .and_then(canonicalize_lang)
        .and_then(|code| articles::for_language(&code))
        .unwrap_or(articles::ENGLISH);
    let sorted = articles
        .iter()
        .find_map(|article| article_length(unquoted, article))
        .filter(|length| *length > 0)
        .and_then(|length| unquoted.get(..length).zip(unquoted.get(length..)))
        .map_or_else(
            || unquoted.to_owned(),
            |(article, rest)| unquote(&format!("{rest}, {article}")).to_owned(),
        );
    strip(&sorted).to_owned()
}

fn article_length(title: &str, article: &Article) -> Option<usize> {
    match article {
        Article::Word(word) => word_length(title, word),
        Article::Elided(word) => prefix_length(title, word),
        Article::DeLa => word_length(title, "De").map(|length| {
            title
                .get(length..)
                .and_then(|rest| word_length(rest, "La"))
                .map_or(length, |more| length.saturating_add(more))
        }),
    }
}

/// `word\s+`, case-insensitively, at the start of `title`.
fn word_length(title: &str, word: &str) -> Option<usize> {
    let after_word = prefix_length(title, word)?;
    let rest = title.get(after_word..)?;
    let after_space = rest.trim_start_matches(is_space);
    (after_space.len() < rest.len()).then(|| title.len().saturating_sub(after_space.len()))
}

fn prefix_length(title: &str, word: &str) -> Option<usize> {
    let word_chars = word.chars().count();
    (title.chars().count() >= word_chars
        && title
            .chars()
            .zip(word.chars())
            .all(|(actual, expected)| actual.to_lowercase().eq(expected.to_lowercase())))
    .then(|| {
        title
            .char_indices()
            .nth(word_chars)
            .map_or(title.len(), |(index, _)| index)
    })
}
