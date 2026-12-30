// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::handshake::is_empty_ok;
use super::machine::{Ending, Keepalive, Limits, Owed, Phase, Session, StaleReply, Transition};
use super::{Millis, Output, REPLY_DEADLINE, SessionError};
use crate::messages::{Eject, Request};
use crate::{
    Answer, DeviceInformationReply, Empty, Frame, InitializationInfoReply, Opcode, ProtocolTrace,
};

impl Session {
    /// Nothing is left to cancel once no book after the current one would be sent: the current
    /// book, the barrier and the eject go on, also in a session that would have gone on.
    pub(super) fn cancel(self, now: Millis) -> Transition {
        use super::{AfterBooks, Plan};

        match (self.phase, self.ending) {
            (
                Phase::AwaitingSendOk { .. }
                | Phase::Streaming
                | Phase::AwaitingFreeSpace { .. }
                | Phase::AwaitingEjectReply { .. },
                Ending::Completed,
            ) if self.nothing_to_send_after_the_current_book() => Transition::idle(Self {
                plan: Plan {
                    after: AfterBooks::Eject,
                    ..self.plan
                },
                ..self
            })
            .push(Output::Trace(ProtocolTrace::CancelAfterBooks)),
            (
                Phase::AwaitingSendOk { .. }
                | Phase::Streaming
                | Phase::AwaitingFreeSpace { .. }
                | Phase::AwaitingEjectReply { .. }
                | Phase::AwaitingInitializationInfo { .. }
                | Phase::AwaitingDeviceInformation { .. }
                | Phase::Draining { .. }
                | Phase::AwaitingBookCount { .. }
                | Phase::ReadingList { .. }
                | Phase::Asking { .. }
                | Phase::DrainingList { .. }
                | Phase::Closing { .. }
                | Phase::Ended,
                _,
            ) => self.close(now, Ending::Cancelled),
        }
    }

    fn nothing_to_send_after_the_current_book(&self) -> bool {
        (self.fates.len().saturating_add(1)..self.planned().len())
            .all(|index| self.passed_over(index).is_some())
    }

    /// End with an eject whenever the link allows; mid-book, after the current book and the
    /// barrier.
    pub(super) fn close(self, now: Millis, ending: Ending) -> Transition {
        let closing = Self {
            ending: match self.ending {
                Ending::Completed => ending,
                first => first,
            },
            ..self
        };
        match closing.phase {
            Phase::Asking {
                keepalive: Keepalive::Due(_),
                ..
            } => closing.eject(now),
            Phase::Asking {
                keepalive: Keepalive::Owed(deadline),
                ..
            }
            | Phase::Draining { deadline } => Transition::idle(closing).enter(Phase::Closing {
                deadline,
                owed: Owed::Keepalive,
            }),
            Phase::Asking {
                keepalive: Keepalive::BehindTheList(_),
                ..
            } => Transition::idle(closing).enter(Phase::DrainingList {
                limits: Limits::new(now, REPLY_DEADLINE),
            }),
            Phase::DrainingList { limits } => {
                Transition::idle(closing).enter(Phase::DrainingList {
                    limits: limits.closing(now),
                })
            }
            Phase::AwaitingInitializationInfo {
                deadline,
                stale_reply,
            } => Transition::idle(closing).enter(Phase::Closing {
                deadline,
                owed: Owed::InitializationInfo(stale_reply),
            }),
            Phase::AwaitingDeviceInformation { deadline } => {
                Transition::idle(closing).enter(Phase::Closing {
                    deadline,
                    owed: Owed::DeviceInformation,
                })
            }
            Phase::AwaitingBookCount { .. } | Phase::ReadingList { .. } => {
                Transition::idle(closing)
                    .send(&Request::Keepalive)
                    .enter(Phase::DrainingList {
                        limits: Limits::new(now, REPLY_DEADLINE),
                    })
            }
            Phase::AwaitingSendOk { .. }
            | Phase::Streaming
            | Phase::AwaitingFreeSpace { .. }
            | Phase::AwaitingEjectReply { .. }
            | Phase::Closing { .. }
            | Phase::Ended => Transition::idle(closing),
        }
    }

