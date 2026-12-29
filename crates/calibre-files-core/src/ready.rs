// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::{BookIndex, Books, Lpath, OutgoingBook};

use crate::api::BookFile;
use crate::prepare::Prepared;

/// The books that can be sent, each list in the plan's order.
pub(crate) struct Ready {
    pub(crate) books: Books,
    pub(crate) files: Box<[BookFile]>,
    pub(crate) lpaths: Box<[Lpath]>,
    pub(crate) plan_to_user: Box<[usize]>,
}

impl Ready {
    pub(crate) fn of(prepared: &[Prepared]) -> Option<Self> {
        let ready: Vec<(usize, &BookFile, &OutgoingBook)> = prepared
            .iter()
            .enumerate()
            .filter_map(|(index, book)| Some((index, &book.file, book.book.as_ref().ok()?)))
            .collect();
        Some(Self {
            books: Books::new(ready.iter().map(|(_, _, book)| (*book).clone()).collect())?,
            files: ready.iter().map(|(_, file, _)| (*file).clone()).collect(),
            lpaths: ready
                .iter()
                .map(|(_, _, book)| book.lpath.clone())
                .collect(),
            plan_to_user: ready.iter().map(|(index, _, _)| *index).collect(),
        })
    }

    pub(crate) fn user_index(&self, book: BookIndex) -> BookIndex {
        BookIndex(
            usize::try_from(book.0)
                .ok()
                .and_then(|planned| self.plan_to_user.get(planned))
                .and_then(|user| u32::try_from(*user).ok())
                .unwrap_or(book.0),
        )
    }
}
