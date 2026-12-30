// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::Ipv4Addr;

use calibre_files_core::{BookFile, Departure, Mark, SessionId, SessionReport};

use super::{Model, Session, Stage};
use crate::boundary::{Begin, CoreRequest, Ending, Output, Timer};
use crate::pick::{Entry, PickAction, PickInput, PickOutput, Picker};
use crate::view::{Choosing, Confirming, Halted, Reader, ReadersList, Run, View};

type Step = (Model, Vec<Output>);

impl Model {
    /// While a question is open, or the reader is let go, the list takes no action but quitting.
    pub(super) fn picked(self, input: PickInput) -> Step {
        let (Stage::Choosing { rising }, Some(choosing)) = (&self.stage, &self.view.choosing)
        else {
            return (self, Vec::new());
        };
        let rising = *rising;
        let fresh = matches!(
            &input,
            PickInput::Read { place, result: Ok(_) } if choosing.picking.is_reading(place)
        );
        match input {
            PickInput::Action(PickAction::Quit) => self.quit(),
            PickInput::Action(_) if self.stops > 0 || self.view.asking().is_some() => {
                (self, Vec::new())
            }
            input @ (PickInput::Action(_) | PickInput::Read { .. }) => {
                self.listed(input, rising, fresh)
            }
        }
    }

    fn listed(self, input: PickInput, rising: bool, fresh: bool) -> Step {
        let Some(choosing) = self.view.choosing else {
            return (self, Vec::new());
        };
        let (Picker { view, rising }, output) = Picker {
            view: choosing.picking,
            rising,
        }
        .step(input);
        let model = Self {
            view: View {
                choosing: Some(Choosing {
                    picking: view,
                    marks: if fresh {
                        Box::default()
                    } else {
                        choosing.marks
                    },
                    ..choosing
                }),
                ..self.view
            },
            stage: Stage::Choosing { rising },
            ..self
        };
        match output {
            Some(PickOutput::Read(place)) => (model, vec![Output::Read(place)]),
            Some(PickOutput::Chosen(books)) => model.chose(books),
            Some(PickOutput::Quit) => model.quit(),
            None if fresh => {
                let marking = model.marking();
                (model, marking.into_iter().collect())
            }
            None => (model, Vec::new()),
        }
    }

    fn chose(self, books: Box<[BookFile]>) -> Step {
        use crate::view::Book;

        let hint = self
            .view
            .listening
            .is_some()
            .then_some(Output::Start(Timer::FirewallHint));
        let outputs = [Output::Check(books.clone())]
            .into_iter()
            .chain(hint)
            .collect();
        (
            Self {
                stage: Stage::Checking,
                ..self.seen(|view| View {
                    choosing: None,
                    books: books.into_iter().map(Book::waiting).collect(),
                    ..view
                })
            },
            outputs,
        )
    }

    /// Without a reader to let go, or the second time, at once.
    pub(super) fn quit(self) -> Step {
        let request = self
            .session
            .known()
            .map(|session| super::stop::request(session, self.stops));
        if self.stops == 0 && matches!(self.view.reader, Reader::Connected { .. }) {
            (
                self.counted().seen(|view| View {
                    run: Run::Stopped,
                    confirmation: Confirming::Unanswered,
                    ..view
                }),
                request.into_iter().collect(),
            )
        } else {
            self.counted().over(
                request
                    .into_iter()
                    .chain([Output::Ended(NOTHING_CHOSEN)])
                    .collect(),
            )
        }
    }

    /// The books in the list that a reader's own list is there to be compared with, in place of
    /// those of the last folder.
    pub(super) fn marking(&self) -> Option<Output> {
        let choosing = self.view.choosing.as_ref()?;
        (self.stops == 0 && choosing.list == ReadersList::Read)
            .then(|| self.session.known())
            .flatten()
            .map(|session| {
                Output::Request(CoreRequest::Mark(calibre_files_core::MarkBooks {
                    session,
                    books: files(choosing).cloned().collect(),
                }))
            })
    }

    pub(super) fn heard_of_the_list(self, list: ReadersList) -> Self {
        self.seen(|view| View {
            choosing: view.choosing.map(|choosing| Choosing { list, ..choosing }),
            ..view
        })
    }

    pub(super) fn marked(self, marks: &[Mark]) -> Self {
        use std::collections::HashSet;

        self.seen(|view| View {
            choosing: view.choosing.map(|choosing| {
                let shown: HashSet<&str> = files(&choosing).map(|file| &*file.0).collect();
                let new: Vec<Mark> = marks
                    .iter()
                    .filter(|mark| shown.contains(&*mark.file.0))
                    .cloned()
                    .collect();
                Choosing {
                    marks: choosing.marks.into_iter().chain(new).collect(),
                    ..choosing
                }
            }),
            ..view
        })
    }

    pub(super) fn gone(self, from: Ipv4Addr, why: &Departure) -> Self {
        let reader = match &self.view.reader {
            Reader::Connected { identity, .. } => Reader::Gone {
                from,
                identity: identity.clone(),
                why: why.clone(),
            },
            unconnected @ (Reader::Unheard
            | Reader::Heard { .. }
            | Reader::Gone { .. }
            | Reader::Failed { .. }) => unconnected.clone(),
        };
        self.without_reader(reader)
    }

