// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod arriving;
mod choosing;
mod end;
mod notices;
mod question;
mod result;
mod stop;

use calibre_files_core::{BookFile, BookIndex, Event, EventKind, SessionId, StartSendError};

use crate::boundary::{Action, Begin, Input, Output, Timer, Unstarted};
use crate::pick::{Named, Picker, Place};
use crate::view::{Book, BookState, Choosing, Confirming, Listening, Reader, ReadersList, View};

use arriving::Arriving;
use result::Aside;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    view: View,
    /// `None` while the list is on the screen, and for a run that ends with its send.
    aside: Option<Aside>,
    session: Session,
    /// The session waits, or waited, for books to be chosen.
    listens_early: bool,
    stops: u8,
    stage: Stage,
    arriving: Arriving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Session {
    None,
    /// Begun, and not heard of yet.
    Awaited,
    Known(SessionId),
}

impl Session {
    const fn known(self) -> Option<SessionId> {
        match self {
            Self::Known(session) => Some(session),
            Self::None | Self::Awaited => None,
        }
    }
}

/// A session that couldn't start ends twice, with `SessionEnded` and with `StartSend`'s error, in
/// either order; the end is reported once both have arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stage {
    Choosing {
        rising: bool,
        sought: Option<BookFile>,
    },
    Checking,
    /// Checked before the session was heard of.
    Ready,
    Running,
    /// A reader that connects here is asked about once the list is back.
    Result {
        asks: bool,
    },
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
                choosing: None,
                listening: None,
                reader: Reader::Unheard,
                books: books.into_iter().map(Book::waiting).collect(),
                confirmation: Confirming::NotAsked,
                replacement: Confirming::NotAsked,
            },
            aside: None,
            session: Session::None,
            listens_early: false,
            stops: 0,
            stage: Stage::Checking,
            arriving: Arriving::None,
        }
    }

    /// A reader can connect while the books are being chosen, from the folder at `start` on.
    #[must_use]
    pub fn choosing(start: Place) -> (Self, Vec<Output>) {
        let Picker {
            view,
            rising,
            sought,
        } = Picker::open(start.clone()).0;
        let nothing_chosen = Self::new(Box::new([]));
        (
            Self {
                view: View {
                    choosing: Some(Choosing::unmarked(view)),
                    ..nothing_chosen.view
                },
                session: Session::Awaited,
                listens_early: true,
                stage: Stage::Choosing { rising, sought },
                ..nothing_chosen
            },
            vec![Output::Read(start), Output::Begin(Begin::Listening)],
        )
    }

    /// The result of sending `books` leads to the list, too.
    #[must_use]
    pub fn going_on(books: Box<[BookFile]>, Named { folder, files }: Named) -> (Self, Vec<Output>) {
        use crate::pick::{Picking, koreader_takes};

        let check = Output::Check(books.clone());
        (
            Self {
                aside: Some(Aside {
                    choosing: Choosing::unmarked(Picking {
                        ticked: files
                            .iter()
                            .filter(|file| koreader_takes(&file.0))
                            .cloned()
                            .collect(),
                        ..Picker::open(folder).0.view
                    }),
                    sent: files,
                }),
                ..Self::new(books)
            },
            vec![check],
        )
    }

    #[must_use]
    pub fn view(&self) -> &View {
        &self.view
    }

    #[must_use]
    pub fn step(self, input: Input) -> (Self, Vec<Output>) {
        let (model, outputs) = self.stepped(input);
        let (model, arrived) = model.arrived();
        (model, outputs.into_iter().chain(arrived).collect())
    }

    fn stepped(self, input: Input) -> (Self, Vec<Output>) {
        match input {
            Input::Handed(books) => self.handed(books),
            _ if self.stage == Stage::Over => (self, Vec::new()),
            Input::Checked => self.checked(),
            Input::Pick(input) => self.picked(input),
            Input::Event(event) => self.observed(event),
            Input::NotAdded(_) => self.not_added(),
            Input::Action(Action::Stop) => self.stopped(),
            Input::Action(Action::Back) => self.back(),
            Input::Action(Action::Answer(answer)) => match self.view.asking().cloned() {
                Some(question) => self.answered(&question, answer),
                None => (self, Vec::new()),
            },
            Input::Due(Timer::FirewallHint)
                if matches!(self.stage, Stage::Choosing { .. } | Stage::Result { .. }) =>
            {
                (self, Vec::new())
            }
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
            Input::Unstarted(Unstarted::Refused(error)) => {
                self.without_session().over(end::refused(error))
            }
            Input::Unstarted(Unstarted::Invalid(inputs)) => self
                .without_the_missing(&inputs)
                .unsendable(end::invalid(&inputs)),
            Input::Unstarted(Unstarted::NotTaken(error)) => self.not_taken(error),
        }
    }

    /// Stops asked for before the session was known are asked for as soon as it is.
    fn observed(self, event: Event) -> (Self, Vec<Output>) {
        let queued: Vec<Output> = match self.session {
            Session::None | Session::Awaited => (0..self.stops)
                .map(|earlier| stop::request(event.session, earlier))
                .collect(),
            Session::Known(_) => Vec::new(),
        };
        let notices = self.notices(&event.kind);
        let known = Self {
            session: Session::Known(event.session),
            ..self
        };
        let (ready, sent) = if known.stage == Stage::Ready && known.stops == 0 {
            known.sent_over(event.session)
        } else {
            (known, Vec::new())
        };
        let (model, reaction) = ready.noted(&event.kind).reaction(&event.kind);
        let outputs = queued
            .into_iter()
            .chain(sent)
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
            EventKind::DeviceDiscovered { from, .. } => self.seen(|view| View {
                reader: match view.reader {
                    Reader::Unheard | Reader::Heard { .. } => Reader::Heard { from: *from },
                    known @ (Reader::Connected { .. }
                    | Reader::Gone { .. }
                    | Reader::Failed { .. }) => known,
                },
                ..view
            }),
            EventKind::AttemptEnded { from, reason } => self.seen(|view| View {
                reader: match view.reader {
                    Reader::Unheard
                    | Reader::Heard { .. }
                    | Reader::Gone { .. }
                    | Reader::Failed { .. } => Reader::Failed {
                        from: *from,
                        reason: reason.clone(),
                    },
                    connected @ Reader::Connected { .. } => connected,
                },
                ..view
            }),
            EventKind::ReaderGone { from, why } => self.gone(*from, why),
            EventKind::ListRead => self.heard_of_the_list(ReadersList::Read),
            EventKind::ListUnread { fault } => self.heard_of_the_list(ReadersList::Unread(*fault)),
            EventKind::BooksMarked { marks } => self.marked(marks),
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
            EventKind::SessionEnded { report } | EventKind::SendEnded { report } => {
                self.seen(|view| View {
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
                })
            }
            EventKind::BooksCompared { same, different } => self.compared(same, different),
            EventKind::ReplacementSettled { answer } => self.settled(*answer),
            EventKind::SessionCreated { .. }
            | EventKind::BooksAdded { .. }
            | EventKind::ConfirmationRequested { .. }
            | EventKind::ReplacementRequested { .. } => self,
        }
    }

    fn reaction(self, kind: &EventKind) -> (Self, Vec<Output>) {
        match kind {
            EventKind::Listening { .. } if self.view.choosing.is_none() => {
                (self, vec![Output::Start(Timer::FirewallHint)])
            }
            EventKind::BooksAdded { books } => self.added(books),
            EventKind::ListRead => {
                let marking = self.marking();
                (self, marking.into_iter().collect())
            }
            EventKind::ConfirmationRequested { .. }
                if self.view.confirmation == Confirming::NotAsked =>
            {
                self.asked_about_the_reader()
            }
            EventKind::ReplacementRequested { question, .. }
                if self.asks_about_the_readers_books() =>
            {
                let question = self.replacement(*question);
                self.asked(question)
            }
            EventKind::SessionEnded { report } => self.ended(report.clone()),
            EventKind::SendEnded { report } => self.sent(report.clone()),
            EventKind::SessionCreated { .. }
            | EventKind::Listening { .. }
            | EventKind::DeviceDiscovered { .. }
            | EventKind::DeviceConnected { .. }
            | EventKind::AttemptEnded { .. }
            | EventKind::ConfirmationRequested { .. }
            | EventKind::ReaderGone { .. }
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
