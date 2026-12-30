// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{
    BookOutcome, DeclineReason, Fate, InvalidInputs, ReportReason, SendChosenError, SessionReport,
    StartSendError,
};

use super::{Model, Session, Stage};
use crate::boundary::{Ending, Output};
use crate::notice::{EndReason, Notice};
use crate::view::{Confirming, Delivered, delivered};

impl Model {
    pub(super) fn ended(self, report: SessionReport) -> (Self, Vec<Output>) {
        if self.listens_early && report.books.is_empty() {
            return self.ended_without_books(&report);
        }
        self.without_session().reported(report)
    }

    fn reported(self, report: SessionReport) -> (Self, Vec<Output>) {
        match (&report.reason, &self.stage) {
            (ReportReason::NotStarted(_), Stage::UnstartedRefused(error)) => {
                let outputs = refused(error.clone());
                self.over(outputs)
            }
            (
                ReportReason::NotStarted(_),
                Stage::Choosing { .. }
                | Stage::Checking
                | Stage::Ready
                | Stage::Running
                | Stage::Result { .. }
                | Stage::UnstartedEnded
                | Stage::Over,
            ) => (
                Self {
                    stage: Stage::UnstartedEnded,
                    ..self
                },
                Vec::new(),
            ),
            (
                ReportReason::Completed
                | ReportReason::NoDevice
                | ReportReason::AttemptsExhausted
                | ReportReason::Declined(_)
                | ReportReason::Cancelled
                | ReportReason::Aborted
                | ReportReason::Failed(_)
                | ReportReason::WriteTimedOut
                | ReportReason::Listener(_)
                | ReportReason::NothingToSend,
                Stage::Choosing { .. }
                | Stage::Checking
                | Stage::Ready
                | Stage::Running
                | Stage::Result { .. }
                | Stage::UnstartedEnded
                | Stage::UnstartedRefused(_)
                | Stage::Over,
            ) => self.over(summary(report)),
        }
    }

    /// The session waits for more books, and the reader with it.
    pub(super) fn sent(self, report: SessionReport) -> (Self, Vec<Output>) {
        let (model, outputs) = Self {
            listens_early: true,
            ..self
        }
        .over(summary(report));
        let marking = model.marking();
        (model, outputs.into_iter().chain(marking).collect())
    }

    /// A session that is gone tells it with `SessionEnded`.
    pub(super) fn not_taken(self, error: SendChosenError) -> (Self, Vec<Output>) {
        let refused = match error {
            SendChosenError::UnknownSession | SendChosenError::AlreadyChosen => {
                return (self, Vec::new());
            }
            SendChosenError::NoBooks => StartSendError::NoBooks,
            SendChosenError::TooManyBooks { most } => StartSendError::TooManyBooks { most },
        };
        self.unsendable(self::refused(refused))
    }

    /// A stop lets go of the reader, and is then what ends the run.
    pub(super) fn unsendable(self, outputs: Vec<Output>) -> (Self, Vec<Output>) {
        match self.session {
            Session::Known(_) if self.stops > 0 => (self, Vec::new()),
            Session::Known(_) | Session::Awaited | Session::None => self.over(outputs),
        }
    }

    pub(super) fn without_session(self) -> Self {
        use crate::view::View;

        Self {
            session: Session::None,
            listens_early: false,
            ..self.seen(|view| View {
                listening: None,
                ..view
            })
        }
    }

    pub(super) fn over(self, outputs: Vec<Output>) -> (Self, Vec<Output>) {
        use crate::view::{Book, BookState, Run, View};

        let leads_back = self.stops == 0 && self.aside.is_some();
        let asks = matches!(self.view.confirmation, Confirming::Asking(_));
        let run = if self.stops == 0 {
            Run::Ended
        } else {
            Run::Stopped
        };
        let ended = self.seen(|view| View {
            run,
            listening: view.listening.filter(|_| leads_back),
            books: view
                .books
                .into_iter()
                .map(|book| match book.state {
                    BookState::Finished { .. } => book,
                    BookState::Waiting | BookState::Sending { .. } => Book {
                        state: book.state.finished(BookOutcome::Sent(Fate::NotSent)),
                        ..book
                    },
                })
                .collect(),
            confirmation: closed(view.confirmation),
            replacement: closed(view.replacement),
            ..view
        });
        if leads_back {
            (
                Self {
                    stage: Stage::Result { asks },
                    ..ended
                },
                outputs
                    .into_iter()
                    .map(|output| match output {
                        Output::Ended(ending) => Output::SendOver(ending),
                        before_or_after => before_or_after,
                    })
                    .collect(),
            )
        } else {
            (
                Self {
                    stage: Stage::Over,
                    ..ended
                },
                outputs,
            )
        }
    }
}

