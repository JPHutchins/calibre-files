// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::{BookIndex, OnReader};
use crate::{IgnoredFields, ListedBook, OutgoingBook, PeerText};

/// What the reader's list has said so far of the books to be sent. The list itself isn't kept.
pub(super) struct Comparison {
    /// By name.
    books: Box<[Compared]>,
    /// For each of `books`.
    found: Box<[Option<Version>]>,
    listed: u32,
    unnamed: u32,
    unknown: IgnoredFields,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Compared {
    /// In lower case: the storage of many readers doesn't tell `A.epub` from `a.epub`.
    name: Box<str>,
    book: BookIndex,
    uuid: Box<str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Version {
    Same,
    Different,
}

impl Comparison {
    pub(super) fn of<'plan>(
        books: impl Iterator<Item = (BookIndex, &'plan OutgoingBook)>,
        unknown: &IgnoredFields,
    ) -> Self {
        use std::collections::BTreeSet;

        let books: Box<[Compared]> = books
            .map(|(book, outgoing)| Compared {
                name: outgoing.lpath.as_str().to_ascii_lowercase().into(),
                book,
                uuid: outgoing.metadata.uuid.to_string().into(),
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Self {
            found: books.iter().map(|_| None).collect(),
            books,
            listed: 0,
            unnamed: 0,
            unknown: IgnoredFields::default().and(unknown),
        }
    }

    pub(super) fn naming(self, unknown: &IgnoredFields) -> Self {
        Self {
            unknown: self.unknown.and(unknown),
            ..self
        }
    }

    pub(super) fn with(self, listed: &ListedBook) -> Self {
        let counted = Self {
            listed: self.listed.saturating_add(1),
            ..self
        };
        match listed.lpath.as_ref().map(PeerText::as_str) {
            None | Some("") => Self {
                unnamed: counted.unnamed.saturating_add(1),
                ..counted
            },
            Some(lpath) => counted.with_named(&lpath.to_ascii_lowercase(), listed),
        }
    }

    fn with_named(self, name: &str, listed: &ListedBook) -> Self {
        let start = self.books.partition_point(|book| *book.name < *name);
        let end = self.books.partition_point(|book| *book.name <= *name);
        let found = self.found.get(start..end).unwrap_or_default();
        let versions: Box<[Option<Version>]> = self
            .books
            .get(start..end)
            .unwrap_or_default()
            .iter()
            .zip(found)
            .map(|(book, found)| Some(book.version(*found, listed)))
            .collect();
        if *found == *versions {
            self
        } else {
            Self {
                found: [
                    self.found.get(..start).unwrap_or_default(),
                    &versions,
                    self.found.get(end..).unwrap_or_default(),
                ]
                .concat()
                .into(),
                ..self
            }
        }
    }

    pub(super) fn listed(&self) -> u32 {
        self.listed
    }

    pub(super) fn unnamed(&self) -> u32 {
        self.unnamed
    }

    pub(super) fn unknown(&self) -> &IgnoredFields {
        &self.unknown
    }

    pub(super) fn on_reader(&self) -> OnReader {
        OnReader {
            same: self.all(Version::Same),
            different: self.all(Version::Different),
        }
    }

    fn all(&self, version: Version) -> Box<[BookIndex]> {
        use std::collections::BTreeSet;

        self.books
            .iter()
            .zip(&self.found)
            .filter(|(_, found)| **found == Some(version))
            .map(|(book, _)| book.book)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

impl Compared {
    /// The same only while every entry with its name has its uuid.
    fn version(&self, found: Option<Version>, listed: &ListedBook) -> Version {
        if found != Some(Version::Different)
            && listed.uuid.as_ref().map(PeerText::as_str) == Some(&*self.uuid)
        {
            Version::Same
        } else {
            Version::Different
        }
    }
}
