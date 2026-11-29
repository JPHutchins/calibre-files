// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2008 Kovid Goyal <kovid at kovidgoyal.net>
// SPDX-FileCopyrightText: 2010 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2011 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2013 Kovid Goyal <kovid at kovidgoyal.net>
// SPDX-FileCopyrightText: 2008 Ashish Kulkarni <kulkarni.ashish@gmail.com>
// SPDX-FileCopyrightText: 2006 Søren Roug, European Environment Agency
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's `calibredb add` path for one file: src/calibre/ebooks/metadata/meta.py
// (get_metadata, metadata_from_filename), src/calibre/ebooks/metadata/book/base.py
// (smart_update), src/calibre/db/cache.py (create_book_entry) and src/calibre/db/write.py
// (normalize_whitespace and the title, authors, sort and series adapters).

mod opf;

use calibre_files_book::BookMetadata;
use serde::{Deserialize, Serialize};

use crate::NamingTrace;
use crate::python::{is_space, strip, uniq_by};
use crate::sorting::{author_to_author_sort, string_to_authors, title_sort};

const UNKNOWN: &str = "Unknown";

/// The record calibre's library holds for a loose book file after `calibredb add`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub title: String,
    pub title_sort: String,
    pub authors: Vec<String>,
    pub author_sort: String,
    pub languages: Vec<String>,
    pub series: Option<LibrarySeries>,
}

/// A series as calibre stores it; the index is whatever float the book gave, unbounded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibrarySeries {
    pub name: String,
    pub index: f64,
}

/// What `calibredb add` stores for `metadata`: the OPF's fields where present, the filename
/// pattern's where not, then calibre's computed sorts.
#[must_use]
pub fn add(metadata: &BookMetadata) -> Library {
    add_traced(metadata).0
}

pub(crate) fn add_traced(metadata: &BookMetadata) -> (Library, Vec<NamingTrace>) {
    let read = metadata
        .package
        .as_ref()
        .map_or_else(opf::Read::default, opf::read);
    let (filename_title, filename_authors) = from_filename(metadata.file_name.as_str());
    let file_title = read.title.filter(|title| title != UNKNOWN);
    let read_title_sort = file_title.as_ref().and(read.title_sort);
    let use_file_authors = read.authors.first().is_some_and(|first| {
        first != UNKNOWN || filename_authors.iter().map(String::as_str).eq([UNKNOWN])
    });
    let (authors, read_author_sort) = if use_file_authors {
        (read.authors, read.author_sort)
    } else {
        (filename_authors, None)
    };
    let title_from_file = file_title.is_some();
    let title = file_title.unwrap_or(filename_title);
    let author_sort = read_author_sort
        .filter(|sort| !sort.is_empty() && sort != UNKNOWN)
        .unwrap_or_else(|| {
            authors
                .iter()
                .map(|author| author_to_author_sort(author))
                .filter(|sort| !sort.is_empty())
                .collect::<Vec<_>>()
                .join(" & ")
        });
    let title = Some(title)
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| UNKNOWN.to_owned());
    let title_sort = read_title_sort
        .filter(|sort| !sort.is_empty())
        .unwrap_or_else(|| title_sort(&title, read.languages.first().map(String::as_str)));
    (
        Library {
            title: stored(&title).unwrap_or_else(|| UNKNOWN.to_owned()),
            title_sort: stored(&title_sort).unwrap_or_default(),
            authors: stored_authors(&authors),
            author_sort: stored(&author_sort).unwrap_or_default(),
            languages: stored_languages(read.languages),
            series: read.series.and_then(|series| {
                stored(&series.name).map(|name| LibrarySeries {
                    name,
                    index: series.index,
                })
            }),
        },
        [
            (!title_from_file).then_some(NamingTrace::TitleFromFilename),
            (!use_file_authors).then_some(NamingTrace::AuthorsFromFilename),
        ]
        .into_iter()
        .flatten()
        .collect(),
    )
}

