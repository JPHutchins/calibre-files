// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::comparison::Comparison;
use super::handshake::is_empty_ok;
use super::machine::{Ending, Owed, Phase, Session, Transition};
use super::{
    BookIndex, LIST_DEADLINE, LeftOut, ListFault, MAX_LISTED, Millis, OnReader, Output,
    REPLY_DEADLINE, Replacement,
};
use crate::messages::{Request, decode_book_count, decode_listed_book};
use crate::{
    Answer, BookCountReply, DecodeError, Decoded, Frame, IgnoredFields, Opcode, ProtocolTrace,
    opcode_of,
};

/// The reader sends its list in one go and hears nothing until it is through, so no book
/// and no eject is sent before its end.
pub(super) enum List {
    NotAsked,
    Reading(Comparison),
    Compared(OnReader),
    GivenUp,
}

impl Session {
    pub(super) fn list_or_books(self, now: Millis) -> Transition {
        match (self.plan.replacement, &self.list) {
            (Replacement::Never, List::NotAsked) if self.accepted_books().next().is_some() => {
                self.ask_for_the_list(now)
            }
            (Replacement::Always, _) | (Replacement::Never, List::NotAsked | List::Compared(_)) => {
                self.next_book(now)
            }
            (Replacement::Never, List::Reading(_) | List::GivenUp) => {
                self.give_up(now, ListFault::Broken)
            }
        }
    }

    fn accepted_books(&self) -> impl Iterator<Item = (BookIndex, &crate::OutgoingBook)> {
        (0..self.plan.books.len())
            .filter_map(|index| Some((BookIndex::of(index), self.plan.books.get(index)?)))
            .filter(|(_, book)| self.accepts(book))
    }

    fn ask_for_the_list(self, now: Millis) -> Transition {
        let comparison = Comparison::of(self.accepted_books(), &IgnoredFields::default());
        let whole = now.after(LIST_DEADLINE);
        Transition::idle(Self {
            list: List::Reading(comparison),
            ..self
        })
        .send(&Request::GetBookCount)
        .enter(Phase::AwaitingBookCount {
            deadline: now.after(REPLY_DEADLINE),
            whole,
        })
    }

    /// The reader's own parting `NOOP` is no part of its list.
    pub(super) fn list_frame(self, now: Millis, frame: &Frame) -> Transition {
        if opcode_of(frame) == Ok(Opcode::Noop.into()) {
            return Transition::idle(self).push(Output::Trace(ProtocolTrace::ClientNoop));
        }
        match self.phase {
            Phase::AwaitingBookCount { whole, .. } => self.count(now, whole, frame),
            Phase::ReadingList { whole, left, .. } => self.entry(now, whole, left, frame),
            Phase::Closing {
                owed: Owed::RestOfList,
                ..
            } if is_empty_ok(frame) => self.eject_before_books(now),
            Phase::Closing { .. }
            | Phase::AwaitingInitializationInfo { .. }
            | Phase::AwaitingDeviceInformation { .. }
            | Phase::Confirming { .. }
            | Phase::Draining { .. }
            | Phase::AwaitingSendOk { .. }
            | Phase::Streaming
            | Phase::AwaitingFreeSpace { .. }
            | Phase::AwaitingEjectReply { .. }
            | Phase::Ended => Transition::idle(self),
        }
    }

    fn count(self, now: Millis, whole: Millis, frame: &Frame) -> Transition {
        let Decoded { message, ignored } = listed(decode_book_count(frame));
        let named = self.naming(&ignored);
        match message {
            Some(BookCountReply { count: 0 }) => named.compared(now),
            Some(BookCountReply { count }) => match u32::try_from(count) {
                Ok(left) if left <= MAX_LISTED => named.read_on(now, whole, left),
                Ok(_) | Err(_) => named.give_up(now, ListFault::TooLong),
            },
            None => named.give_up(now, ListFault::Broken),
        }
    }

    fn entry(self, now: Millis, whole: Millis, left: u32, frame: &Frame) -> Transition {
        let Decoded { message, ignored } = listed(decode_listed_book(frame));
        let named = self.naming(&ignored);
        match message {
            Some(book) => {
                let read = named.reading(|comparison| comparison.with(&book));
                match left.saturating_sub(1) {
                    0 => read.compared(now),
                    left => read.read_on(now, whole, left),
                }
            }
            None => named.give_up(now, ListFault::Broken),
        }
    }

    fn read_on(self, now: Millis, whole: Millis, left: u32) -> Transition {
        Transition::idle(self).enter(Phase::ReadingList {
            deadline: now.after(REPLY_DEADLINE).min(whole),
            whole,
            left,
        })
    }

    fn naming(self, unknown: &IgnoredFields) -> Self {
        self.reading(|comparison| comparison.naming(unknown))
    }

    fn reading(self, step: impl FnOnce(Comparison) -> Comparison) -> Self {
        Self {
            list: match self.list {
                List::Reading(comparison) => List::Reading(step(comparison)),
                list @ (List::NotAsked | List::Compared(_) | List::GivenUp) => list,
            },
            ..self
        }
    }

    fn compared(self, now: Millis) -> Transition {
        let List::Reading(comparison) = &self.list else {
            return self.next_book(now);
        };
        let on_reader = comparison.on_reader();
        let read = ProtocolTrace::ListRead {
            listed: comparison.listed(),
            unnamed: comparison.unnamed(),
            same: on_reader.same.len(),
            different: on_reader.different.len(),
            unknown: comparison.unknown().clone(),
        };
        Transition::idle(Self {
            list: List::Compared(on_reader.clone()),
            left_out: Some(LeftOut::DifferentOnReader),
            ..self
        })
        .push(Output::Trace(read))
        .push(Output::OnReader(on_reader))
        .and(|session| session.next_book(now))
    }

    pub(super) fn give_up(self, now: Millis, fault: ListFault) -> Transition {
        let unknown = match &self.list {
            List::Reading(comparison) => comparison.unknown().clone(),
            List::NotAsked | List::Compared(_) | List::GivenUp => IgnoredFields::default(),
        };
        Transition::idle(Self {
            list: List::GivenUp,
            left_out: Some(LeftOut::ListUnread(fault)),
            ..self
        })
        .push(Output::Trace(ProtocolTrace::ListGivenUp { fault, unknown }))
        .and(Self::pass_over_books)
        .and(|session| session.close(now, Ending::AllLeftOut))
    }

    /// What is left of the list still arrives: the reply to a keepalive marks its end.
    pub(super) fn close_past_the_list(self, now: Millis) -> Transition {
        Transition::idle(self)
            .send(&Request::Keepalive)
            .enter(Phase::Closing {
                deadline: now.after(REPLY_DEADLINE),
                owed: Owed::RestOfList,
            })
    }

    pub(super) fn left_out(&self, index: usize) -> Option<LeftOut> {
        self.left_out.filter(|why| match (why, &self.list) {
            (LeftOut::DifferentOnReader, List::Compared(on_reader)) => on_reader
                .different
                .binary_search(&BookIndex::of(index))
                .is_ok(),
            (LeftOut::DifferentOnReader, _) => false,
            (LeftOut::ListUnread(_), _) => true,
        })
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
