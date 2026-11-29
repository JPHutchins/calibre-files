// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The protocol crate's decoders and session, fed whatever libFuzzer makes up.

use core::num::NonZeroU16;

use calibre_files_protocol::{
    Answer, Authentication, Authors, BookLength, BookUuid, Books, Challenge, Confirmation,
    Decision, DeviceInformationReply, Empty, Frame, FrameDecoder, FreeSpaceReply,
    InitializationInfoReply, Input, Lpath, Millis, Opcode, OutgoingBook, Output, Password, Plan,
    Session, Timestamp, WireMetadata, WireText, announcement, decode_answer, decode_unprompted,
    parse_hello,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Feeding the bytes whole and one at a time gives the same frames and errors.
///
/// # Panics
///
/// When the two disagree.
pub fn frame(input: &[u8]) {
    let whole = FrameDecoder::default().feed(input).frames.into_vec();
    let bytewise = input
        .iter()
        .fold(
            (FrameDecoder::default(), Vec::new()),
            |(decoder, frames), byte| {
                let fed = decoder.feed(core::slice::from_ref(byte));
                (fed.decoder, frames.into_iter().chain(fed.frames).collect())
            },
        )
        .1;
    assert_eq!(whole, bytewise);
}

/// The first byte picks a reply decoder for the frame the rest makes; whatever decodes
/// re-encodes, and decodes again to the same message.
///
/// # Panics
///
/// When a decoded reply doesn't survive the round trip.
pub fn reply(input: &[u8]) {
    let Some((selector, body)) = input.split_first() else {
        return;
    };
    let Some(frame) = framed(body) else {
        return;
    };
    match selector % 5 {
        0 => round_trip::<InitializationInfoReply>(&frame),
        1 => round_trip::<DeviceInformationReply>(&frame),
        2 => round_trip::<Empty>(&frame),
        3 => round_trip::<FreeSpaceReply>(&frame),
        _ => {
            if let Ok(decoded) = decode_unprompted::<Empty>(&frame, Opcode::Noop) {
                assert_eq!(decoded.message, Empty {});
            }
        }
    }
}

fn round_trip<T: DeserializeOwned + Serialize + PartialEq + core::fmt::Debug>(frame: &Frame) {
    if let Ok(decoded) = decode_answer::<T>(frame) {
        let again = framed(&serde_json::to_vec(&decoded.message).expect("a decoded reply encodes"))
            .expect("a re-encoded reply stays within the frame bounds");
        let redecoded: Answer<T> = decode_answer::<T>(&again)
            .expect("a re-encoded reply decodes")
            .message;
        assert_eq!(redecoded, decoded.message);
    }
}

fn framed(body: &[u8]) -> Option<Frame> {
    let wire = [body.len().to_string().as_bytes(), body].concat();
    match FrameDecoder::default()
        .feed(&wire)
        .frames
        .into_vec()
        .as_slice()
    {
        [Ok(frame)] => Some(frame.clone()),
        _ => None,
    }
}

/// Only `hello` is answered, and the answer always names the port it was given.
///
/// # Panics
///
/// When anything else is answered.
pub fn discovery(input: &[u8]) {
    assert_eq!(parse_hello(input).is_ok(), input == b"hello");
    if let Some(port) = input
        .first_chunk::<2>()
        .and_then(|bytes| NonZeroU16::new(u16::from_be_bytes(*bytes)))
    {
        assert!(announcement(port).ends_with(format!(",{port}").as_bytes()));
    }
}

/// The bytes become a sequence of inputs to a session; it never panics, ends exactly once with
/// exactly one outcome per book, never ejects in the same step as book bytes, and says nothing after.
///
/// # Panics
///
/// When any of that fails.
pub fn session(input: &[u8]) {
    let Some((setup, script)) = input.split_first() else {
        return;
    };
    let books = 1 + usize::from(setup & 0b11);
    let (session, first) = Session::start(plan(*setup, books), Millis(0));
    let (_, _, outputs) = inputs(script)
        .chain([(u64::MAX, Step::Tick), (u64::MAX, Step::PeerClosed)])
        .fold(
            (session, 0_u64, vec![first]),
            |(session, clock, outputs), (advance, step)| {
                let now = clock.saturating_add(advance);
                let (next, step_outputs) = session.handle(Millis(now), step.input());
                (
                    next,
                    now,
                    outputs
                        .into_iter()
                        .chain([step_outputs])
                        .collect::<Vec<_>>(),
                )
            },
        );
    let ends: Vec<_> = outputs
        .iter()
        .flatten()
        .filter_map(|output| match output {
            Output::End(end) => Some(end),
            _ => None,
        })
        .collect();
    assert_eq!(ends.len(), 1);
    assert!(ends.iter().all(|end| end.outcomes.len() == books));
    let outcomes: std::collections::BTreeSet<u32> = outputs
        .iter()
        .flatten()
        .filter_map(|output| match output {
            Output::Outcome(outcome) => Some(outcome.book.0),
            _ => None,
        })
        .collect();
    let outcome_count = outputs
        .iter()
        .flatten()
        .filter(|output| matches!(output, Output::Outcome(_)))
        .count();
    assert_eq!(outcome_count, books);
    assert_eq!(
        outcomes,
        (0..u32::try_from(books).expect("few books")).collect()
    );
    assert!(outputs.iter().all(|step| {
        !(step
            .iter()
            .any(|output| matches!(output, Output::Stream { .. }))
            && step.iter().any(is_eject))
    }));
    assert!(
        outputs
            .iter()
            .flatten()
            .skip_while(|output| !matches!(output, Output::End(_)))
            .nth(1)
            .is_none()
    );
}

fn is_eject(output: &Output) -> bool {
    matches!(output, Output::Send(frame) if frame.body().starts_with(br#"[12,{"ejecting""#))
}

fn plan(setup: u8, books: usize) -> Plan {
    Plan {
        books: Books::new((0..books).map(book).collect()).expect("1 to 4 books"),
        authentication: if setup & 0b100 == 0 {
            Authentication::Open
        } else {
            Authentication::Password {
                password: Password::new("oracle-password").expect("a valid password"),
                challenge: Challenge::new("1234567890").expect("a valid challenge"),
            }
        },
        confirmation: if setup & 0b1000 == 0 {
            Confirmation::Skip
        } else {
            Confirmation::Ask {
                timeout: Millis(120_000),
            }
        },
    }
}

fn book(index: usize) -> OutgoingBook {
    OutgoingBook {
        lpath: Lpath::new(&format!(
            "book{index}.{extension}",
            extension = ["epub", "pdf", "cbr"][index % 3]
        ))
        .expect("a valid lpath"),
        length: BookLength::new(3).expect("a valid length"),
        metadata: WireMetadata {
            uuid: BookUuid::from_bytes([0; 16]),
            title: WireText::new("Title").expect("valid text"),
            authors: Authors::new(Box::new([WireText::new("Author").expect("valid text")]))
                .expect("one author"),
            author_sort: WireText::new("Author").expect("valid text"),
            last_modified: Timestamp::from_unix_seconds(0).expect("the epoch"),
            series: None,
        },
    }
}

/// An input without borrowed bytes, so a script can own them.
enum Step {
    Received(Box<[u8]>),
    Tick,
    Confirm(Decision),
    Extend,
    BookStreamed,
    StreamFailed,
    PeerClosed,
    Cancel,
    Abort,
}

impl Step {
    fn input(&self) -> Input<'_> {
        match self {
            Self::Received(bytes) => Input::Received(bytes),
            Self::Tick => Input::Tick,
            Self::Confirm(decision) => Input::Confirm(*decision),
            Self::Extend => Input::ExtendConfirmation { by: Millis(1_000) },
            Self::BookStreamed => Input::BookStreamed,
            Self::StreamFailed => Input::StreamFailed,
            Self::PeerClosed => Input::PeerClosed,
            Self::Cancel => Input::Cancel,
            Self::Abort => Input::Abort,
        }
    }
}

/// Each step is a selector byte, a time-advance byte (in 100 ms), and for `Received` a length
/// byte and that many bytes.
fn inputs(script: &[u8]) -> impl Iterator<Item = (u64, Step)> + '_ {
    core::iter::successors(Some((script, None)), |(rest, _)| {
        next_step(rest).map(|(rest, step)| (rest, Some(step)))
    })
    .filter_map(|(_, step)| step)
}

fn next_step(script: &[u8]) -> Option<(&[u8], (u64, Step))> {
    let (&[selector, advance], rest) = script.split_first_chunk::<2>()?;
    let advance = u64::from(advance) * 100;
    match selector % 10 {
        0 => {
            let (&length, rest) = rest.split_first()?;
            let (bytes, rest) = rest.split_at(usize::from(length).min(rest.len()));
            Some((rest, (advance, Step::Received(bytes.into()))))
        }
        1 => Some((rest, (advance, Step::Tick))),
        2 => Some((rest, (advance, Step::Confirm(Decision::Accept)))),
        3 => Some((rest, (advance, Step::Confirm(Decision::Decline)))),
        4 => Some((rest, (advance, Step::Extend))),
        5 => Some((rest, (advance, Step::BookStreamed))),
        6 => Some((rest, (advance, Step::StreamFailed))),
        7 => Some((rest, (advance, Step::PeerClosed))),
        8 => Some((rest, (advance, Step::Cancel))),
        _ => Some((rest, (advance, Step::Abort))),
    }
}
