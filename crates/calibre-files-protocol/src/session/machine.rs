// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::de::DeserializeOwned;

use super::comparison::Delivered;
use super::list::{List, Verdict};
pub(super) use super::phase::{About, Ending, Keepalive, Limits, Owed, Phase, StaleReply};
pub(super) use super::transition::Transition;
use super::{
    Authentication, BookIndex, BookOutcome, Confirmation, Decision, DeclineReason, EndReason, Fate,
    HandshakeFailure, Input, InputKind, ListFault, Millis, Output, Plan, Quiet, REPLY_DEADLINE,
    ReplacementAnswer, ReplacementQuestion, SessionEnd, SessionError,
};
use crate::messages::Request;
use crate::{
    Answer, Empty, Fed, Frame, FrameDecoder, Opcode, PeerText, ProtocolTrace, decode_answer,
    decode_unprompted, opcode_of,
};

pub struct Session {
    pub(super) plan: Plan,
    pub(super) decoder: FrameDecoder,
    pub(super) phase: Phase,
    pub(super) accepted: Box<[PeerText]>,
    pub(super) fates: Box<[Fate]>,
    /// A book whose bytes were written but which the reader hasn't yet answered past.
    pub(super) unconfirmed: Option<usize>,
    /// None from a `SEND_BOOK` until the reader answers the `FREE_SPACE` after the last book.
    pub(super) quiet: Option<Quiet>,
    pub(super) list: List,
    pub(super) verdict: Verdict,
    pub(super) delivered: Delivered,
    /// The last question that `list` led to, open or settled.
    pub(super) asked: Option<ReplacementQuestion>,
    /// Set by a graceful cancel, by declining the reader, or by leaving every book out for a list
    /// that couldn't be read; every clean close ends with it.
    pub(super) ending: Ending,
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
            quiet: Some(Quiet::before_any_book()),
            list: List::NotRead,
            verdict: Verdict::Open,
            delivered: Delivered::default(),
            asked: None,
            ending: Ending::Completed,
        })
        .send(&Request::GetInitializationInfo { password_challenge })
        .finish(None)
    }

    #[must_use]
    pub fn handle(self, now: Millis, input: Input<'_>) -> (Self, Box<[Output]>) {
        let before = self.wake();
        match (self.phase, input) {
            (Phase::Ended, _) => Transition::idle(self),
            (_, Input::Received(bytes)) => self.received(now, bytes).and(|session| {
                if session.phase.hears_the_list() || session.asked.is_some() {
                    session.tick(now)
                } else {
                    Transition::idle(session)
                }
            }),
            (_, Input::Books(books)) => self.handed_over(now, books),
            (_, Input::Tick) => self.tick(now),
            (_, Input::PeerClosed) => self.peer_closed(),
            (_, Input::Cancel) => self.cancel(now),
            (_, Input::Abort) => self.end(EndReason::Aborted),
            (
                Phase::Asking {
                    about: About::Reader { .. },
                    keepalive,
                    ..
                },
                Input::Confirm(Decision::Accept),
            ) => self.go_on(now, keepalive),
            (
                Phase::Asking {
                    about: About::Reader { .. },
                    ..
                },
                Input::Confirm(Decision::Decline),
            ) => self.close(now, Ending::Declined(DeclineReason::User)),
            (Phase::Asking { about, keepalive }, Input::ExtendConfirmation { by }) => {
                if about.until().is_some() {
                    self.ask(about.extended(by), keepalive)
                } else {
                    Transition::idle(self)
                }
            }
            (
                Phase::Asking {
                    about:
                        About::List {
                            question: asked, ..
                        },
                    keepalive,
                },
                Input::AnswerReplacement { question, decision },
            ) if asked == question => self.settle(now, asked, keepalive, decision.into()),
            (_, Input::AnswerReplacement { question, .. }) if self.asked == Some(question) => {
                Transition::idle(self)
            }
            (_, Input::AnswerReplacement { .. }) => self.out_of_order(InputKind::AnswerReplacement),
            (Phase::Streaming, Input::BookStreamed) => self.streamed(now),
            (Phase::Streaming, Input::StreamFailed) => self.lost(SessionError::StreamFailed),
            (phase, Input::Confirm(_) | Input::ExtendConfirmation { .. })
                if self.plan.confirmation != Confirmation::Skip && phase.past_confirmation() =>
            {
                Transition::idle(self)
            }
            (_, Input::ExtendConfirmation { .. }) if self.asked.is_some() => Transition::idle(self),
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
            _ if self.phase.hears_the_list() => self.list_frame(now, frame),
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
                Phase::Asking {
                    about,
                    keepalive: Keepalive::Owed(_),
                },
            ) => self.keepalive_reply(frame, |session| {
                Transition::idle(session).enter(Phase::Asking {
                    about,
                    keepalive: Keepalive::next(now),
                })
            }),
            (false, Phase::Draining { .. }) => {
                self.keepalive_reply(frame, |session| session.list_or_books(now))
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
                Phase::Asking {
                    keepalive: Keepalive::Due(_) | Keepalive::BehindTheList(_),
                    ..
                }
                | Phase::AwaitingBookCount { .. }
                | Phase::ReadingList { .. }
                | Phase::DrainingList { .. }
                | Phase::Streaming
                | Phase::Ended,
            ) => self.fail(SessionError::UnexpectedFrame { opcode }),
        }
    }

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
            Phase::Asking {
                about: About::Reader { until: Some(until) },
                ..
            } if now >= until => self.close(now, Ending::Declined(DeclineReason::Timeout)),
            Phase::Asking {
                about: About::List { question, until },
                keepalive,
            } if now >= until => self
                .settle(now, question, keepalive, ReplacementAnswer::Unanswered)
                .and(|session| session.tick(now)),
            Phase::Asking {
                about,
                keepalive: Keepalive::Due(at),
            } if now >= at => {
                Transition::idle(self)
                    .send(&Request::Keepalive)
                    .enter(Phase::Asking {
                        about,
                        keepalive: Keepalive::Owed(now.after(REPLY_DEADLINE)),
                    })
            }
            Phase::AwaitingBookCount { .. } | Phase::ReadingList { .. }
                if self
                    .phase
                    .deadline()
                    .is_some_and(|deadline| now >= deadline) =>
            {
                self.give_up(now, ListFault::Late)
                    .and(|session| session.tick(now))
            }
            phase => match (phase.deadline(), phase.awaiting()) {
                (Some(deadline), Some(awaiting)) if now >= deadline => self.reply_timeout(awaiting),
                _ => Transition::idle(self),
            },
        }
    }

    pub(super) fn out_of_order(self, input: InputKind) -> Transition {
        self.fail(SessionError::OutOfOrderInput { input })
    }

    fn decode_failed(self, error: crate::DecodeError) -> Transition {
        let awaiting = self.phase.awaiting();
        self.fail(SessionError::Decode { awaiting, error })
    }

    /// Before the device has identified itself, even while closing, an error is a failed handshake.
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
        let decided = self.fates.len();
        let unconfirmed = self.unconfirmed;
        let outcomes = self.outcomes();
        let unknown = self.unknown_fields_of_the_list_read_so_far();
        Transition::idle(self)
            .unknown_fields(Opcode::Ok.into(), unknown)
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

    /// Of every planned book, if the session ended now.
    pub(super) fn outcomes(&self) -> Box<[BookOutcome]> {
        let in_flight = matches!(self.phase, Phase::AwaitingSendOk { .. } | Phase::Streaming);
        (0..self.planned().len())
            .map(|index| BookOutcome {
                book: BookIndex::of(index),
                fate: match self.fates.get(index) {
                    _ if self.unconfirmed == Some(index) => Fate::PossiblyPartial,
                    Some(fate) => fate.clone(),
                    None if index == self.fates.len() && in_flight => Fate::PossiblyPartial,
                    None => Fate::NotSent,
                },
            })
            .collect()
    }

    pub(super) fn wake(&self) -> Option<Millis> {
        match self.phase {
            Phase::Asking {
                about,
                keepalive: Keepalive::Due(at) | Keepalive::Owed(at) | Keepalive::BehindTheList(at),
            } => Some(about.until().map_or(at, |until| until.min(at))),
            phase => phase.deadline(),
        }
    }
}
