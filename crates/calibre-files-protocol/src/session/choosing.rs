// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::list::List;
use super::machine::{About, Ending, Keepalive, Phase, Session, Transition};
use super::{Books, Confirmation, InputKind, Millis, Plan};

impl Session {
    pub(super) fn wait_for_the_books(self, keepalive: Keepalive) -> Transition {
        self.ask(About::Books, keepalive)
    }

    /// Ignored once the session closes: they came too late.
    pub(super) fn handed_over(self, now: Millis, books: &Books) -> Transition {
        match (&self.plan.books, self.ending) {
            (Some(_), _) => self.out_of_order(InputKind::Books),
            (None, Ending::Declined(_) | Ending::Cancelled | Ending::AllLeftOut) => {
                Transition::idle(self)
            }
            (None, Ending::Completed) => Self {
                plan: Plan {
                    books: Some(books.clone()),
                    ..self.plan
                },
                ..self
            }
            .chosen(now),
        }
    }

    /// A stop asked for since the books were chosen still ejects.
    pub(super) fn through_the_books(self, now: Millis) -> Transition {
        use super::AfterBooks;

        match (self.plan.after, self.ending) {
            (AfterBooks::GoOn, Ending::Completed) => self
                .without_its_books()
                .and(|session| session.list_or_books(now)),
            (AfterBooks::Eject, _)
            | (AfterBooks::GoOn, Ending::Declined(_) | Ending::Cancelled | Ending::AllLeftOut) => {
                self.eject(now)
            }
        }
    }

    /// As it was before they were chosen, but for what the reader now has.
    pub(super) fn without_its_books(self) -> Transition {
        use super::list::Verdict;
        use super::{Fate, Output};
        use crate::ProtocolTrace;

        let outcomes = self.outcomes();
        let delivered = self
            .plan
            .books
            .iter()
            .flat_map(Books::as_slice)
            .zip(&self.fates)
            .filter(|(_, fate)| **fate == Fate::Delivered)
            .map(|(book, _)| book);
        let trace = ProtocolTrace::BooksDone {
            delivered: delivered.clone().count(),
            of: outcomes.len(),
        };
        let known = match self.list {
            List::GivenUp(fault) => Some(Output::ListUnread(fault)),
            List::Read(_) => Some(Output::ListRead),
            List::NotRead | List::Reading(_) => None,
        };
        Transition::idle(Self {
            delivered: self.delivered.with(delivered),
            plan: Plan {
                books: None,
                ..self.plan
            },
            fates: Box::new([]),
            verdict: Verdict::Open,
            ..self
        })
        .push(Output::Trace(trace))
        .push(Output::BooksDone { outcomes })
        .extend(known)
    }

    fn chosen(self, now: Millis) -> Transition {
        match (self.phase, self.plan.confirmation) {
            (
                Phase::Asking {
                    about: About::Reader { .. },
                    keepalive,
                    ..
                },
                Confirmation::Ask { timeout },
            ) => self.ask(
                About::Reader {
                    until: Some(now.after(timeout)),
                },
                keepalive,
            ),
            (
                Phase::Asking {
                    about: About::Books,
                    keepalive,
                    ..
                },
                _,
            ) => match self.list {
                List::Read(comparison) => Self {
                    list: List::NotRead,
                    ..self
                }
                .compared(now, comparison, keepalive),
                List::GivenUp(fault) => self.unread(now, fault, keepalive),
                List::NotRead | List::Reading(_) => self.go_on(now, keepalive),
            },
            _ => Transition::idle(self),
        }
    }
}