fn closed(confirming: Confirming) -> Confirming {
    match confirming {
        Confirming::Asking(_) => Confirming::Unanswered,
        settled @ (Confirming::NotAsked | Confirming::Answered(_) | Confirming::Unanswered) => {
            settled
        }
    }
}

/// The end's summary precedes the warnings wherever both are shown.
fn summary(report: SessionReport) -> Vec<Output> {
    let every = Delivered::of(&report) == Delivered::Every;
    let reason = reason(&report, every).map(Notice::Ended);
    let tally = Notice::Tally {
        delivered: report.books.iter().filter(|book| delivered(book)).count(),
        of: report.books.len(),
    };
    let warnings = warnings(&report, every);
    reason
        .into_iter()
        .chain([tally])
        .map(Output::Notice)
        .chain([Output::Ended(Ending::Report(report))])
        .chain(warnings.into_iter().map(Output::Notice))
        .collect()
}

/// A connection that failed once every book was in is no reason worth giving.
fn reason(report: &SessionReport, every: bool) -> Option<EndReason> {
    match &report.reason {
        ReportReason::Completed | ReportReason::NotStarted(_) => None,
        ReportReason::Failed(_) | ReportReason::WriteTimedOut if every => None,
        ReportReason::NoDevice => Some(EndReason::NoReader),
        ReportReason::AttemptsExhausted => Some(EndReason::GaveUp {
            attempts: report.attempts,
        }),
        ReportReason::Declined(DeclineReason::User) => Some(EndReason::Declined),
        ReportReason::Declined(DeclineReason::Timeout) => Some(EndReason::Unanswered),
        ReportReason::Cancelled => Some(EndReason::Cancelled),
        ReportReason::Aborted => Some(EndReason::StoppedAtOnce),
        ReportReason::Failed(error) => Some(EndReason::Failed(error.clone())),
        ReportReason::WriteTimedOut => Some(EndReason::StoppedReceiving),
        ReportReason::Listener(kind) => Some(EndReason::ListenerFailed(*kind)),
        ReportReason::NothingToSend => Some(EndReason::NothingToSend),
    }
}

fn warnings(report: &SessionReport, every: bool) -> Vec<Notice> {
    let stopped_responding = (every
        && matches!(
            report.reason,
            ReportReason::Failed(_) | ReportReason::WriteTimedOut
        ))
    .then_some(Notice::StoppedRespondingAfterEvery);
    let partial = report
        .books
        .iter()
        .filter(|book| book.outcome == BookOutcome::Sent(Fate::PossiblyPartial))
        .map(|book| Notice::PartialBook {
            file: book.book.clone(),
        });
    stopped_responding.into_iter().chain(partial).collect()
}

pub(super) fn refused(error: StartSendError) -> Vec<Output> {
    vec![
        Output::Notice(Notice::NotStarted(error.clone())),
        Output::Ended(Ending::Refused(error)),
    ]
}

pub(super) fn stopped(books: usize) -> Vec<Output> {
    vec![
        Output::Notice(Notice::Ended(EndReason::Cancelled)),
        Output::Notice(Notice::Tally {
            delivered: 0,
            of: books,
        }),
        Output::Ended(Ending::Stopped { books }),
    ]
}

pub(super) fn invalid(inputs: &InvalidInputs) -> Vec<Output> {
    inputs
        .problems
        .iter()
        .map(|problem| Output::Notice(Notice::Problem(problem.clone())))
        .chain([Output::Ended(Ending::Invalid(inputs.clone()))])
        .collect()
}
