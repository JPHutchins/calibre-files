// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod end;
mod stop;

use core::net::Ipv4Addr;

use calibre_files_core::{
    BookFile, BookIndex, ConfirmDevice, DeviceText, DiscoveryStatus, Event, EventKind, SessionId,
    StartSendError,
};

use crate::boundary::{Action, Answer, CoreRequest, Input, Output, Question, Timer, Unstarted};
use crate::notice::{Notice, Numbered};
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
        Self {
            view: View {
                listening: None,
                reader: Reader::Unheard,
                books: books
                    .into_iter()
                    .map(|file| Book {
                        file,
                        state: BookState::Waiting,
                    })
                    .collect(),
                confirmation: Confirming::NotAsked,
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
            Input::Action(Action::Answer(answer)) => match self.view.confirmation {
                Confirming::Asking(_) => self.answered(answer),
                Confirming::NotAsked | Confirming::Answered(_) => (self, Vec::new()),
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

    fn answered(self, answer: Answer) -> (Self, Vec<Output>) {
        let confirm = self.session.map(|session| {
            Output::Request(CoreRequest::Confirm(ConfirmDevice {
                session,
                accept: answer == Answer::Yes,
            }))
        });
        (
            self.seen(|view| View {
                confirmation: Confirming::Answered(answer),
                ..view
            }),
            confirm.into_iter().collect(),
        )
    }

    fn hint(&self) -> Option<Output> {
        self.view
            .listening
            .as_ref()
            .filter(|_| self.view.reader == Reader::Unheard)
            .map(|listening| {
                Output::Notice(Notice::FirewallHint {
                    tcp: listening.port,
                    discovery: match listening.discovery {
                        DiscoveryStatus::Answering { port } => Some(port),
                        DiscoveryStatus::Unavailable | DiscoveryStatus::Off => None,
                    },
                })
            })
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

    fn notices(&self, kind: &EventKind) -> Vec<Notice> {
        match kind {
            EventKind::Listening {
                port,
                addresses,
                discovery,
            } => vec![
                Notice::Listening {
                    port: *port,
                    addresses: addresses.clone(),
                },
                Notice::Discovery {
                    port: *port,
                    status: *discovery,
                },
            ],
            EventKind::DeviceDiscovered {
                from,
                answered: true,
            } => vec![Notice::ReaderFound { from: *from }],
            EventKind::DeviceDiscovered {
                from,
                answered: false,
            } => vec![Notice::ReaderIgnored { from: *from }],
            EventKind::DeviceConnected { from, identity } => vec![Notice::Connected {
                from: *from,
                identity: identity.clone(),
            }],
            EventKind::AttemptEnded { from, reason } => vec![Notice::AttemptEnded {
                from: *from,
                reason: reason.clone(),
            }],
            EventKind::SessionCreated { .. }
            | EventKind::ConfirmationRequested { .. }
            | EventKind::SessionEnded { .. } => Vec::new(),
            EventKind::BookStarted { index, length, .. } => vec![Notice::Sending {
                book: self.numbered(*index),
                length: *length,
            }],
            EventKind::Progress {
                index,
                sent,
                length,
            } => vec![Notice::Progress {
                book: self.numbered(*index),
                sent: *sent,
                length: *length,
            }],
            EventKind::BookFinished { index, outcome } => vec![Notice::Finished {
                book: self.numbered(*index),
                outcome: outcome.clone(),
            }],
        }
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
            EventKind::SessionCreated { .. } | EventKind::ConfirmationRequested { .. } => self,
        }
    }

    fn reaction(self, kind: &EventKind) -> (Self, Vec<Output>) {
        match kind {
            EventKind::Listening { .. } => (self, vec![Output::Start(Timer::FirewallHint)]),
            EventKind::ConfirmationRequested { .. }
                if self.view.confirmation == Confirming::NotAsked =>
            {
                let question = self.question();
                let asking = Confirming::Asking(question.clone());
                (
                    self.seen(|view| View {
                        confirmation: asking,
                        ..view
                    }),
                    vec![Output::Ask(question)],
                )
            }
            EventKind::SessionEnded { report } => self.ended(report.clone()),
            EventKind::SessionCreated { .. }
            | EventKind::DeviceDiscovered { .. }
            | EventKind::DeviceConnected { .. }
            | EventKind::AttemptEnded { .. }
            | EventKind::ConfirmationRequested { .. }
            | EventKind::BookStarted { .. }
            | EventKind::Progress { .. }
            | EventKind::BookFinished { .. } => (self, Vec::new()),
        }
    }

    fn question(&self) -> Question {
        let (from, device) = match &self.view.reader {
            Reader::Connected { from, identity } => (*from, identity.name.clone()),
            Reader::Unheard | Reader::Heard { .. } => {
                (Ipv4Addr::UNSPECIFIED, DeviceText::default())
            }
        };
        Question {
            books: self.view.books.len(),
            device,
            from,
        }
    }

    fn numbered(&self, index: BookIndex) -> Numbered {
        Numbered {
            index,
            of: self.view.books.len(),
            file: usize::try_from(index.0)
                .ok()
                .and_then(|place| self.view.books.get(place))
                .map(|book| book.file.clone()),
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

    fn over(self, outputs: Vec<Output>) -> (Self, Vec<Output>) {
        use calibre_files_core::{BookOutcome, Fate};

        let ended = self.seen(|view| View {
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
            ..view
        });
        (
            Self {
                stage: Stage::Over,
                ..ended
            },
            outputs,
        )
    }
}

#[cfg(test)]
mod tests;
