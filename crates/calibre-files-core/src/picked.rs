// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::BookIndex;

use crate::Core;
use crate::api::{AddBooksError, BookFile, SessionId};
use crate::helper::Lease;
use crate::hooks::Hooks;
use crate::prepare::{Prepared, Preparing, Reader};

/// The books that a send was given.
pub(crate) struct Picked {
    pub(crate) files: Box<[BookFile]>,
    /// The first of them, as far as they are read.
    pub(crate) prepared: Vec<Prepared>,
    in_hand: Option<(Reader, Preparing)>,
}

impl Picked {
    pub(crate) fn unread(files: Box<[BookFile]>) -> Self {
        Self {
            files,
            prepared: Vec::new(),
            in_hand: None,
        }
    }

    pub(crate) fn being_read<H: Hooks>(files: Box<[BookFile]>, helper: &Lease<'_, H>) -> Self {
        Self::unread(files).with_next_in_hand(helper, Reader::default())
    }

    fn with_next_in_hand<H: Hooks>(self, helper: &Lease<'_, H>, reader: Reader) -> Self {
        Self {
            in_hand: self
                .files
                .get(self.prepared.len())
                .map(|file| crate::prepare::prepare(helper, file.clone(), &reader))
                .map(|book| (reader, book)),
            ..self
        }
    }

    pub(crate) fn cannot_add(&self, books: &[BookFile]) -> Option<AddBooksError> {
        use calibre_files_protocol::Books;

        if books.is_empty() {
            Some(AddBooksError::NoBooks)
        } else if self.files.len().saturating_add(books.len()) > Books::MAX {
            Some(AddBooksError::TooManyBooks { most: Books::MAX })
        } else {
            None
        }
    }

    pub(crate) fn adding<H: Hooks>(
        self,
        core: &Core<H>,
        id: SessionId,
        helper: &Lease<'_, H>,
        books: Box<[BookFile]>,
    ) -> Self {
        use crate::event::EventKind;
        use crate::trace::CoreTrace;

        core.trace_core(CoreTrace::BooksAdded { books: books.len() });
        core.emit(
            id,
            EventKind::BooksAdded {
                books: books.clone(),
            },
        );
        let more = Self {
            files: self.files.into_iter().chain(books).collect(),
            ..self
        };
        if more.in_hand.is_some() {
            more
        } else {
            more.with_next_in_hand(helper, Reader::default())
        }
    }

    /// The book in hand, once it is read. Pending while there is none.
    pub(crate) async fn next<H: Hooks>(&self, core: &Core<H>) -> Prepared {
        use futures_lite::future;

        match &self.in_hand {
            Some((_, book)) => book.done(core).await,
            None => future::pending().await,
        }
    }

    pub(crate) fn with<H: Hooks>(
        mut self,
        core: &Core<H>,
        id: SessionId,
        helper: &Lease<'_, H>,
        book: Prepared,
    ) -> Self {
        core.hooks().prepared();
        self.prepared
            .push(accounted(core, id, &self.prepared, book));
        match self.in_hand.take() {
            Some((reader, _)) => self.with_next_in_hand(helper, reader),
            None => self,
        }
    }

    /// The book in hand is read no further.
    pub(crate) fn given_up(self) -> Self {
        Self {
            in_hand: None,
            ..self
        }
    }

    pub(crate) fn all_read(&self) -> bool {
        self.prepared.len() == self.files.len()
    }
}

/// `book` as it goes after `earlier`: left out when it has the name of one of them.
fn accounted<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    earlier: &[Prepared],
    book: Prepared,
) -> Prepared {
    use crate::api::BookOutcome;
    use crate::event::EventKind;
    use crate::trace::CoreTrace;

    book.traces.iter().for_each(|trace| core.trace(trace));
    match same_name(earlier, &book) {
        None => book,
        Some(first) => {
            let index = BookIndex::of(earlier.len());
            let outcome = BookOutcome::SameNameAs(first);
            core.trace_core(CoreTrace::SameName { book: index, first });
            core.emit(
                id,
                EventKind::BookFinished {
                    index,
                    outcome: outcome.clone(),
                },
            );
            Prepared {
                book: Err(outcome),
                ..book
            }
        }
    }
}

fn same_name(earlier: &[Prepared], book: &Prepared) -> Option<BookIndex> {
    let named = book.book.as_ref().ok()?;
    earlier
        .iter()
        .position(|earlier| {
            earlier
                .book
                .as_ref()
                .is_ok_and(|earlier| earlier.lpath.is_same_file_as(&named.lpath))
        })
        .map(BookIndex::of)
}
