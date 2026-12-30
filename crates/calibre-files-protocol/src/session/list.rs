// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::comparison::{Comparison, Listed};
use super::handshake::is_empty_ok;
use super::machine::{About, Ending, Keepalive, Limits, Phase, Session, Transition};
use super::{
    BookIndex, LIST_DEADLINE, LeftOut, ListFault, MAX_LISTED, Millis, Output, Replacement,
    ReplacementQuestion,
};
use crate::messages::{Request, decode_book_count, decode_listed_book};
use crate::{
    Answer, DecodeError, Decoded, Frame, IgnoredFields, Lpath, Opcode, ProtocolTrace, opcode_of,
};

/// The reader sends its list in one go and hears nothing until it is through, so no book
/// and no eject is sent before its end.
pub(super) enum List {
    NotRead,
    Reading(Comparison),
    /// Every name on it, and not only those of the books to be sent.
    Read(Comparison),
    /// It isn't asked for again.
    GivenUp(ListFault),
}

/// On the books to be sent.
pub(super) enum Verdict {
    /// Every book is left out when the list was given up.
    Open,
    /// Each book in it is left out.
    Different(Box<[BookIndex]>),
    /// The user said to send whatever the list says.
    Overruled,
}

impl Session {
    pub(super) fn list_or_books(self, now: Millis) -> Transition {
        match (
            &self.plan.books,
            self.plan.replacement,
            &self.verdict,
            &self.list,
        ) {
            (None, _, _, List::NotRead) => self.read_the_list(now),
            (None, _, _, List::Reading(_) | List::Read(_) | List::GivenUp(_)) => {
                self.wait_for_the_books(Keepalive::next(now))
            }
            (
                Some(_),
                Replacement::Ask { .. } | Replacement::Never,
                Verdict::Open,
                List::NotRead,
            ) if self.accepted_books().next().is_some() => self.read_the_list(now),
            (Some(_), Replacement::Always, _, _)
            | (Some(_), _, Verdict::Different(_) | Verdict::Overruled, _)
            | (Some(_), _, Verdict::Open, List::NotRead) => self.next_book(now),
            (
                Some(_),
                Replacement::Ask { .. } | Replacement::Never,
                Verdict::Open,
                List::Reading(_) | List::Read(_) | List::GivenUp(_),
            ) => self.leave_every_book_out(now, Keepalive::next(now)),
        }
    }

    /// What the reader has under `lpath`, without regard to the case of ASCII letters: what it was
    /// sent on this connection, or else what its list says. None as well before its whole list is
    /// read, and for a format that it doesn't accept.
    #[must_use]
    pub fn listed(&self, lpath: &Lpath) -> Option<&Listed> {
        match &self.list {
            List::Read(comparison) if self.accepts(lpath) => self
                .delivered
                .find(lpath)
                .or_else(|| comparison.find(lpath)),
            List::Read(_) | List::NotRead | List::Reading(_) | List::GivenUp(_) => None,
        }
    }

    fn read_the_list(self, now: Millis) -> Transition {
        Transition::idle(self)
            .send(&Request::GetBookCount)
            .enter(Phase::AwaitingBookCount {
                limits: Limits::new(now, LIST_DEADLINE),
            })
    }

    fn accepted_books(&self) -> impl Iterator<Item = (BookIndex, &crate::OutgoingBook)> {
        self.planned()
            .iter()
            .enumerate()
            .map(|(index, book)| (BookIndex::of(index), book))
            .filter(|(_, book)| self.accepts(&book.lpath))
    }

