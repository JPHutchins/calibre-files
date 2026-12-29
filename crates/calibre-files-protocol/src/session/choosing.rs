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
                .compared(now, &comparison, keepalive),
                List::GivenUp(fault) => self.unread(now, fault, keepalive),
                List::NotRead | List::Reading(_) | List::Different(_) | List::Overruled => {
                    self.go_on(now, keepalive)
                }
            },
            _ => Transition::idle(self),
        }
    }
}
