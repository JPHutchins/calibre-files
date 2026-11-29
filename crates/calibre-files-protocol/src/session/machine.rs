// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::de::DeserializeOwned;

pub(super) use super::phase::{Ending, Keepalive, Owed, Phase, StaleReply};
use super::{
    Authentication, BookIndex, BookOutcome, Confirmation, Decision, DeclineReason, EndReason, Fate,
    HandshakeFailure, Input, InputKind, KEEPALIVE_INTERVAL, Millis, Output, Plan, REPLY_DEADLINE,
    SessionEnd, SessionError,
};
use crate::messages::Request;
use crate::{
    Answer, Empty, Fed, Frame, FrameDecoder, Opcode, PeerText, ProtocolTrace, decode_answer,
    decode_unprompted, opcode_of,
};

/// One connection's protocol state; drive it with [`Session::start`] and [`Session::handle`].
pub struct Session {
    pub(super) plan: Plan,
    pub(super) decoder: FrameDecoder,
    pub(super) phase: Phase,
    pub(super) accepted: Box<[PeerText]>,
    pub(super) fates: Box<[Fate]>,
    /// A book whose bytes were written but which the reader hasn't yet answered past.
    pub(super) unconfirmed: Option<usize>,
    /// Set by a graceful cancel or a decline; every clean close ends with it.
    pub(super) ending: Ending,
}

/// A session and the outputs that got it there, in order.
pub(super) struct Transition {
    pub(super) session: Session,
    pub(super) outputs: Vec<Output>,
}

impl Session {
    #[must_use]
    pub fn start(plan: Plan, now: Millis) -> (Self, Box<[Output]>) {
        let password_challenge = match &plan.authentication {
            Authentication::Open => None,
            Authentication::Password { challenge, .. } => Some(challenge.clone()),
        };
        Transition::idle(Self {
            plan,
            decoder: FrameDecoder::default(),
            phase: Phase::AwaitingInitializationInfo {
                deadline: now.after(REPLY_DEADLINE),
                stale_reply: StaleReply::Allowed,
            },
            accepted: Box::new([]),
            fates: Box::new([]),
            unconfirmed: None,
            ending: Ending::Completed,
        })
        .send(&Request::GetInitializationInfo { password_challenge })
        .finish(None)
    }

    /// Advance the session by one input, observed at `now`.
    #[must_use]
    pub fn handle(self, now: Millis, input: Input<'_>) -> (Self, Box<[Output]>) {
        let before = self.wake();
        match (self.phase, input) {
            (Phase::Ended, _) => Transition::idle(self),
            (_, Input::Received(bytes)) => self.received(now, bytes),
            (_, Input::Tick) => self.tick(now),
            (_, Input::PeerClosed) => self.peer_closed(),
            (_, Input::Cancel) => self.cancel(now),
            (_, Input::Abort) => self.end(EndReason::Aborted),
            (Phase::Confirming { keepalive, .. }, Input::Confirm(Decision::Accept)) => {
                match keepalive {
                    Keepalive::Due(_) => self.next_book(now),
                    Keepalive::Owed(deadline) => {
                        Transition::idle(self).enter(Phase::Draining { deadline })
                    }
                }
            }
            (Phase::Confirming { .. }, Input::Confirm(Decision::Decline)) => {
                self.close(now, Ending::Declined(DeclineReason::User))
            }
            (Phase::Confirming { until, keepalive }, Input::ExtendConfirmation { by }) => {
                Transition::idle(self)
                    .enter(Phase::Confirming {
                        until: until.after(by),
                        keepalive,
                    })
                    .push(Output::AwaitingConfirmation {
                        until: until.after(by),
                    })
            }
            (Phase::Streaming, Input::BookStreamed) => self.streamed(now),
            (Phase::Streaming, Input::StreamFailed) => self.lost(SessionError::StreamFailed),
            (phase, Input::Confirm(_) | Input::ExtendConfirmation { .. })
                if self.plan.confirmation != Confirmation::Skip && phase.past_confirmation() =>
            {
                Transition::idle(self)
            }
            (_, Input::Confirm(_)) => self.out_of_order(InputKind::Confirm),
            (_, Input::ExtendConfirmation { .. }) => {
                self.out_of_order(InputKind::ExtendConfirmation)
            }
            (_, Input::BookStreamed) => self.out_of_order(InputKind::BookStreamed),
            (_, Input::StreamFailed) => self.out_of_order(InputKind::StreamFailed),
        }
        .finish(before)
    }

