// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::list::List;
use super::machine::{About, Ending, Keepalive, Limits, Phase, Session, Transition};
use super::{LIST_DEADLINE, Millis, Output, ReplacementAnswer, ReplacementQuestion};

impl Session {
    pub(super) fn ask(
        self,
        about: About,
        until: Option<Millis>,
        keepalive: Keepalive,
    ) -> Transition {
        let (asked, awaiting) = match about {
            About::Reader => (self.asked, Some(Output::AwaitingConfirmation { until })),
            About::Books => (self.asked, None),
            About::List(question) => (
                Some(question),
                until.map(|until| Output::AwaitingReplacement { question, until }),
            ),
        };
        Transition::idle(Self { asked, ..self })
            .extend(awaiting)
            .enter(Phase::Asking {
                about,
                until,
                keepalive,
            })
    }

    pub(super) fn settle(
        self,
        now: Millis,
        question: ReplacementQuestion,
        keepalive: Keepalive,
        answer: ReplacementAnswer,
    ) -> Transition {
        Transition::idle(self)
            .push(Output::ReplacementSettled(answer))
            .and(|session| match (answer, question) {
                (ReplacementAnswer::Accepted, _) => Self {
                    list: List::Overruled,
                    ..session
                }
                .go_on(now, keepalive),
                (
                    ReplacementAnswer::Declined | ReplacementAnswer::Unanswered,
                    ReplacementQuestion::Replace,
                ) => session.go_on(now, keepalive),
                (
                    ReplacementAnswer::Declined | ReplacementAnswer::Unanswered,
                    ReplacementQuestion::SendAnyway { .. },
                ) => session.leave_every_book_out(now),
            })
    }

    pub(super) fn leave_every_book_out(self, now: Millis) -> Transition {
        self.pass_over_books()
            .and(|session| session.close(now, Ending::AllLeftOut))
    }

    /// Once no reply is owed any more.
    pub(super) fn go_on(self, now: Millis, keepalive: Keepalive) -> Transition {
        match keepalive {
            Keepalive::Due(_) => self.list_or_books(now),
            Keepalive::Owed(deadline) => Transition::idle(self).enter(Phase::Draining { deadline }),
            Keepalive::BehindTheList(_) => Transition::idle(self).enter(Phase::DrainingList {
                limits: Limits::new(now, LIST_DEADLINE),
            }),
        }
    }
}
