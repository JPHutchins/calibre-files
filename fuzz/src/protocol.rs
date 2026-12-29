// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::num::NonZeroU16;

use calibre_files_protocol::{
    Answer, Authentication, Authors, BookCountReply, BookLength, BookUuid, Books, Challenge,
    Confirmation, Decision, DeviceInformationReply, Empty, EndReason, Frame, FrameDecoder,
    FreeSpaceReply, InitializationInfoReply, Input, ListFault, ListedBook, Lpath, Millis, Opcode,
    OutgoingBook, Output, Password, Plan, Replacement, ReplacementQuestion, Session, Timestamp,
    WireMetadata, WireText, announcement, decode_answer, decode_unprompted, parse_hello,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// # Panics
///
/// When feeding the bytes whole and one at a time gives different frames or errors.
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
    match selector % 7 {
        0 => round_trip::<InitializationInfoReply>(&frame),
        1 => round_trip::<DeviceInformationReply>(&frame),
        2 => round_trip::<Empty>(&frame),
        3 => round_trip::<FreeSpaceReply>(&frame),
        4 => round_trip::<BookCountReply>(&frame),
        5 => round_trip::<ListedBook>(&frame),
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

/// # Panics
///
/// When anything but `hello` is answered, or the answer doesn't name the port it was given.
pub fn discovery(input: &[u8]) {
    assert_eq!(parse_hello(input).is_ok(), input == b"hello");
    if let Some(port) = input
        .first_chunk::<2>()
        .and_then(|bytes| NonZeroU16::new(u16::from_be_bytes(*bytes)))
    {
        assert!(announcement(port).ends_with(format!(",{port}").as_bytes()));
    }
}

/// # Panics
///
/// Unless the session ends exactly once, with exactly one outcome per book, or none when it never
/// took the books, never ejects in the
/// same step as book bytes, fails no handshake once the device has identified itself, and says
/// nothing after.
pub fn session(input: &[u8]) {
    let Some((setup, script)) = input.split_first() else {
        return;
    };
    let books = 1 + usize::from(setup & 0b11);
    let planned = Books::new((0..books).map(book).collect()).expect("1 to 4 books");
    let starts_with_them = setup & 0b100_0000 == 0;
    let (session, first) = Session::start(
        plan(*setup, starts_with_them.then(|| planned.clone())),
        Millis(0),
    );
    let (_, _, outputs) = inputs(script)
        .chain([(u64::MAX, Step::Tick), (u64::MAX, Step::PeerClosed)])
        .fold(
            (session, 0_u64, vec![first]),
            |(session, clock, outputs), (advance, step)| {
                let now = clock.saturating_add(advance);
                let (next, step_outputs) = session.handle(Millis(now), step.input(&planned));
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
    let settled = ends.iter().map(|end| end.outcomes.len()).sum::<usize>();
    assert!(settled == books || (settled == 0 && !starts_with_them));
    assert!(
        !(ends
            .iter()
            .any(|end| matches!(end.reason, EndReason::HandshakeFailed(_)))
            && outputs
                .iter()
                .flatten()
                .any(|output| matches!(output, Output::Device(_))))
    );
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
    assert_eq!(outcome_count, settled);
    assert_eq!(
        outcomes,
        (0..u32::try_from(settled).expect("few books")).collect()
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

fn plan(setup: u8, books: Option<Books>) -> Plan {
    Plan {
        books,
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
        replacement: match setup >> 4 & 0b11 {
            0 => Replacement::Always,
            1 => Replacement::Never,
            _ => Replacement::Ask {
                timeout: Millis(120_000),
            },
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

/// Without borrowed bytes, so a script can own them.
enum Step {
    Received(Box<[u8]>),
    Books,
    Tick,
    Confirm(Decision),
    Extend,
    Answer(ReplacementQuestion, Decision),
    BookStreamed,
    StreamFailed,
    PeerClosed,
    Cancel,
    Abort,
}

impl Step {
    fn input<'step>(&'step self, books: &'step Books) -> Input<'step> {
        match self {
            Self::Books => Input::Books(books),
            Self::Received(bytes) => Input::Received(bytes),
            Self::Tick => Input::Tick,
            Self::Confirm(decision) => Input::Confirm(*decision),
            Self::Extend => Input::ExtendConfirmation { by: Millis(1_000) },
            Self::Answer(question, decision) => Input::AnswerReplacement {
                question: *question,
                decision: *decision,
            },
            Self::BookStreamed => Input::BookStreamed,
            Self::StreamFailed => Input::StreamFailed,
            Self::PeerClosed => Input::PeerClosed,
            Self::Cancel => Input::Cancel,
            Self::Abort => Input::Abort,
        }
    }
}

/// Each step is a selector byte, a time-advance byte (in 100 ms), and for `Received` a length
/// byte and that many bytes, or for an answer or a whole reply a byte that chooses it.
fn inputs(script: &[u8]) -> impl Iterator<Item = (u64, Step)> + '_ {
    core::iter::successors(Some((script, None)), |(rest, _)| {
        next_step(rest).map(|(rest, step)| (rest, Some(step)))
    })
    .filter_map(|(_, step)| step)
}

/// The handshake's and the list's replies, which raw bytes seldom make.
fn whole_reply(choice: u8) -> Box<[u8]> {
    const INITIALIZATION_INFO: &str = r#"[0,{"appName":"","acceptedExtensions":["epub","pdf"],"cacheUsesLpaths":true,"canAcceptLibraryInfo":true,"canDeleteMultipleBooks":true,"canReceiveBookBinary":true,"canSendOkToSendbook":true,"canStreamBooks":true,"canStreamMetadata":true,"canUseCachedMetadata":true,"ccVersionNumber":"","coverHeight":1,"deviceKind":"","deviceName":"","extensionPathLengths":{},"passwordHash":"","maxBookContentPacketLen":1,"useUuidFileNames":false,"versionOK":true}]"#;
    const DEVICE_INFORMATION: &str =
        r#"[0,{"device_info":{"device_name":""},"device_version":"","version":""}]"#;

    let number = choice >> 5;
    let uuid = ["00000000-0000-0000-0000-000000000000", "other"][usize::from(choice >> 4 & 1)];
    let reply = match choice % 8 {
        0 => INITIALIZATION_INFO.to_owned(),
        1 => DEVICE_INFORMATION.to_owned(),
        2 => format!(r#"[0,{{"count":{number}}}]"#),
        3 | 4 => format!(r#"[0,{{"uuid":"{uuid}","lpath":"BOOK{number}.epub"}}]"#),
        5 => r#"[20,{"message":""}]"#.to_owned(),
        _ => "[0,{}]".to_owned(),
    };
    [reply.len().to_string(), reply]
        .concat()
        .into_bytes()
        .into()
}

fn question(choice: u8) -> ReplacementQuestion {
    match choice & 0b11 {
        0 => ReplacementQuestion::Replace,
        1 => ReplacementQuestion::SendAnyway {
            fault: ListFault::TooLong,
        },
        2 => ReplacementQuestion::SendAnyway {
            fault: ListFault::Broken,
        },
        _ => ReplacementQuestion::SendAnyway {
            fault: ListFault::Late,
        },
    }
}

fn decision(choice: u8) -> Decision {
    if choice & 0b100 == 0 {
        Decision::Accept
    } else {
        Decision::Decline
    }
}

fn next_step(script: &[u8]) -> Option<(&[u8], (u64, Step))> {
    let (&[selector, advance], rest) = script.split_first_chunk::<2>()?;
    let advance = u64::from(advance) * 100;
    match selector % 13 {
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
        9 => Some((rest, (advance, Step::Abort))),
        10 => {
            let (&choice, rest) = rest.split_first()?;
            Some((
                rest,
                (advance, Step::Answer(question(choice), decision(choice))),
            ))
        }
        11 => Some((rest, (advance, Step::Books))),
        _ => {
            let (&choice, rest) = rest.split_first()?;
            Some((rest, (advance, Step::Received(whole_reply(choice)))))
        }
    }
}
