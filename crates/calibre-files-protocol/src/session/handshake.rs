// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::machine::{Keepalive, Phase, Session, StaleReply, Transition};
use super::{
    Authentication, Confirmation, DeviceIdentity, EndReason, HandshakeFailure, KEEPALIVE_INTERVAL,
    Millis, Output, REPLY_DEADLINE, SessionError,
};
use crate::messages::Request;
use crate::{
    Answer, Challenge, DeviceInformationReply, Empty, Frame, InitializationInfoReply, PasswordHash,
    ProtocolTrace, decode_answer,
};

impl Session {
    /// Set aside one stale reply from the reader's previous connection, then check the password and
    /// ask for the device information at once: the reader allows one second between the two.
    pub(super) fn initialization_info(
        self,
        now: Millis,
        frame: &Frame,
        deadline: Millis,
        stale_reply: StaleReply,
    ) -> Transition {
        match (is_stale_reply(frame), stale_reply) {
            (true, StaleReply::Allowed) => Transition::idle(self)
                .push(Output::Trace(ProtocolTrace::StaleReplyDiscarded))
                .enter(Phase::AwaitingInitializationInfo {
                    deadline,
                    stale_reply: StaleReply::Discarded,
                }),
            (true, StaleReply::Discarded) => self.fail(SessionError::RepeatedStaleReply),
            (false, _) => self.initialization_reply(now, frame),
        }
    }

    fn initialization_reply(self, now: Millis, frame: &Frame) -> Transition {
        self.answer::<InitializationInfoReply>(frame, |session, answer| match answer {
            Answer::Error(error) => {
                session.end(EndReason::HandshakeFailed(HandshakeFailure::Refused {
                    message: (&error.message).into(),
                }))
            }
            Answer::Ok(reply) => {
                match password_verified(&session.plan.authentication, &reply.password_hash) {
                    None => session.identify(now, reply),
                    Some(true) => Transition::idle(session)
                        .push(Output::Trace(ProtocolTrace::PasswordVerified))
                        .and(|session| session.identify(now, reply)),
                    Some(false) => Transition::idle(session)
                        .send(&Request::PasswordRejected)
                        .and(|session| {
                            session.end(EndReason::HandshakeFailed(
                                HandshakeFailure::PasswordMismatch,
                            ))
                        }),
                }
            }
        })
    }

    fn identify(self, now: Millis, reply: InitializationInfoReply) -> Transition {
        Transition::idle(Self {
            accepted: reply.accepted_extensions,
            ..self
        })
        .send(&Request::GetDeviceInformation)
        .enter(Phase::AwaitingDeviceInformation {
            deadline: now.after(REPLY_DEADLINE),
        })
    }

    pub(super) fn device_information(self, now: Millis, frame: &Frame) -> Transition {
        self.answer::<DeviceInformationReply>(frame, |session, answer| match answer {
            Answer::Error(error) => {
                session.end(EndReason::HandshakeFailed(HandshakeFailure::Refused {
                    message: (&error.message).into(),
                }))
            }
            Answer::Ok(reply) => Transition::idle(session)
                .push(Output::Device(DeviceIdentity {
                    name: (&reply.device_info.device_name).into(),
                    app_version: (&reply.version).into(),
                    device_version: (&reply.device_version).into(),
                }))
                .and(|session| match session.plan.confirmation {
                    Confirmation::Skip => session.next_book(now),
                    Confirmation::Ask { timeout } => Transition::idle(session)
                        .push(Output::AwaitingConfirmation {
                            until: now.after(timeout),
                        })
                        .enter(Phase::Confirming {
                            until: now.after(timeout),
                            keepalive: Keepalive::Due(now.after(KEEPALIVE_INTERVAL)),
                        }),
                }),
        })
    }
}

/// An `OK` with an empty payload: never an initialization reply, always one owed elsewhere.
pub(super) fn is_stale_reply(frame: &Frame) -> bool {
    decode_answer::<Empty>(frame)
        .is_ok_and(|decoded| decoded.ignored.is_empty() && decoded.message == Answer::Ok(Empty {}))
}

/// Whether the reader proved it knows the password; `None` when none is configured.
fn password_verified(authentication: &Authentication, hash: &PasswordHash) -> Option<bool> {
    match authentication {
        Authentication::Open => None,
        Authentication::Password {
            password,
            challenge,
        } => Some(answers_challenge(password.as_str(), challenge, hash)),
    }
}

/// Whether the reader's hash is lowercase hex SHA-1 of the password then the challenge, compared
/// without stopping at the first difference.
fn answers_challenge(password: &str, challenge: &Challenge, hash: &PasswordHash) -> bool {
    use sha1::{Digest, Sha1};

    let expected: String = Sha1::new()
        .chain_update(password.as_bytes())
        .chain_update(challenge.as_str().as_bytes())
        .finalize()
        .iter()
        .flat_map(|&byte| [byte.checked_shr(4).unwrap_or(0), byte & 0x0f])
        .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
        .collect();
    expected.len() == hash.as_str().len()
        && expected
            .bytes()
            .zip(hash.as_str().bytes())
            .fold(0, |difference, (left, right)| difference | (left ^ right))
            == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(text: &str) -> PasswordHash {
        serde_json::from_str(&format!("\"{text}\"")).unwrap()
    }

    #[test]
    fn the_recorded_password_probe_hash_answers_its_challenge() {
        let challenge = Challenge::new("1234567890").unwrap();
        assert!(answers_challenge(
            "oracle-password",
            &challenge,
            &hash("0e4963336504d03e5998891967c12b4f155377cf")
        ));
        assert!(!answers_challenge(
            "oracle-passwore",
            &challenge,
            &hash("0e4963336504d03e5998891967c12b4f155377cf")
        ));
        assert!(!answers_challenge("oracle-password", &challenge, &hash("")));
        assert!(!answers_challenge(
            "oracle-password",
            &challenge,
            &hash("0E4963336504D03E5998891967C12B4F155377CF")
        ));
    }
}
