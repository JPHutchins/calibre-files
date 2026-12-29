// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::path::Path;

use async_channel::Sender;
use calibre_files_protocol::{BookUuid, Listed, Lpath, Millis, Version};

use crate::api::{BookFile, MarkError, Marked};
use crate::drive::Fixed;
use crate::event::Mark;
use crate::helper::{Lease, Submitted};
use crate::hooks::Hooks;
use crate::prepare::Reader;

/// Between two events with marks.
const BETWEEN_MARKS: Millis = Millis(50);

/// The books that are being compared with the reader's list. Dropped, it is given up.
pub(crate) struct Marking {
    left: std::vec::IntoIter<BookFile>,
    in_hand: Option<(BookFile, Look)>,
    reader: Reader,
    marks: Vec<Mark>,
    next_marks: Millis,
    reply: Sender<Result<Marked, MarkError>>,
}

/// The whole book is read only when the reader has one with its name.
enum Look {
    Naming(Submitted<Option<(Lpath, Option<BookUuid>)>>),
    Hashing(Listed, Submitted<Option<BookUuid>>),
}

pub(crate) enum Looked {
    Named(Option<(Lpath, Option<BookUuid>)>),
    Hashed(Option<BookUuid>),
    MarksDue,
}

impl Marking {
    pub(crate) fn start<H: Hooks>(
        books: Box<[BookFile]>,
        reply: Sender<Result<Marked, MarkError>>,
        helper: &Lease<'_, H>,
        now: Millis,
    ) -> Option<Self> {
        Self {
            left: books.into_vec().into_iter(),
            in_hand: None,
            reader: Reader::default(),
            marks: Vec::new(),
            next_marks: now,
            reply,
        }
        .next_book(helper)
        .unless_done()
    }

    fn next_book<H: Hooks>(mut self, helper: &Lease<'_, H>) -> Self {
        use crate::prepare::name_now;

        let in_hand = self.left.next().map(|file| {
            let (path, unwanted) = (file.0.clone(), self.reader.unwanted());
            let naming = helper.look(move |worker| name_now(Path::new(&*path), unwanted, worker));
            (file, Look::Naming(naming))
        });
        Self { in_hand, ..self }
    }

    /// Pending with neither a mark to be told nor a book in hand.
    pub(crate) async fn looked<H: Hooks>(&self, fixed: &Fixed<'_, H>) -> Looked {
        use async_io::Timer;
        use futures_lite::{FutureExt, future};

        async {
            if self.marks.is_empty() {
                future::pending().await
            } else {
                Timer::at(fixed.instant(self.next_marks)).await;
                Looked::MarksDue
            }
        }
        .or(async {
            match &self.in_hand {
                Some((_, Look::Naming(naming))) => {
                    Looked::Named(naming.done(fixed.core).await.flatten())
                }
                Some((_, Look::Hashing(_, hashing))) => {
                    Looked::Hashed(hashing.done(fixed.core).await.flatten())
                }
                None => future::pending().await,
            }
        })
        .await
    }

    /// `None` once every book was looked at and every mark told.
    pub(crate) fn after<H: Hooks>(
        self,
        looked: Looked,
        fixed: &Fixed<'_, H>,
        helper: &Lease<'_, H>,
        listed: impl Fn(&Lpath) -> Option<Listed>,
    ) -> Option<Self> {
        match looked {
            Looked::MarksDue => self.told(fixed),
            Looked::Named(named) => match named
                .and_then(|(lpath, uuid)| Some((listed(&lpath)?, uuid)))
            {
                Some((listed, Some(uuid))) => self.marked(listed.version(uuid)).next_book(helper),
                Some((listed, None)) => self.hashing(helper, listed),
                None => self.next_book(helper),
            },
            Looked::Hashed(uuid) => match (&self.in_hand, uuid) {
                (Some((_, Look::Hashing(listed, _))), Some(uuid)) => {
                    let version = listed.version(uuid);
                    self.marked(version)
                }
                _ => self,
            }
            .next_book(helper),
        }
        .unless_done()
    }

    fn unless_done(self) -> Option<Self> {
        use crate::control::respond;

        if self.in_hand.is_some() || !self.marks.is_empty() {
            Some(self)
        } else {
            respond(&self.reply, Ok(Marked::All));
            None
        }
    }

    fn told<H: Hooks>(self, fixed: &Fixed<'_, H>) -> Self {
        use crate::event::EventKind;

        fixed.emit(EventKind::BooksMarked {
            marks: self.marks.into(),
        });
        Self {
            marks: Vec::new(),
            next_marks: Millis(fixed.now().0.saturating_add(BETWEEN_MARKS.0)),
            ..self
        }
    }

    fn marked(mut self, version: Version) -> Self {
        self.marks
            .extend(self.in_hand.take().map(|(file, _)| Mark { file, version }));
        self
    }

    fn hashing<H: Hooks>(self, helper: &Lease<'_, H>, listed: Listed) -> Self {
        use crate::prepare::uuid_now;

        Self {
            in_hand: self.in_hand.map(|(file, _)| {
                let (path, unwanted) = (file.0.clone(), self.reader.unwanted());
                let hashing =
                    helper.look(move |worker| uuid_now(Path::new(&*path), unwanted, worker));
                (file, Look::Hashing(listed, hashing))
            }),
            ..self
        }
    }
}
