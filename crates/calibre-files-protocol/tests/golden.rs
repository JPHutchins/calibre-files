// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use calibre_files_protocol::{
    self as protocol, Answer, DeviceInformationReply, Empty, FreeSpaceReply,
    InitializationInfoReply, Opcode, decode_unprompted,
};
use common::calibre::{AnyRequest, BookCountReply, BookIdReply, KeptMetadata, answer};
use common::{
    AnswerKind, Event, MASK, Sender, Server, frame, minified, python_default, sessions, strict,
};
use rstest::rstest;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

fn round_trip<T: Serialize>(message: &RawValue, decoded: &T) {
    assert_eq!(
        String::from_utf8(serde_json::to_vec(decoded).unwrap()).unwrap(),
        String::from_utf8(minified(message)).unwrap(),
    );
}

fn replay_answer<T: DeserializeOwned + Serialize>(message: &RawValue) {
    let decoded: Answer<T> = answer(&frame(&minified(message))).unwrap();
    round_trip(message, &decoded);
}

fn kept<T: DeserializeOwned>(message: &RawValue) -> Option<T> {
    match protocol::decode_answer(&frame(&minified(message)))
        .unwrap()
        .message
    {
        Answer::Ok(kept) => Some(kept),
        Answer::Error(_) => None,
    }
}

fn replay(event: Event) {
    match event {
        Event::Chunk | Event::Raw { .. } | Event::Close => {}
        Event::Request { message } => {
            round_trip(
                &message,
                &AnyRequest::decode(&frame(&minified(&message))).unwrap(),
            );
        }
        Event::ClientNoop { message } => {
            let decoded: Empty =
                strict(decode_unprompted(&frame(&minified(&message)), Opcode::Noop).unwrap())
                    .unwrap();
            round_trip(&message, &(Opcode::Noop, decoded));
        }
        Event::Answer { kind, message } => match kind {
            AnswerKind::InitializationInfo => {
                replay_answer::<InitializationInfoReply>(&message);
            }
            AnswerKind::DeviceInformation => {
                replay_answer::<DeviceInformationReply>(&message);
            }
            AnswerKind::Empty | AnswerKind::StaleReply => replay_answer::<Empty>(&message),
            AnswerKind::FreeSpace => replay_answer::<FreeSpaceReply>(&message),
            AnswerKind::BookCount => {
                replay_answer::<BookCountReply>(&message);
                assert_eq!(
                    kept::<protocol::BookCountReply>(&message),
                    kept::<BookCountReply>(&message)
                        .map(|BookCountReply { count, .. }| count.into())
                        .map(|count| protocol::BookCountReply { count })
                );
            }
            AnswerKind::BookId => {
                replay_answer::<BookIdReply>(&message);
                assert_eq!(
                    kept::<protocol::ListedBook>(&message),
                    kept::<BookIdReply>(&message).map(|BookIdReply { lpath, uuid, .. }| {
                        protocol::ListedBook {
                            lpath: lpath.as_deref().map(Into::into),
                            uuid: uuid.as_deref().map(Into::into),
                        }
                    })
                );
            }
            AnswerKind::BookMetadata => replay_answer::<KeptMetadata>(&message),
        },
    }
}

#[rstest]
fn every_recorded_frame_decodes_strictly_and_round_trips(
    #[files("../../oracle/fixtures/**/*.json")] path: PathBuf,
) {
    sessions(&path)
        .iter()
        .flat_map(common::Session::events)
        .for_each(replay);
}

/// Real calibre writes its requests with Python's default separators; the oracle re-encodes
/// a frame compactly when it masks it, as it does every frame it or the reader sends.
#[rstest]
fn every_recorded_frame_length_is_its_payload_length(
    #[files("../../oracle/fixtures/**/*.json")] path: PathBuf,
) {
    sessions(&path)
        .iter()
        .flat_map(common::Session::frames)
        .for_each(|frame| {
            let payload = match frame.sender {
                Sender::Server(Server::Calibre) if !frame.message.get().contains(MASK) => {
                    python_default(&frame.message)
                }
                Sender::Server(Server::Calibre | Server::Oracle) | Sender::Reader => {
                    minified(&frame.message)
                }
            };
            assert_eq!(usize::try_from(frame.length).unwrap(), payload.len());
        });
}
