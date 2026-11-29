// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The session, answered with the reader's recorded replies from the oracle's own probes: each
//! request gets the reply the reader recorded for the same request, and the requests the session
//! sends follow its rules, not the recording. A `SEND_BOOK` it sends equals the recorded one once
//! both are masked the way the oracle masks fixtures.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use calibre_files_protocol::{
    Authentication, Authors, BookLength, BookUuid, Books, Challenge, Confirmation, EndReason,
    HandshakeFailure, Input, Lpath, Opcode, OutgoingBook, Output, Password, Plan, ProtocolTrace,
    Series, SeriesIndex, Timestamp, WireMetadata, WireText,
};
use common::calibre::{AnyRequest, BookMetadata, Field, SendBookArgs};
use common::driver::{Run, sent};
use common::{AnswerKind, Event, FIXTURES, MASK, ProbeFile, frame, minified, read};
use rstest::rstest;
use serde_json::value::RawValue;

const PASSWORD: &str = "oracle-password";
const CHALLENGE: &str = "1234567890";

/// One recorded connection: each request's reply in order, and what the oracle sent as books.
struct Recorded {
    replies: Vec<(Opcode, Box<RawValue>)>,
    send_books: Vec<SendBookArgs>,
    password_hash: Option<String>,
}

fn recorded(probe: &ProbeFile) -> Recorded {
    let session = probe.sessions.first().unwrap();
    let (_, replies, send_books) = session.events().fold(
        (Vec::<Opcode>::new(), Vec::new(), Vec::new()),
        |(owed, replies, send_books), event| match event {
            Event::Request { message } => {
                match AnyRequest::decode(&frame(&minified(&message))).unwrap() {
                    AnyRequest::SendBook(args) => (
                        [owed, vec![Opcode::SendBook]].concat(),
                        replies,
                        [send_books, vec![*args]].concat(),
                    ),
                    AnyRequest::DisplayMessage(_) => (owed, replies, send_books),
                    request => ([owed, vec![request.opcode()]].concat(), replies, send_books),
                }
            }
            Event::Chunk
            | Event::Raw { .. }
            | Event::Close
            | Event::ClientNoop { .. }
            | Event::Answer {
                kind: AnswerKind::StaleReply,
                ..
            } => (owed, replies, send_books),
            Event::Answer { message, .. } => match owed.split_first() {
                Some((&opcode, rest)) => (
                    rest.to_vec(),
                    [replies, vec![(opcode, message)]].concat(),
                    send_books,
                ),
                None => (owed, replies, send_books),
            },
        },
    );
    Recorded {
        replies,
        send_books,
        password_hash: probe
            .outcomes
            .first()
            .and_then(|outcome| outcome.password_hash.clone()),
    }
}

fn text(field: &Field<String>, fallback: &str) -> WireText {
    WireText::new(field.value().map_or(fallback, String::as_str)).unwrap()
}

fn outgoing(args: &SendBookArgs) -> OutgoingBook {
    let empty = BookMetadata::default();
    let metadata = args.metadata.value().unwrap_or(&empty);
    OutgoingBook {
        lpath: Lpath::new(&args.lpath).unwrap(),
        length: BookLength::new(args.length).unwrap(),
        metadata: WireMetadata {
            uuid: BookUuid::from_bytes([7; 16]),
            title: text(&metadata.title, "Untitled"),
            authors: Authors::new(
                metadata
                    .authors
                    .value()
                    .map_or_else(|| vec!["Unknown".to_owned()], |authors| authors.to_vec())
                    .iter()
                    .map(|author| WireText::new(author).unwrap())
                    .collect(),
            )
            .unwrap(),
            author_sort: text(&metadata.author_sort, "Unknown"),
            last_modified: Timestamp::from_unix_seconds(0).unwrap(),
            series: metadata.series.value().map(|name| Series {
                name: WireText::new(name).unwrap(),
                index: SeriesIndex::new(*metadata.series_index.value().unwrap()).unwrap(),
            }),
        },
    }
}

