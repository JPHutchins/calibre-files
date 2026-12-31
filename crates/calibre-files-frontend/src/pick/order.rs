// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cmp::Reverse;

use calibre_files_core::BookFile;

use super::{Entry, Place};

/// The path itself comes last, so that no two entries rank the same.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Folder {
        name: String,
        path: Box<str>,
    },
    Book {
        newest: Reverse<Option<i64>>,
        name: String,
        path: Box<str>,
    },
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// However long it is.
    Number {
        digits: usize,
        value: String,
    },
    Text(String),
}

/// Each book once, by its file name, in which a number counts as one.
///
/// ```
/// # use calibre_files_core::BookFile;
/// # use calibre_files_frontend::in_name_order;
/// let ordered = |paths: &[&str]| -> Vec<String> {
///     in_name_order(paths.iter().map(|path| BookFile((*path).into())))
///         .iter()
///         .map(|book| book.0.to_string())
///         .collect()
/// };
/// assert_eq!(
///     ordered(&["/b/Saga 10.epub", "/a/saga 9.epub", "/b/Saga 010 b.epub", "/b/Emma.epub"]),
///     ["/b/Emma.epub", "/a/saga 9.epub", "/b/Saga 10.epub", "/b/Saga 010 b.epub"]
/// );
/// assert_eq!(
///     ordered(&["/b/Dune 2.epub", "/b/Dune.kepub.epub", "/b/Dune.epub"]),
///     ["/b/Dune.epub", "/b/Dune.kepub.epub", "/b/Dune 2.epub"]
/// );
/// assert_eq!(ordered(&["/b/2.epub", "/a/2.epub", "/b/2.epub"]), ["/a/2.epub", "/b/2.epub"]);
/// let longer_than_any_integer = ["/b/1", &"0".repeat(40), ".epub"].concat();
/// assert_eq!(
///     ordered(&[&longer_than_any_integer, "/b/9.epub"]),
///     ["/b/9.epub", &longer_than_any_integer]
/// );
/// ```
#[must_use]
pub fn in_name_order(books: impl IntoIterator<Item = BookFile>) -> Box<[BookFile]> {
    use std::collections::BTreeMap;

    books
        .into_iter()
        .map(|book| ((parts(&book), book.0.clone()), book))
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

fn parts(book: &BookFile) -> Vec<Part> {
    use std::path::Path;

    const BEFORE_ALL_OTHERS: &str = "\0";

    Path::new(&*book.0)
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().to_lowercase())
        .replace('.', BEFORE_ALL_OTHERS)
        .chars()
        .collect::<Vec<_>>()
        .chunk_by(|one, next| one.is_ascii_digit() == next.is_ascii_digit())
        .map(|part| {
            if part.first().is_some_and(char::is_ascii_digit) {
                let value: String = part.iter().skip_while(|digit| **digit == '0').collect();
                Part::Number {
                    digits: value.len(),
                    value,
                }
            } else {
                Part::Text(part.iter().collect())
            }
        })
        .collect()
}

pub(super) fn rows(entries: Box<[Entry]>) -> Box<[Entry]> {
    use std::collections::BTreeMap;

    entries
        .into_iter()
        .map(|entry| (rank(&entry), entry))
        .collect::<BTreeMap<_, _>>()
        .into_values()
        .collect()
}

pub(super) fn row_of(book: &BookFile, rows: &[Entry]) -> Option<usize> {
    rows.iter()
        .position(|row| matches!(row, Entry::Book { file, .. } if file == book))
}

pub(super) fn row_towards(place: &Place, rows: &[Entry]) -> Option<usize> {
    use std::path::Path;

    rows.iter().position(|row| match (row, place) {
        (Entry::Folder(row), Place::Folder(path)) => Path::new(&**path).starts_with(&**row),
        (Entry::Folder(_), Place::Drives) | (Entry::Book { .. }, _) => false,
    })
}

fn rank(entry: &Entry) -> Rank {
    match entry {
        Entry::Folder(path) => Rank::Folder {
            name: path.to_lowercase(),
            path: path.clone(),
        },
        Entry::Book { file, modified, .. } => Rank::Book {
            newest: Reverse(modified.map(|modified| modified.at)),
            name: file.0.to_lowercase(),
            path: file.0.clone(),
        },
    }
}