    /// The reader's own parting `NOOP` is no part of its list.
    pub(super) fn list_frame(self, now: Millis, frame: &Frame) -> Transition {
        if opcode_of(frame) == Ok(Opcode::Noop.into()) {
            return Transition::idle(self).push(Output::Trace(ProtocolTrace::ClientNoop));
        }
        match self.phase {
            Phase::AwaitingBookCount { limits } => self.count(now, limits, frame),
            Phase::ReadingList { limits, left } => self.entry(now, limits, left, frame),
            Phase::Asking {
                about,
                keepalive: Keepalive::BehindTheList(_),
            } if is_empty_ok(frame) => Transition::idle(self)
                .push(Output::Trace(ProtocolTrace::ListDrained))
                .enter(Phase::Asking {
                    about,
                    keepalive: Keepalive::next(now),
                }),
            Phase::DrainingList { .. } if is_empty_ok(frame) => Transition::idle(self)
                .push(Output::Trace(ProtocolTrace::ListDrained))
                .and(|session| match session.ending {
                    Ending::Completed => session.list_or_books(now),
                    Ending::Declined(_) | Ending::Cancelled | Ending::AllLeftOut => {
                        session.eject(now)
                    }
                }),
            Phase::Asking {
                about,
                keepalive: Keepalive::BehindTheList(_),
            } => Transition::idle(self).enter(Phase::Asking {
                about,
                keepalive: Keepalive::behind_the_list(now),
            }),
            Phase::DrainingList { limits } => Transition::idle(self).enter(Phase::DrainingList {
                limits: limits.heard(now),
            }),
            Phase::Asking {
                keepalive: Keepalive::Due(_) | Keepalive::Owed(_),
                ..
            }
            | Phase::AwaitingInitializationInfo { .. }
            | Phase::AwaitingDeviceInformation { .. }
            | Phase::Draining { .. }
            | Phase::AwaitingSendOk { .. }
            | Phase::Streaming
            | Phase::AwaitingFreeSpace { .. }
            | Phase::AwaitingEjectReply { .. }
            | Phase::Closing { .. }
            | Phase::Ended => Transition::idle(self),
        }
    }

    fn count(self, now: Millis, limits: Limits, frame: &Frame) -> Transition {
        let Decoded { message, ignored } = listed(decode_book_count(frame));
        let comparison = Comparison::of(
            self.plan.books.as_ref().map(|_| self.accepted_books()),
            &ignored,
        );
        match message.map(|reply| u32::try_from(reply.count)) {
            Some(Ok(left)) if left <= MAX_LISTED => self.read_on(now, limits, left, comparison),
            Some(_) => self.reading(comparison).give_up(now, ListFault::TooLong),
            None => self.reading(comparison).give_up(now, ListFault::Broken),
        }
    }

    fn entry(self, now: Millis, limits: Limits, left: u32, frame: &Frame) -> Transition {
        let Decoded { message, ignored } = listed(decode_listed_book(frame));
        match (message, self.list) {
            (Some(book), List::Reading(comparison)) => Self {
                list: List::NotRead,
                ..self
            }
            .read_on(
                now,
                limits,
                left.saturating_sub(1),
                comparison.naming(&ignored).with(&book),
            ),
            (None, List::Reading(comparison)) => Self {
                list: List::Reading(comparison.naming(&ignored)),
                ..self
            }
            .give_up(now, ListFault::Broken),
            (_, list @ (List::NotRead | List::Read(_) | List::GivenUp(_))) => {
                Self { list, ..self }.give_up(now, ListFault::Broken)
            }
        }
    }

    fn reading(self, comparison: Comparison) -> Self {
        Self {
            list: List::Reading(comparison),
            ..self
        }
    }

    fn read_on(self, now: Millis, limits: Limits, left: u32, comparison: Comparison) -> Transition {
        if left == 0 {
            self.read(now, comparison)
        } else {
            Transition::idle(self.reading(comparison)).enter(Phase::ReadingList {
                limits: limits.heard(now),
                left,
            })
        }
    }

    fn read(self, now: Millis, comparison: Comparison) -> Transition {
        if self.plan.books.is_some() {
            self.compared(now, comparison, Keepalive::next(now))
        } else {
            Transition::idle(Self {
                list: List::Read(comparison),
                ..self
            })
            .push(Output::ListRead)
            .and(|session| session.wait_for_the_books(Keepalive::next(now)))
        }
    }