    fn received(self, now: Millis, bytes: &[u8]) -> Transition {
        let Fed { decoder, frames } = self.decoder.feed(bytes);
        frames.into_iter().fold(
            Transition::idle(Self { decoder, ..self }),
            |transition, frame| {
                transition.and(|session| match frame {
                    Ok(frame) => session.frame(now, &frame),
                    Err(error) => session.fail(SessionError::Frame(error)),
                })
            },
        )
    }

    fn frame(self, now: Millis, frame: &Frame) -> Transition {
        match opcode_of(frame) {
            Err(error) => self.decode_failed(error),
            Ok(opcode) => Transition::idle(self)
                .push(Output::Trace(ProtocolTrace::FrameReceived {
                    opcode,
                    length: frame.length(),
                }))
                .and(|session| session.dispatch(now, opcode, frame)),
        }
    }

    fn dispatch(self, now: Millis, opcode: u8, frame: &Frame) -> Transition {
        match (opcode == u8::from(Opcode::Noop), self.phase) {
            (true, _) => match decode_unprompted::<Empty>(frame, Opcode::Noop) {
                Ok(decoded) => Transition::idle(self)
                    .unknown_fields(opcode, decoded.ignored)
                    .push(Output::Trace(ProtocolTrace::ClientNoop)),
                Err(error) => self.decode_failed(error),
            },
            (
                false,
                Phase::AwaitingInitializationInfo {
                    deadline,
                    stale_reply,
                },
            ) => self.initialization_info(now, frame, deadline, stale_reply),
            (false, Phase::AwaitingDeviceInformation { .. }) => self.device_information(now, frame),
            (
                false,
                Phase::Confirming {
                    until,
                    keepalive: Keepalive::Owed(_),
                },
            ) => self.keepalive_reply(frame, |session| {
                Transition::idle(session).enter(Phase::Confirming {
                    until,
                    keepalive: Keepalive::Due(now.after(KEEPALIVE_INTERVAL)),
                })
            }),
            (false, Phase::Draining { .. }) => {
                self.keepalive_reply(frame, |session| session.next_book(now))
            }
            (false, Phase::AwaitingSendOk { book, length, .. }) => {
                self.send_ok(now, frame, book, length)
            }
            (false, Phase::AwaitingFreeSpace { .. }) => self.free_space(now, frame),
            (false, Phase::AwaitingEjectReply { .. }) => self.eject_reply(frame),
            (false, Phase::Closing { deadline, owed }) => {
                self.owed_reply(now, frame, deadline, owed)
            }
            (
                false,
                Phase::Confirming {
                    keepalive: Keepalive::Due(_),
                    ..
                }
                | Phase::Streaming
                | Phase::Ended,
            ) => self.fail(SessionError::UnexpectedFrame { opcode }),
        }
    }

    /// The reply owed in the current phase, decoded as the type its request implies.
    pub(super) fn answer<T: DeserializeOwned>(
        self,
        frame: &Frame,
        then: impl FnOnce(Self, Answer<T>) -> Transition,
    ) -> Transition {
        self.answer_else(frame, Self::decode_failed, then)
    }

    pub(super) fn answer_else<T: DeserializeOwned>(
        self,
        frame: &Frame,
        failed: impl FnOnce(Self, crate::DecodeError) -> Transition,
        then: impl FnOnce(Self, Answer<T>) -> Transition,
    ) -> Transition {
        match decode_answer::<T>(frame) {
            Ok(decoded) => Transition::idle(self)
                .unknown_fields(u8::from(decoded.message.opcode()), decoded.ignored)
                .and(|session| then(session, decoded.message)),
            Err(error) => failed(self, error),
        }
    }

