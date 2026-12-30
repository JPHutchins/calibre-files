// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::{
    BookIndex, BookLength, DeviceIdentity, Output, ProtocolTrace, SessionEnd,
};

use super::{Asked, Connection};
use crate::drive::{Fixed, Loop};
use crate::event::EventKind;
use crate::hooks::Hooks;

pub(super) struct Applied {
    pub(super) connection: Connection,
    pub(super) state: Loop,
    pub(super) wire: Vec<u8>,
    pub(super) stream: Option<(BookIndex, BookLength)>,
    pub(super) end: Option<SessionEnd>,
}

impl Applied {
    pub(super) fn with<H: Hooks>(self, fixed: &Fixed<'_, H>, output: &Output) -> Self {
        use super::ended::settles_the_books;
        use crate::api::BookOutcome;
        use crate::trace::Trace;

        match output {
            Output::Send(frame) => Self {
                wire: self.wire.into_iter().chain(frame.wire()).collect(),
                ..self
            },
            Output::Stream { book, length } => Self {
                stream: Some((*book, *length)),
                ..self
            },
            Output::Timer(at) => Self {
                connection: Connection {
                    timer: Some(*at),
                    ..self.connection
                },
                ..self
            },
            Output::Device(identity) => self.identified(fixed, identity),
            Output::AwaitingConfirmation { until } => {
                fixed.emit(EventKind::ConfirmationRequested {
                    remaining: until.map(|until| fixed.remaining(until)),
                });
                Self {
                    connection: Connection {
                        confirming: Some(Asked { until: *until }),
                        ..self.connection
                    },
                    ..self
                }
            }
            Output::OnReader(on_reader) => {
                let by_user = |books: &[BookIndex]| {
                    books.iter().map(|&book| fixed.user_index(book)).collect()
                };
                fixed.emit(EventKind::BooksCompared {
                    same: by_user(&on_reader.same),
                    different: by_user(&on_reader.different),
                });
                self
            }
            Output::AwaitingReplacement { question, until } => {
                fixed.emit(EventKind::ReplacementRequested {
                    question: *question,
                    remaining: fixed.remaining(*until),
                });
                Self {
                    connection: Connection {
                        asking: Some((*question, *until)),
                        ..self.connection
                    },
                    ..self
                }
            }
            Output::ReplacementSettled(answer) => {
                fixed.emit(EventKind::ReplacementSettled { answer: *answer });
                Self {
                    connection: self.connection.settled(),
                    ..self
                }
            }
            Output::Outcome(outcome) if settles_the_books(&self.connection) => {
                fixed.emit(EventKind::BookFinished {
                    index: fixed.user_index(outcome.book),
                    outcome: BookOutcome::Sent(outcome.fate.clone()),
                });
                self
            }
            Output::ListRead => self.list_read(fixed),
            Output::ListUnread(fault) => {
                fixed.emit(EventKind::ListUnread { fault: *fault });
                self
            }
            Output::Outcome(_) => self,
            Output::BooksDone { outcomes } => self.through_the_books(fixed, outcomes),
            Output::Trace(trace) => {
                fixed.core.trace(&Trace::Protocol(trace.clone()));
                Self {
                    connection: Connection {
                        stale: self.connection.stale
                            || *trace == ProtocolTrace::StaleReplyDiscarded,
                        heard: self.connection.heard.after(trace),
                        ..self.connection
                    },
                    ..self
                }
            }
            Output::End(end) => Self {
                end: Some(end.clone()),
                ..self
            },
        }
    }

    fn through_the_books<H: Hooks>(
        self,
        fixed: &Fixed<'_, H>,
        outcomes: &[calibre_files_protocol::BookOutcome],
    ) -> Self {
        use crate::api::ReportReason;
        use crate::drive::sent;

        Self {
            state: sent::ended(fixed, self.state, ReportReason::Completed, outcomes.into()),
            ..self
        }
    }

    fn list_read<H: Hooks>(self, fixed: &Fixed<'_, H>) -> Self {
        fixed.emit(EventKind::ListRead);
        Self {
            connection: Connection {
                has_list: true,
                ..self.connection
            },
            ..self
        }
    }

    fn identified<H: Hooks>(self, fixed: &Fixed<'_, H>, identity: &DeviceIdentity) -> Self {
        fixed.emit(EventKind::DeviceConnected {
            from: self.connection.from,
            identity: identity.clone(),
        });
        Self {
            state: Loop {
                device: Some((self.connection.from, identity.clone())),
                ..self.state
            },
            connection: Connection {
                identified: true,
                ..self.connection
            },
            ..self
        }
    }
}