    /// The next reader is asked about again, and its list read.
    fn without_reader(self, reader: Reader) -> Self {
        self.seen(|view| View {
            reader,
            confirmation: Confirming::NotAsked,
            choosing: view.choosing.map(|choosing| Choosing {
                marks: Box::new([]),
                list: ReadersList::NotRead,
                ..choosing
            }),
            ..view
        })
    }

    /// The session that listened from before the books were chosen ended without them.
    pub(super) fn ended_without_books(self, report: &SessionReport) -> Step {
        let reader = if matches!(self.view.reader, Reader::Connected { .. }) {
            Reader::Unheard
        } else {
            self.view.reader.clone()
        };
        let model = Self {
            session: Session::None,
            listens_early: false,
            ..self.without_reader(reader).seen(|view| View {
                listening: None,
                ..view
            })
        };
        match (&model.stage, model.stops) {
            (Stage::Choosing { .. }, 0) => (
                model.seen(|view| View {
                    choosing: view.choosing.map(|choosing| Choosing {
                        halted: Some(halted(report)),
                        ..choosing
                    }),
                    ..view
                }),
                Vec::new(),
            ),
            (Stage::Choosing { .. }, _) => model.over(vec![Output::Ended(NOTHING_CHOSEN)]),
            (Stage::Leaving(ending), _) => {
                let ending = ending.clone();
                model.over(vec![Output::Ended(ending)])
            }
            (Stage::Checking, 0) => (model, Vec::new()),
            (Stage::Ready | Stage::Running, 0) => model.sending(),
            (
                Stage::Checking
                | Stage::Ready
                | Stage::Running
                | Stage::UnstartedEnded
                | Stage::UnstartedRefused(_)
                | Stage::Over,
                _,
            ) => {
                let books = model.view.books.len();
                model.over(super::end::stopped(books))
            }
        }
    }

    pub(super) fn checked(self) -> Step {
        match self.session {
            _ if self.stops > 0 || self.stage != Stage::Checking => (self, Vec::new()),
            Session::None => self.sending(),
            Session::Awaited => (
                Self {
                    stage: Stage::Ready,
                    ..self
                },
                Vec::new(),
            ),
            Session::Known(session) if self.listens_early => self.sent_over(session),
            Session::Known(_) => (
                Self {
                    stage: Stage::Running,
                    ..self
                },
                Vec::new(),
            ),
        }
    }

    pub(super) fn sent_over(self, session: SessionId) -> Step {
        let books = self.files();
        (
            Self {
                stage: Stage::Running,
                ..self
            },
            vec![Output::Request(CoreRequest::Send(
                calibre_files_core::SendChosen { session, books },
            ))],
        )
    }

    fn sending(self) -> Step {
        let books = self.files();
        (
            Self {
                stage: Stage::Running,
                session: Session::Awaited,
                ..self
            },
            vec![Output::Begin(Begin::Sending(books))],
        )
    }

    /// Lets go of the reader that is there, which `ending` then waits for. A stop has done so
    /// already, and is then what ends the run.
    pub(super) fn leaving(self, notices: Vec<Output>, ending: Ending) -> Step {
        match self.session {
            Session::Known(session) if self.stops == 0 => (
                Self {
                    stage: Stage::Leaving(ending),
                    ..self
                },
                notices
                    .into_iter()
                    .chain([super::stop::request(session, 0)])
                    .collect(),
            ),
            Session::Known(_) => (self, Vec::new()),
            Session::Awaited | Session::None => {
                self.over(notices.into_iter().chain([Output::Ended(ending)]).collect())
            }
        }
    }

    fn files(&self) -> Box<[BookFile]> {
        self.view
            .books
            .iter()
            .map(|book| book.file.clone())
            .collect()
    }
}

const NOTHING_CHOSEN: Ending = Ending::Stopped { books: 0 };

fn files(choosing: &Choosing) -> impl Iterator<Item = &BookFile> {
    choosing
        .picking
        .rows
        .iter()
        .filter_map(|entry| match entry {
            Entry::Book { file, .. } => Some(file),
            Entry::Folder(_) => None,
        })
}

/// Only the first three can end a session that has no books and wasn't stopped.
fn halted(report: &SessionReport) -> Halted {
    use calibre_files_core::{IoKind, ReportReason};

    match &report.reason {
        ReportReason::NotStarted(failure) => Halted::NotStarted(failure.clone()),
        ReportReason::AttemptsExhausted => Halted::GaveUp {
            attempts: report.attempts,
        },
        ReportReason::Listener(kind) => Halted::ListenerFailed(*kind),
        ReportReason::Completed
        | ReportReason::NoDevice
        | ReportReason::Declined(_)
        | ReportReason::Cancelled
        | ReportReason::Aborted
        | ReportReason::Failed(_)
        | ReportReason::WriteTimedOut
        | ReportReason::NothingToSend => Halted::ListenerFailed(IoKind::Other),
    }
}