    fn keepalive_reply(self, frame: &Frame, then: impl FnOnce(Self) -> Transition) -> Transition {
        self.answer::<Empty>(frame, |session, answer| match answer {
            Answer::Ok(Empty {}) => then(session),
            Answer::Error(error) => session.fail(SessionError::Refused {
                awaiting: Opcode::Noop,
                message: (&error.message).into(),
            }),
        })
    }

    fn tick(self, now: Millis) -> Transition {
        match self.phase {
            Phase::Confirming { until, .. } if now >= until => {
                self.close(now, Ending::Declined(DeclineReason::Timeout))
            }
            Phase::Confirming {
                until,
                keepalive: Keepalive::Due(at),
            } if now >= at => {
                Transition::idle(self)
                    .send(&Request::Keepalive)
                    .enter(Phase::Confirming {
                        until,
                        keepalive: Keepalive::Owed(now.after(REPLY_DEADLINE)),
                    })
            }
            phase => match (phase.deadline(), phase.awaiting()) {
                (Some(deadline), Some(awaiting)) if now >= deadline => self.reply_timeout(awaiting),
                _ => Transition::idle(self),
            },
        }
    }

    fn out_of_order(self, input: InputKind) -> Transition {
        self.fail(SessionError::OutOfOrderInput { input })
    }

    fn decode_failed(self, error: crate::DecodeError) -> Transition {
        let awaiting = self.phase.awaiting();
        self.fail(SessionError::Decode { awaiting, error })
    }

    /// End on an error: before the device has identified itself, even while closing, as a failed
    /// handshake.
    pub(super) fn fail(self, error: SessionError) -> Transition {
        match self.phase {
            Phase::AwaitingInitializationInfo { .. }
            | Phase::AwaitingDeviceInformation { .. }
            | Phase::Closing {
                owed: Owed::InitializationInfo(_) | Owed::DeviceInformation,
                ..
            } => self.end(EndReason::HandshakeFailed(HandshakeFailure::Protocol(
                error,
            ))),
            _ => self.end(EndReason::Failed(error)),
        }
    }

    pub(super) fn end(self, reason: EndReason) -> Transition {
        let in_flight = matches!(self.phase, Phase::AwaitingSendOk { .. } | Phase::Streaming);
        let decided = self.fates.len();
        let unconfirmed = self.unconfirmed;
        let outcomes: Box<[BookOutcome]> = (0..self.plan.books.len())
            .map(|index| BookOutcome {
                book: BookIndex::of(index),
                fate: match self.fates.get(index) {
                    _ if unconfirmed == Some(index) => Fate::PossiblyPartial,
                    Some(fate) => fate.clone(),
                    None if index == decided && in_flight => Fate::PossiblyPartial,
                    None => Fate::NotSent,
                },
            })
            .collect();
        Transition::idle(self)
            .enter(Phase::Ended)
            .extend(
                outcomes
                    .iter()
                    .enumerate()
                    .filter(|&(index, _)| index >= decided || unconfirmed == Some(index))
                    .map(|(_, outcome)| Output::Outcome(outcome.clone())),
            )
            .push(Output::End(SessionEnd { reason, outcomes }))
    }

    fn wake(&self) -> Option<Millis> {
        match self.phase {
            Phase::Confirming {
                until,
                keepalive: Keepalive::Due(at) | Keepalive::Owed(at),
            } => Some(until.min(at)),
            phase => phase.deadline(),
        }
    }
}

impl Transition {
    pub(super) fn idle(session: Session) -> Self {
        Self {
            session,
            outputs: Vec::new(),
        }
    }

    /// Continue with `step`, unless the session has already ended.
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

    /// Encode and queue `request`; a request that won't encode ends the session.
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

    fn unknown_fields(self, opcode: u8, ignored: crate::IgnoredFields) -> Self {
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

    fn finish(self, before: Option<Millis>) -> (Session, Box<[Output]>) {
        let wake = self.session.wake();
        let timer = wake.filter(|&at| Some(at) != before).map(Output::Timer);
        (
            self.session,
            self.outputs.into_iter().chain(timer).collect(),
        )
    }
}
