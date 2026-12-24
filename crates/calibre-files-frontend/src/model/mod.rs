// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod end;
mod notices;
mod question;
mod stop;

use calibre_files_core::{BookFile, BookIndex, Event, EventKind, SessionId, StartSendError};

use crate::boundary::{Action, Input, Output, Timer, Unstarted};
use crate::view::{Book, BookState, Confirming, Listening, Reader, View};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    view: View,
    session: Option<SessionId>,
    stops: u8,
    stage: Stage,
}

/// A session that couldn't start ends twice, with `SessionEnded` and with `StartSend`'s error, in
/// either order; the end is reported once both have arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    Checking,
    Running,
    UnstartedEnded,
    UnstartedRefused(StartSendError),
    Over,
}

impl Model {
    #[must_use]
    pub fn new(books: Box<[BookFile]>) -> Self {
        use crate::view::Run;

        Self {
            view: View {
                run: Run::Underway,
                listening: None,
                reader: Reader::Unheard,
                books: books
                    .into_iter()
                    .map(|file| Book {
                        file,
                        state: BookState::Waiting,
                        on_reader: None,
                    })
                    .collect(),
                confirmation: Confirming::NotAsked,
                replacement: Confirming::NotAsked,
            },
            session: None,
            stops: 0,
            stage: Stage::Checking,
        }
    }

    #[must_use]
    pub fn view(&self) -> &View {
        &self.view
    }

    #[must_use]
    pub fn step(self, input: Input) -> (Self, Vec<Output>) {
        match input {
            _ if self.stage == Stage::Over => (self, Vec::new()),
            Input::Checked => (
                Self {
                    stage: Stage::Running,
                    ..self
                },
                Vec::new(),
            ),
            Input::Event(event) => self.observed(event),
            Input::Action(Action::Stop) => self.stopped(),
            Input::Action(Action::Answer(answer)) => match self.view.asking().cloned() {
                Some(question) => self.answered(&question, answer),
                None => (self, Vec::new()),
            },
            Input::Due(Timer::FirewallHint) => {
                let hint = self.hint();
                (self, hint.into_iter().collect())
            }
            Input::Unstarted(Unstarted::Refused(error @ StartSendError::NotStarted(_)))
                if matches!(self.stage, Stage::Checking | Stage::Running) =>
            {
                (
                    Self {
                        stage: Stage::UnstartedRefused(error),
                        ..self
                    },
                    Vec::new(),
                )
            }
            Input::Unstarted(Unstarted::Refused(error)) => self.over(end::refused(error)),
            Input::Unstarted(Unstarted::Invalid(inputs)) => self.over(end::invalid(inputs)),
        }
    }

    /// Stops asked for before the session was known are asked for as soon as it is.
    fn observed(self, event: Event) -> (Self, Vec<Output>) {
        let queued: Vec<Output> = match self.session {
            None => (0..self.stops)
                .map(|earlier| stop::request(event.session, earlier))
                .collect(),
            Some(_) => Vec::new(),
        };
        let notices = self.notices(&event.kind);
        let (model, reaction) = Self {
            session: Some(event.session),
            ..self
        }
        .noted(&event.kind)
        .reaction(&event.kind);
        let outputs = queued
            .into_iter()
            .chain([Output::Observed(event)])
            .chain(notices.into_iter().map(Output::Notice))
            .chain(reaction)
            .collect();
        (model, outputs)
    }

    fn noted(self, kind: &EventKind) -> Self {
        match kind {
            EventKind::Listening {
                port,
                addresses,
                discovery,
            } => self.seen(|view| View {
                listening: Some(Listening {
                    port: *port,
                    addresses: addresses.clone(),
                    discovery: *discovery,
                }),
                ..view
            }),
            EventKind::DeviceDiscovered { from, .. } | EventKind::AttemptEnded { from, .. } => self
                .seen(|view| View {
                    reader: match view.reader {
                        Reader::Unheard | Reader::Heard { .. } => Reader::Heard { from: *from },
                        connected @ Reader::Connected { .. } => connected,
                    },
                    ..view
                }),
            EventKind::DeviceConnected { from, identity } => self.seen(|view| View {
                reader: Reader::Connected {
                    from: *from,
                    identity: identity.clone(),
                },
                ..view
            }),
            EventKind::BookStarted { index, length, .. } => {
                self.book(*index, |_| BookState::Sending {
                    sent: 0,
                    length: *length,
                })
            }
            EventKind::Progress {
                index,
                sent,
                length,
            } => self.book(*index, |_| BookState::Sending {
                sent: *sent,
                length: *length,
            }),
            EventKind::BookFinished { index, outcome } => {
                self.book(*index, |state| state.finished(outcome.clone()))
            }
            EventKind::SessionEnded { report } => self.seen(|view| View {
                books: view
                    .books
                    .into_iter()
                    .zip(
                        report
                            .books
                            .iter()
                            .map(Some)
                            .chain(core::iter::repeat(None)),
                    )
                    .map(|(book, reported)| match reported {
                        Some(reported) => Book {
                            state: book.state.finished(reported.outcome.clone()),
                            ..book
                        },
                        None => book,
                    })
                    .collect(),
                ..view
            }),
            EventKind::BooksCompared { same, different } => self.compared(same, different),
            EventKind::ReplacementSettled { answer } => self.settled(*answer),
            EventKind::SessionCreated { .. }
            | EventKind::ConfirmationRequested { .. }
            | EventKind::ReaderGone { .. }
            | EventKind::ListRead
            | EventKind::ListUnread { .. }
            | EventKind::BooksMarked { .. }
            | EventKind::ReplacementRequested { .. } => self,
        }
    }

    fn reaction(self, kind: &EventKind) -> (Self, Vec<Output>) {
        match kind {
            EventKind::Listening { .. } => (self, vec![Output::Start(Timer::FirewallHint)]),
            EventKind::ConfirmationRequested { .. }
                if self.view.confirmation == Confirming::NotAsked =>
            {
                let question = self.confirmation();
                self.asked(question)
            }
            EventKind::ReplacementRequested { question, .. }
                if self.asks_about_the_readers_books() =>
            {
                let question = self.replacement(*question);
                self.asked(question)
            }
            EventKind::SessionEnded { report } => self.ended(report.clone()),
            EventKind::SessionCreated { .. }
            | EventKind::DeviceDiscovered { .. }
            | EventKind::DeviceConnected { .. }
            | EventKind::AttemptEnded { .. }
            | EventKind::ConfirmationRequested { .. }
            | EventKind::ReaderGone { .. }
            | EventKind::ListRead
            | EventKind::ListUnread { .. }
            | EventKind::BooksMarked { .. }
            | EventKind::BooksCompared { .. }
            | EventKind::ReplacementRequested { .. }
            | EventKind::ReplacementSettled { .. }
            | EventKind::BookStarted { .. }
            | EventKind::Progress { .. }
            | EventKind::BookFinished { .. } => (self, Vec::new()),
        }
    }

    fn book(self, index: BookIndex, next: impl Fn(&BookState) -> BookState) -> Self {
        let place = usize::try_from(index.0).ok();
        self.seen(|view| View {
            books: view
                .books
                .into_iter()
                .enumerate()
                .map(|(at, book)| {
                    if Some(at) == place {
                        Book {
                            state: next(&book.state),
                            ..book
                        }
                    } else {
                        book
                    }
                })
                .collect(),
            ..view
        })
    }

    fn seen(self, change: impl FnOnce(View) -> View) -> Self {
        Self {
            view: change(self.view),
            ..self
        }
    }
}

#[cfg(test)]
mod tests;
