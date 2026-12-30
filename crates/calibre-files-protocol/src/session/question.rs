// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::machine::{About, Ending, Keepalive, Limits, Phase, Session, Transition};
use super::{LIST_DEADLINE, Millis, Output, ReplacementAnswer, ReplacementQuestion};

impl Session {
    pub(super) fn ask(self, about: About, keepalive: Keepalive) -> Transition {
        let (asked, awaiting) = match about {
            About::Reader { until } => (self.asked, Some(Output::AwaitingConfirmation { until })),
            About::Books => (self.asked, None),
            About::List { question, until } => (
                Some(question),
                Some(Output::AwaitingReplacement { question, until }),
            ),
        };
        Transition::idle(Self { asked, ..self })
            .extend(awaiting)
            .enter(Phase::Asking { about, keepalive })
    }

    pub(super) fn settle(
        self,
        now: Millis,
        question: ReplacementQuestion,
        keepalive: Keepalive,
        answer: ReplacementAnswer,
    ) -> Transition {
        use super::list::Verdict;

        Transition::idle(self)
            .push(Output::ReplacementSettled(answer))
            .and(|session| match (answer, question) {
                (ReplacementAnswer::Accepted, _) => Self {
                    verdict: Verdict::Overruled,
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
                ) => session.leave_every_book_out(now, keepalive),
            })
    }

    pub(super) fn leave_every_book_out(self, now: Millis, keepalive: Keepalive) -> Transition {
        use super::AfterBooks;

        self.pass_over_books()
            .and(|session| match session.plan.after {
                AfterBooks::Eject => session.close(now, Ending::AllLeftOut),
                AfterBooks::GoOn => session
                    .without_its_books()
                    .and(|session| session.wait_for_the_books(keepalive)),
            })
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