/// `metadata_from_filename` with the default pattern `(?P<title>.+) - (?P<author>[^_]+)`, after
/// `_` becomes a space; the whole stem is the title when it doesn't match.
fn from_filename(file_name: &str) -> (String, Vec<String>) {
    let stem = file_name
        .rsplit_once('.')
        .map_or("", |(stem, _)| stem)
        .replace('_', " ");
    let (title, authors) = match pattern(&stem) {
        Some((title, author)) => (title.to_owned(), string_to_authors(author)),
        None => (String::new(), Vec::new()),
    };
    (
        Some(title)
            .filter(|title| !title.is_empty())
            .unwrap_or(stem),
        Some(authors)
            .filter(|authors| !authors.is_empty())
            .unwrap_or_else(|| vec![UNKNOWN.to_owned()]),
    )
}

/// The leftmost match of `.+ - [^_]+`: the greedy title runs to the last ` - ` before a newline
/// that leaves an author, overlapping separators included.
fn pattern(stem: &str) -> Option<(&str, &str)> {
    stem.char_indices()
        .filter(|(start, _)| {
            *start == 0
                || stem
                    .get(..*start)
                    .is_some_and(|before| before.ends_with('\n'))
        })
        .find_map(|(start, _)| {
            let line_end = stem
                .get(start..)?
                .find('\n')
                .map_or(stem.len(), |end| start.saturating_add(end));
            let line = stem.get(start..line_end)?;
            line.char_indices()
                .map(|(separator, _)| separator)
                .rfind(|separator| {
                    *separator > 0
                        && line
                            .get(*separator..)
                            .is_some_and(|rest| rest.starts_with(" - "))
                        && stem.len() > start.saturating_add(separator.saturating_add(3))
                })
                .and_then(|separator| {
                    let title_end = start.saturating_add(separator);
                    stem.get(start..title_end)
                        .zip(stem.get(title_end.saturating_add(3)..))
                })
        })
}

/// `db.write.single_text`: stripped, whitespace collapsed except the non-breaking spaces, and
/// `None` when nothing is left.
fn stored(text: &str) -> Option<String> {
    let breaks = |character: char| {
        is_space(character) && !matches!(character, '\u{a0}' | '\u{2007}' | '\u{202f}')
    };
    let collapsed = if text.is_ascii() || !text.contains(['\u{a0}', '\u{2007}', '\u{202f}']) {
        crate::python::collapse_whitespace(text)
    } else {
        text.split(breaks)
            .filter(|run| !run.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .trim_matches(' ')
            .to_owned()
    };
    Some(collapsed).filter(|text| !strip(text).is_empty())
}

/// The languages adapter: undetermined dropped, duplicates merged.
fn stored_languages(languages: Vec<String>) -> Vec<String> {
    uniq_by(
        &languages
            .into_iter()
            .filter(|language| language != "und")
            .collect::<Vec<_>>(),
        |earlier, later| earlier == later,
    )
}

/// The authors adapter: each one split on `&` and stored, empty ones dropped, case-insensitive
/// duplicates merged.
fn stored_authors(authors: &[String]) -> Vec<String> {
    let kept = uniq_by(
        &authors
            .iter()
            .flat_map(|author| author.split('&'))
            .filter_map(stored)
            .collect::<Vec<_>>(),
        |earlier, later| earlier.to_lowercase() == later.to_lowercase(),
    );
    Some(kept)
        .filter(|kept| !kept.is_empty())
        .unwrap_or_else(|| vec![UNKNOWN.to_owned()])
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::from_filename;

    #[rstest]
    #[case("Pattern Title - Pattern Author.epub", "Pattern Title", &["Pattern Author"])]
    #[case("A - B - C.epub", "A - B", &["C"])]
    #[case("Title - - Author.epub", "Title -", &["Author"])]
    #[case("Under_Score - Some_Body.epub", "Under Score", &["Some Body"])]
    #[case("no pattern here.epub", "no pattern here", &["Unknown"])]
    #[case("Trailing - .epub", "Trailing - ", &["Unknown"])]
    #[case("noextension", "", &["Unknown"])]
    fn the_default_filename_pattern(
        #[case] file_name: &str,
        #[case] title: &str,
        #[case] authors: &[&str],
    ) {
        assert_eq!(
            from_filename(file_name),
            (
                title.to_owned(),
                authors.iter().map(|author| (*author).to_owned()).collect()
            )
        );
    }
}
