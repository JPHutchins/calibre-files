// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Every frame in the oracle's recordings decodes strictly into a Rust type and re-encodes to the
//! same JSON the oracle's own models produced.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use calibre_files_protocol::{
    Answer, DeviceInformationReply, Empty, FreeSpaceReply, InitializationInfoReply, Opcode,
    decode_unprompted,
};
use common::calibre::{AnyRequest, BookCountReply, BookIdReply, KeptMetadata, answer};
use common::{AnswerKind, Event, frame, minified, sessions, strict};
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
            AnswerKind::BookCount => replay_answer::<BookCountReply>(&message),
            AnswerKind::BookId => replay_answer::<BookIdReply>(&message),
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