/// The recorded books, or the oracle's one plain book when the connection ended before any.
fn plan(recorded: &Recorded) -> Plan {
    Plan {
        books: Books::new(match recorded.send_books.as_slice() {
            [] => Box::new([common::driver::book("plain.epub", 1610)]),
            books => books.iter().map(outgoing).collect(),
        })
        .unwrap(),
        authentication: match recorded.password_hash.as_deref() {
            Some(hash) if !hash.is_empty() => Authentication::Password {
                password: Password::new(PASSWORD).unwrap(),
                challenge: Challenge::new(CHALLENGE).unwrap(),
            },
            _ => Authentication::Open,
        },
        confirmation: Confirmation::Skip,
    }
}

/// The reader's recorded reply to the `nth` request of this opcode, with its masked password
/// hash restored from the probe's outcome.
fn reply(recorded: &Recorded, opcode: Opcode, nth: usize) -> Option<String> {
    recorded
        .replies
        .iter()
        .filter(|(replied, _)| *replied == opcode)
        .nth(nth)
        .map(|(_, message)| {
            let body = String::from_utf8(minified(message)).unwrap();
            match &recorded.password_hash {
                Some(hash) => body.replace(
                    &format!(r#""passwordHash":"{MASK}""#),
                    &format!(r#""passwordHash":"{hash}""#),
                ),
                None => body,
            }
        })
}

fn opcodes(run: &Run) -> Vec<Opcode> {
    run.steps
        .iter()
        .flat_map(|step| sent(step))
        .map(|request| request.opcode())
        .collect()
}

/// Answer whatever the session last asked, from the recording, until it ends or the recording
/// has no reply for it.
fn drive(run: Run, recorded: &Recorded, now: u64) -> Run {
    if run.end().is_some() {
        return run;
    }
    if run
        .last()
        .iter()
        .any(|output| matches!(output, Output::Stream { .. }))
    {
        return drive(
            run.handle(now, Input::BookStreamed),
            recorded,
            now.saturating_add(1),
        );
    }
    let Some(asked) = sent(run.last()).last().map(AnyRequest::opcode) else {
        return run;
    };
    let nth = opcodes(&run)
        .iter()
        .filter(|&&opcode| opcode == asked)
        .count()
        .saturating_sub(1);
    match reply(recorded, asked, nth) {
        Some(body) => drive(run.reply(now, &body), recorded, now.saturating_add(1)),
        None => run,
    }
}

fn masked(args: &SendBookArgs) -> SendBookArgs {
    let mask = |field: &Field<String>| match field {
        Field::Value(value) if !value.is_empty() => Field::Value(MASK.to_owned()),
        other => other.clone(),
    };
    SendBookArgs {
        metadata: match &args.metadata {
            Field::Value(metadata) => Field::Value(BookMetadata {
                uuid: mask(&metadata.uuid),
                last_modified: mask(&metadata.last_modified),
                ..metadata.clone()
            }),
            other => other.clone(),
        },
        ..args.clone()
    }
}

/// Whether the oracle sent the shape calibre-files sends: all ten kept fields.
fn has_our_shape(args: &SendBookArgs) -> bool {
    args.metadata.value().is_some_and(|metadata| {
        [
            !metadata.uuid.is_absent(),
            !metadata.lpath.is_absent(),
            !metadata.last_modified.is_absent(),
            !metadata.size.is_absent(),
            !metadata.title.is_absent(),
            !metadata.authors.is_absent(),
            !metadata.author_sort.is_absent(),
            !metadata.tags.is_absent(),
            !metadata.series.is_absent(),
            !metadata.series_index.is_absent(),
        ]
        .iter()
        .all(|present| *present)
    })
}

#[rstest]
fn the_session_follows_its_rules_against_recorded_replies(
    #[values("stable", "master_plugin")] variant: &str,
    #[values(
        "minimal",
        "free_space_with_book",
        "next_book_with_bytes",
        "password_accepted",
        "password_rejected",
        "skip_set_device_info",
        "handshake_in_time",
        "handshake_late",
        "eject_with_book",
        "refusal_metadata_new",
        "search_title_and_authors_only",
        "push_one_book",
        "push_two_books",
        "stale_reply_on_reconnect"
    )]
    probe: &str,
) {
    let file: ProbeFile = read(
        &Path::new(FIXTURES)
            .join("probes")
            .join(variant)
            .join(format!("{probe}.json")),
    );
    let recorded = recorded(&file);
    let run = drive(Run::start(plan(&recorded)), &recorded, 10);
    let books = recorded.send_books.len().max(1);
    let rules: Vec<Opcode> = match run.end().map(|end| &end.reason) {
        Some(EndReason::HandshakeFailed(HandshakeFailure::PasswordMismatch)) => {
            vec![Opcode::GetInitializationInfo, Opcode::DisplayMessage]
        }
        _ => [Opcode::GetInitializationInfo, Opcode::GetDeviceInformation]
            .into_iter()
            .chain(core::iter::repeat_n(Opcode::SendBook, books))
            .chain([Opcode::FreeSpace, Opcode::Noop])
            .collect(),
    };
    let sent_opcodes = opcodes(&run);
    assert_eq!(sent_opcodes, rules[..sent_opcodes.len()]);
    match run.end() {
        Some(end) => assert!(matches!(
            end.reason,
            EndReason::Completed | EndReason::HandshakeFailed(HandshakeFailure::PasswordMismatch)
        )),
        None => assert!(
            run.last()
                .iter()
                .any(|output| matches!(output, Output::Timer(_)))
        ),
    }
    run.steps
        .iter()
        .flat_map(|step| sent(step))
        .filter_map(|request| match request {
            AnyRequest::SendBook(args) => Some(*args),
            _ => None,
        })
        .zip(&recorded.send_books)
        .filter(|(_, recorded)| has_our_shape(recorded))
        .for_each(|(ours, recorded)| assert_eq!(masked(&ours), *recorded));
}

