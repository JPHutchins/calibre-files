// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::machine::Session;
use super::phase::Phase;
use super::{Millis, Output, SessionError};
use crate::ProtocolTrace;
use crate::messages::Request;

pub(super) struct Transition {
    pub(super) session: Session,
    pub(super) outputs: Vec<Output>,
}

impl Transition {
    pub(super) fn idle(session: Session) -> Self {
        Self {
            session,
            outputs: Vec::new(),
        }
    }

    pub(super) fn and(self, step: impl FnOnce(Session) -> Self) -> Self {
        if self.session.phase == Phase::Ended {
            self
        } else {
            let next = step(self.session);
            Self {
                session: next.session,
                outputs: self.outputs.into_iter().chain(next.outputs).collect(),
            }
        }
    }

    pub(super) fn push(self, output: Output) -> Self {
        self.extend([output])
    }

    pub(super) fn extend(self, outputs: impl IntoIterator<Item = Output>) -> Self {
        Self {
            session: self.session,
            outputs: self.outputs.into_iter().chain(outputs).collect(),
        }
    }

    pub(super) fn enter(self, phase: Phase) -> Self {
        let from = self.session.phase.name();
        Self {
            session: Session {
                phase,
                ..self.session
            },
            outputs: self.outputs,
        }
        .extend((from != phase.name()).then_some(Output::Trace(
            ProtocolTrace::PhaseChanged {
                from,
                to: phase.name(),
            },
        )))
    }

    pub(super) fn send(self, request: &Request) -> Self {
        self.and(|session| match request.encode() {
            Ok(frame) => Transition::idle(session)
                .push(Output::Trace(ProtocolTrace::FrameSent {
                    opcode: request.opcode(),
                    length: frame.body().len(),
                }))
                .push(Output::Send(frame)),
            Err(_) => session.fail(SessionError::Encoding {
                opcode: request.opcode(),
            }),
        })
    }

    pub(super) fn unknown_fields(self, opcode: u8, ignored: crate::IgnoredFields) -> Self {
        if ignored.is_empty() {
            self
        } else {
            self.push(Output::Trace(ProtocolTrace::UnknownFields {
                opcode,
                names: ignored.names,
                count: ignored.count,
            }))
        }
    }

    pub(super) fn finish(self, before: Option<Millis>) -> (Session, Box<[Output]>) {
        let wake = self.session.wake();
        let timer = wake.filter(|&at| Some(at) != before).map(Output::Timer);
        (
            self.session,
            self.outputs.into_iter().chain(timer).collect(),
        )
    }
}
