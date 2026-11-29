// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::machine::{Ending, Phase, Session, Transition};
use super::{BookIndex, BookOutcome, Fate, Millis, Output, REPLY_DEADLINE};
use crate::messages::{Eject, FreeSpaceBarrier, Request};
use crate::{Answer, BookLength, Empty, Frame, FreeSpaceReply, OutgoingBook, ProtocolTrace};

impl Session {
    /// Skip every next book the reader doesn't accept, then send the first it does; after the
    /// last book, or once a graceful cancel has let the current one finish, send the `FREE_SPACE`
    /// barrier.
    pub(super) fn next_book(self, now: Millis) -> Transition {
        let first = self.fates.len();
        let skips: Box<[usize]> = (first..self.plan.books.len())
            .take_while(|&index| {
                self.ending == Ending::Completed
                    && self
                        .plan
                        .books
                        .get(index)
                        .is_some_and(|book| !self.accepts(book))
            })
            .collect();
        Transition::idle(Self {
            fates: self
                .fates
                .iter()
                .cloned()
                .chain(skips.iter().map(|_| Fate::SkippedUnacceptedExtension))
                .collect(),
            ..self
        })
        .extend(skips.iter().flat_map(|&index| {
            [
                Output::Trace(ProtocolTrace::ExtensionNotAccepted {
                    book: BookIndex::of(index),
                }),
                Output::Outcome(BookOutcome {
                    book: BookIndex::of(index),
                    fate: Fate::SkippedUnacceptedExtension,
                }),
            ]
        }))
        .and(|session| session.send_book_or_barrier(now))
    }

    fn send_book_or_barrier(self, now: Millis) -> Transition {
        let deadline = now.after(REPLY_DEADLINE);
        match self
            .plan
            .books
            .get(self.fates.len())
            .filter(|_| self.ending == Ending::Completed)
            .cloned()
        {
            Some(book) => {
                let (index, length) = (BookIndex::of(self.fates.len()), book.length);
                let request = Request::SendBook {
                    book,
                    this_book: index.0,
                    total_books: BookIndex::of(self.plan.books.len()).0,
                };
                Transition::idle(self)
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

    pub(super) fn accepts(&self, book: &OutgoingBook) -> bool {
        book.lpath
            .as_str()
            .rsplit_once('.')
            .is_some_and(|(_, extension)| {
                self.accepted
                    .iter()
                    .any(|accepted| accepted.as_str().eq_ignore_ascii_case(extension))
            })
    }

    /// Book bytes go out only on the reader's `OK` to their `SEND_BOOK`; an `ERROR` skips the book.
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

    /// The eject is built only from the barrier's reply, so it can never share a write with book bytes.
    pub(super) fn free_space(self, now: Millis, frame: &Frame) -> Transition {
        self.answer::<FreeSpaceReply>(frame, |session, answer| {
            session
                .confirm()
                .send(&Request::Eject(Eject::after(FreeSpaceBarrier::answered(
                    &answer,
                ))))
                .enter(Phase::AwaitingEjectReply {
                    deadline: now.after(REPLY_DEADLINE),
                })
        })
    }
}
