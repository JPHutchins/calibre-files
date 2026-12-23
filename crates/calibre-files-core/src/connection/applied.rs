// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::Ipv4Addr;

use calibre_files_protocol::{BookIndex, BookLength, Output, ProtocolTrace, SessionEnd};

use super::Connection;
use crate::drive::Fixed;
use crate::event::EventKind;
use crate::hooks::Hooks;

pub(super) struct Applied {
    pub(super) connection: Connection,
    pub(super) device: Option<(Ipv4Addr, calibre_files_protocol::DeviceIdentity)>,
    pub(super) wire: Vec<u8>,
    pub(super) stream: Option<(BookIndex, BookLength)>,
    pub(super) end: Option<SessionEnd>,
}

impl Applied {
    pub(super) fn with<H: Hooks>(self, fixed: &Fixed<'_, H>, output: &Output) -> Self {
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
            Output::Device(identity) => {
                fixed.emit(EventKind::DeviceConnected {
                    from: self.connection.from,
                    identity: identity.clone(),
                });
                Self {
                    device: Some((self.connection.from, identity.clone())),
                    connection: Connection {
                        identified: true,
                        ..self.connection
                    },
                    ..self
                }
            }
            Output::AwaitingConfirmation { until } => {
                fixed.emit(EventKind::ConfirmationRequested {
                    remaining: crate::api::Milliseconds(until.0.saturating_sub(fixed.now().0)),
                });
                Self {
                    connection: Connection {
                        confirming: Some(*until),
                        ..self.connection
                    },
                    ..self
                }
            }
            Output::OnReader(_)
            | Output::AwaitingReplacement { .. }
            | Output::ReplacementSettled(_) => self,
            Output::Outcome(outcome) => {
                fixed.emit(EventKind::BookFinished {
                    index: fixed.user_index(outcome.book),
                    outcome: BookOutcome::Sent(outcome.fate.clone()),
                });
                self
            }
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
}