#[rstest]
fn the_push_probes_replay_to_completion(
    #[values("stable", "master_plugin")] variant: &str,
    #[values("free_space_with_book", "push_one_book", "push_two_books")] probe: &str,
) {
    let file: ProbeFile = read(
        &Path::new(FIXTURES)
            .join("probes")
            .join(variant)
            .join(format!("{probe}.json")),
    );
    let recorded = recorded(&file);
    let run = drive(Run::start(plan(&recorded)), &recorded, 10);
    assert_eq!(run.end().unwrap().reason, EndReason::Completed);
    assert_eq!(
        opcodes(&run)
            .iter()
            .filter(|&&opcode| opcode == Opcode::SendBook)
            .count(),
        recorded.send_books.len()
    );
}

#[rstest]
fn the_reply_owed_to_a_closed_connection_is_set_aside_on_the_next(
    #[values("stable", "master_plugin")] variant: &str,
) {
    let file: ProbeFile = read(
        &Path::new(FIXTURES)
            .join("probes")
            .join(variant)
            .join("stale_reply_on_reconnect.json"),
    );
    let stale = file
        .sessions
        .get(1)
        .unwrap()
        .events()
        .find_map(|event| match event {
            Event::Answer {
                kind: AnswerKind::StaleReply,
                message,
            } => Some(message),
            _ => None,
        })
        .unwrap();
    let run =
        Run::start(plan(&recorded(&file))).reply(10, &String::from_utf8(minified(&stale)).unwrap());
    assert!(run.end().is_none());
    assert!(
        run.last()
            .contains(&Output::Trace(ProtocolTrace::StaleReplyDiscarded))
    );
    assert_eq!(opcodes(&run), [Opcode::GetInitializationInfo]);
}

#[test]
fn a_late_device_information_reply_leaves_the_session_waiting_for_its_deadline() {
    let file: ProbeFile = read(&Path::new(FIXTURES).join("probes/stable/handshake_late.json"));
    let recorded = recorded(&file);
    let run = drive(Run::start(plan(&recorded)), &recorded, 10);
    assert_eq!(
        opcodes(&run),
        [Opcode::GetInitializationInfo, Opcode::GetDeviceInformation]
    );
    let run = run.handle(20, Input::PeerClosed);
    assert!(matches!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(_))
    ));
}