    pub(super) fn compared(
        self,
        now: Millis,
        comparison: Comparison,
        keepalive: Keepalive,
    ) -> Transition {
        let on_reader = comparison.on_reader(&self.delivered, self.accepted_books());
        let read = ProtocolTrace::ListRead {
            listed: comparison.listed(),
            unnamed: comparison.unnamed(),
            same: on_reader.same.len(),
            different: on_reader.different.len(),
            unknown: comparison.unknown().clone(),
        };
        let nothing_differs = on_reader.different.is_empty();
        let list = if comparison.is_of_every_name() {
            List::Read(comparison.traced())
        } else {
            List::NotRead
        };
        match self.plan.replacement {
            Replacement::Always => Transition::idle(Self {
                list,
                verdict: Verdict::Overruled,
                ..self
            })
            .push(Output::Trace(read)),
            Replacement::Ask { .. } | Replacement::Never => Transition::idle(Self {
                list,
                verdict: Verdict::Different(on_reader.different.clone()),
                ..self
            })
            .push(Output::Trace(read))
            .push(Output::OnReader(on_reader)),
        }
        .and(|session| match session.plan.replacement {
            Replacement::Ask { timeout } if !nothing_differs => session.ask(
                About::List {
                    question: ReplacementQuestion::Replace,
                    until: now.after(timeout),
                },
                keepalive,
            ),
            Replacement::Ask { .. } | Replacement::Always | Replacement::Never => {
                session.go_on(now, keepalive)
            }
        })
    }

    pub(super) fn give_up(self, now: Millis, fault: ListFault) -> Transition {
        use super::AfterBooks;

        let unknown = self.unknown_fields_of_the_list_read_so_far();
        Transition::idle(Self {
            list: List::GivenUp(fault),
            ..self
        })
        .push(Output::Trace(ProtocolTrace::ListGivenUp { fault, unknown }))
        .and(|session| {
            match (
                &session.plan.books,
                session.plan.replacement,
                session.plan.after,
            ) {
                (Some(_), Replacement::Never, AfterBooks::Eject) => {
                    session.leave_every_book_out(now, Keepalive::behind_the_list(now))
                }
                (Some(_), _, _) => Transition::idle(session)
                    .send(&Request::Keepalive)
                    .and(|session| session.unread(now, fault, Keepalive::behind_the_list(now))),
                (None, _, _) => Transition::idle(session)
                    .send(&Request::Keepalive)
                    .push(Output::ListUnread(fault))
                    .and(|session| session.wait_for_the_books(Keepalive::behind_the_list(now))),
            }
        })
    }

    pub(super) fn unread(self, now: Millis, fault: ListFault, keepalive: Keepalive) -> Transition {
        match self.plan.replacement {
            Replacement::Ask { timeout } if self.accepted_books().next().is_some() => self.ask(
                About::List {
                    question: ReplacementQuestion::SendAnyway { fault },
                    until: now.after(timeout),
                },
                keepalive,
            ),
            Replacement::Never => self.leave_every_book_out(now, keepalive),
            Replacement::Ask { .. } | Replacement::Always => Self {
                verdict: Verdict::Overruled,
                ..self
            }
            .go_on(now, keepalive),
        }
    }

    /// None once the list is compared or given up, when a trace has named them.
    pub(super) fn unknown_fields_of_the_list_read_so_far(&self) -> IgnoredFields {
        match &self.list {
            List::Reading(comparison) | List::Read(comparison) => comparison.unknown().clone(),
            List::NotRead | List::GivenUp(_) => IgnoredFields::default(),
        }
    }

    pub(super) fn left_out(&self, index: usize) -> Option<LeftOut> {
        match (&self.verdict, &self.list) {
            (Verdict::Different(books), _) => books
                .binary_search(&BookIndex::of(index))
                .is_ok()
                .then_some(LeftOut::DifferentOnReader),
            (Verdict::Open, List::GivenUp(fault)) => Some(LeftOut::ListUnread(*fault)),
            (Verdict::Open, List::NotRead | List::Reading(_) | List::Read(_))
            | (Verdict::Overruled, _) => None,
        }
    }
}

/// No message when the reader refused, or sent something else.
fn listed<T>(decoded: Result<Decoded<Answer<T>>, DecodeError>) -> Decoded<Option<T>> {
    match decoded {
        Ok(Decoded { message, ignored }) => Decoded {
            message: match message {
                Answer::Ok(listed) => Some(listed),
                Answer::Error(_) => None,
            },
            ignored,
        },
        Err(_) => Decoded {
            message: None,
            ignored: IgnoredFields::default(),
        },
    }
}