    pub(super) fn eject(self, now: Millis) -> Transition {
        if let Some(quiet) = self.quiet {
            Transition::idle(Self {
                quiet: None,
                ..self
            })
            .send(&Request::Eject(Eject::over(quiet)))
            .enter(Phase::AwaitingEjectReply {
                deadline: now.after(REPLY_DEADLINE),
            })
        } else {
            let reason = self.ending.reason();
            self.end(reason)
        }
    }

    pub(super) fn owed_reply(
        self,
        now: Millis,
        frame: &Frame,
        deadline: Millis,
        owed: Owed,
    ) -> Transition {
        match owed {
            Owed::InitializationInfo(stale_reply) => match (is_empty_ok(frame), stale_reply) {
                (true, StaleReply::Allowed) => Transition::idle(self)
                    .push(Output::Trace(ProtocolTrace::StaleReplyDiscarded))
                    .enter(Phase::Closing {
                        deadline,
                        owed: Owed::InitializationInfo(StaleReply::Discarded),
                    }),
                (true, StaleReply::Discarded) => self.fail(SessionError::RepeatedStaleReply),
                (false, _) => {
                    self.answer::<InitializationInfoReply>(frame, |session, _| session.eject(now))
                }
            },
            Owed::DeviceInformation => {
                self.answer::<DeviceInformationReply>(frame, |session, _| session.eject(now))
            }
            Owed::Keepalive => self.answer::<Empty>(frame, |session, _| session.eject(now)),
        }
    }

    pub(super) fn eject_reply(self, frame: &Frame) -> Transition {
        self.answer_else::<Empty>(
            frame,
            |session, error| {
                session.lost(SessionError::Decode {
                    awaiting: Some(Opcode::Noop),
                    error,
                })
            },
            |session, answer| match answer {
                Answer::Ok(Empty {}) => {
                    let reason = session.ending.reason();
                    session.end(reason)
                }
                Answer::Error(error) => session.lost(SessionError::Refused {
                    awaiting: Opcode::Noop,
                    message: (&error.message).into(),
                }),
            },
        )
    }

    pub(super) fn peer_closed(self) -> Transition {
        let awaiting = self.phase.awaiting();
        self.lost(SessionError::PeerClosed { awaiting })
    }

    pub(super) fn reply_timeout(self, awaiting: Opcode) -> Transition {
        self.lost(SessionError::ReplyTimeout { awaiting })
    }

    /// Once the user has stopped the session, or no book will be sent because the reader's list
    /// couldn't be read, the link failing on the way to the eject, or the eject's reply failing,
    /// doesn't change how it ends; nor does the reader closing after an eject.
    pub(super) fn lost(self, error: SessionError) -> Transition {
        let as_planned = match (self.phase, &error) {
            (Phase::AwaitingEjectReply { .. }, SessionError::PeerClosed { .. }) => true,
            (
                Phase::AwaitingSendOk { .. }
                | Phase::Streaming
                | Phase::AwaitingFreeSpace { .. }
                | Phase::AwaitingEjectReply { .. }
                | Phase::DrainingList { .. }
                | Phase::Closing { .. },
                _,
            ) => self.ending != Ending::Completed,
            (
                Phase::AwaitingInitializationInfo { .. }
                | Phase::AwaitingDeviceInformation { .. }
                | Phase::Draining { .. }
                | Phase::AwaitingBookCount { .. }
                | Phase::ReadingList { .. }
                | Phase::Asking { .. }
                | Phase::Ended,
                _,
            ) => false,
        };
        if as_planned {
            let reason = self.ending.reason();
            Transition::idle(self)
                .push(Output::Trace(ProtocolTrace::ErrorWhileClosing { error }))
                .and(|session| session.end(reason))
        } else {
            self.fail(error)
        }
    }
}
