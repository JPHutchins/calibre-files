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
