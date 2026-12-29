// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{BookIndex, OnReader};
use crate::{BookUuid, IgnoredFields, ListedBook, Lpath, OutgoingBook, PeerText};

/// What the reader's list has said so far of each name.
pub(super) struct Comparison {
    /// The names of the books to be sent, when those are known: no other name is kept.
    wanted: Option<BTreeSet<Name>>,
    found: BTreeMap<Name, Listed>,
    listed: u32,
    unnamed: u32,
    unknown: IgnoredFields,
}

/// In lower case: the storage of many readers doesn't tell `A.epub` from `a.epub`.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Name(Box<str>);

/// What the reader has under one name.
///
/// The uuid that every entry with that name has. None once two differ, or when one has none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed(Option<BookUuid>);

/// Of a book, compared with what the reader has under its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Version {
    Same,
    Different,
}

impl Comparison {
    pub(super) fn of<'plan>(
        books: Option<impl Iterator<Item = (BookIndex, &'plan OutgoingBook)>>,
        unknown: &IgnoredFields,
    ) -> Self {
        Self {
            wanted: books.map(|books| books.map(|(_, book)| Name::of(&book.lpath)).collect()),
            found: BTreeMap::new(),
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
            Some(lpath) => match Name::listed(lpath) {
                Some(name)
                    if counted
                        .wanted
                        .as_ref()
                        .is_none_or(|wanted| wanted.contains(&name)) =>
                {
                    counted.with_named(name, Listed::of(listed))
                }
                Some(_) | None => counted,
            },
        }
    }

    fn with_named(mut self, name: Name, listed: Listed) -> Self {
        self.found
            .entry(name)
            .and_modify(|found| *found = found.and(listed))
            .or_insert(listed);
        self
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

    pub(super) fn find(&self, lpath: &Lpath) -> Option<&Listed> {
        self.found.get(&Name::of(lpath))
    }

    pub(super) fn on_reader<'plan>(
        &self,
        books: impl Iterator<Item = (BookIndex, &'plan OutgoingBook)>,
    ) -> OnReader {
        let (same, different): (Vec<_>, Vec<_>) = books
            .filter_map(|(index, book)| {
                Some((index, self.find(&book.lpath)?.version(book.metadata.uuid)))
            })
            .partition(|(_, version)| *version == Version::Same);
        let indices =
            |books: Vec<(BookIndex, Version)>| books.into_iter().map(|(index, _)| index).collect();
        OnReader {
            same: indices(same),
            different: indices(different),
        }
    }
}

impl Name {
    fn of(lpath: &Lpath) -> Self {
        Self(lpath.as_str().to_ascii_lowercase().into())
    }

    /// None when no book to be sent can have it.
    fn listed(lpath: &str) -> Option<Self> {
        Lpath::check(lpath)
            .is_ok()
            .then(|| Self(lpath.to_ascii_lowercase().into()))
    }
}

impl Listed {
    fn of(listed: &ListedBook) -> Self {
        Self(
            listed
                .uuid
                .as_ref()
                .and_then(|uuid| BookUuid::listed(uuid.as_str())),
        )
    }

    fn and(self, other: Self) -> Self {
        if self == other { self } else { Self(None) }
    }

    #[must_use]
    pub fn version(&self, uuid: BookUuid) -> Version {
        if self.0 == Some(uuid) {
            Version::Same
        } else {
            Version::Different
        }
    }
}
