// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::ops::Range;

use super::machine::{Ending, Phase, Session, Transition};
use super::{
    BOOK_DEADLINE, BookIndex, BookOutcome, Books, Fate, Millis, Output, Quiet, REPLY_DEADLINE,
};
use crate::messages::{FreeSpaceBarrier, Request};
use crate::{Answer, BookLength, Empty, Frame, FreeSpaceReply, Lpath, OutgoingBook, ProtocolTrace};

impl Session {
    pub(super) fn planned(&self) -> &[OutgoingBook] {
        self.plan.books.as_ref().map_or(&[], Books::as_slice)
    }

    /// A graceful cancel lets the current book finish, then goes to the `FREE_SPACE` barrier as the
    /// last book does.
    pub(super) fn next_book(self, now: Millis) -> Transition {
        self.pass_over_books()
            .and(|session| session.send_book_or_barrier(now))
    }

    /// Up to the next book that is sent.
    pub(super) fn pass_over_books(self) -> Transition {
        let first = self.fates.len();
        let passed_over: Box<[(BookIndex, Fate)]> = (first..self.planned().len())
            .map_while(|index| {
                Some((
                    BookIndex::of(index),
                    self.passed_over(index)
                        .filter(|_| self.ending == Ending::Completed)?,
                ))
            })
            .collect();
        Transition::idle(Self {
            fates: self
                .fates
                .iter()
                .cloned()
                .chain(passed_over.iter().map(|(_, fate)| fate.clone()))
                .collect(),
            ..self
        })
        .extend(passed_over.into_iter().flat_map(|(book, fate)| {
            (fate == Fate::SkippedUnacceptedExtension)
                .then_some(Output::Trace(ProtocolTrace::ExtensionNotAccepted { book }))
                .into_iter()
                .chain([Output::Outcome(BookOutcome { book, fate })])
        }))
    }

    /// Why a book isn't sent, if it isn't.
    pub(super) fn passed_over(&self, index: usize) -> Option<Fate> {
        if self
            .planned()
            .get(index)
            .is_some_and(|book| !self.accepts(&book.lpath))
        {
            Some(Fate::SkippedUnacceptedExtension)
        } else {
            self.left_out(index).map(|why| Fate::LeftOut { why })
        }
    }

    /// The reader takes the last number for the end of the books, and only then tells its user that
    /// its storage ran full.
    fn sent_among(&self, books: Range<usize>) -> u32 {
        BookIndex::of(
            books
                .filter(|&index| self.passed_over(index).is_none())
                .count(),
        )
        .0
    }

    fn send_book_or_barrier(self, now: Millis) -> Transition {
        let deadline = now.after(if self.unconfirmed.is_some() {
            BOOK_DEADLINE
        } else {
            REPLY_DEADLINE
        });
        match self
            .planned()
            .get(self.fates.len())
            .filter(|_| self.ending == Ending::Completed)
            .cloned()
        {
            Some(book) => {
                let (index, length) = (BookIndex::of(self.fates.len()), book.length);
                let request = Request::SendBook {
                    book,
                    this_book: self.sent_among(0..self.fates.len()),
                    total_books: self.sent_among(0..self.planned().len()),
                };
                Transition::idle(Self {
                    quiet: None,
                    ..self
                })
                .send(&request)
                .enter(Phase::AwaitingSendOk {
                    deadline,
                    book: index,
                    length,
                })
            }
            None => Transition::idle(self)
                .send(&Request::FreeSpace)
                .enter(Phase::AwaitingFreeSpace { deadline }),
        }
    }

    pub(super) fn accepts(&self, lpath: &Lpath) -> bool {
        lpath
            .as_str()
            .rsplit_once('.')
            .is_some_and(|(_, extension)| {
                self.accepted
                    .iter()
                    .any(|accepted| accepted.as_str().eq_ignore_ascii_case(extension))
            })
    }

    /// Book bytes go out only on the reader's `OK` to their `SEND_BOOK`.
    pub(super) fn send_ok(
        self,
        now: Millis,
        frame: &Frame,
        book: BookIndex,
        length: BookLength,
    ) -> Transition {
        self.answer::<Empty>(frame, |session, answer| {
            session
                .confirm()
                .and(|session| session.after_send_ok(now, answer, book, length))
        })
    }

    fn after_send_ok(
        self,
        now: Millis,
        answer: Answer<Empty>,
        book: BookIndex,
        length: BookLength,
    ) -> Transition {
        match answer {
            Answer::Ok(Empty {}) => Transition::idle(self)
                .push(Output::Trace(ProtocolTrace::BookBytesRequested {
                    book,
                    length,
                }))
                .push(Output::Stream { book, length })
                .enter(Phase::Streaming),
            Answer::Error(error) => self.decide(
                Fate::Refused {
                    message: (&error.message).into(),
                },
                now,
            ),
        }
    }

    /// Written is not yet received: the book counts as delivered once the reader answers past it.
    pub(super) fn streamed(self, now: Millis) -> Transition {
        Transition::idle(Self {
            unconfirmed: Some(self.fates.len()),
            fates: self
                .fates
                .iter()
                .cloned()
                .chain([Fate::Delivered])
                .collect(),
            ..self
        })
        .and(|session| session.next_book(now))
    }

    /// The reader answered a request sent after the last written book, so it read all of it.
    fn confirm(self) -> Transition {
        match self.unconfirmed {
            Some(index) => Transition::idle(Self {
                unconfirmed: None,
                ..self
            })
            .push(Output::Outcome(BookOutcome {
                book: BookIndex::of(index),
                fate: Fate::Delivered,
            })),
            None => Transition::idle(self),
        }
    }

    fn decide(self, fate: Fate, now: Millis) -> Transition {
        let book = BookIndex::of(self.fates.len());
        Transition::idle(Self {
            fates: self.fates.iter().cloned().chain([fate.clone()]).collect(),
            ..self
        })
        .push(Output::Outcome(BookOutcome { book, fate }))
        .and(|session| session.next_book(now))
    }

    /// After book bytes, the eject is built only from the barrier's reply, so it can never share a
    /// write with them.
    pub(super) fn free_space(self, now: Millis, frame: &Frame) -> Transition {
        self.answer::<FreeSpaceReply>(frame, |session, answer| {
            session.confirm().and(|session| {
                Self {
                    quiet: Some(Quiet::after_the_books(FreeSpaceBarrier::answered(&answer))),
                    ..session
                }
                .through_the_books(now)
            })
        })
    }
}
