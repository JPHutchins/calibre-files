// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used)]

mod common;

use calibre_files_protocol::{
    Authentication, BookIndex, BookOutcome, CALIBRE_VERSION, Challenge, Confirmation, Decision,
    DeclineReason, EndReason, Fate, FrameError, FrameLength, HandshakeFailure, Input, InputKind,
    Opcode, Output, Password, Phase, ProtocolTrace, Replacement, SessionError,
};
use common::calibre::{AnyRequest, Field};
use common::driver::{
    FREE_SPACE, INITIALIZATION_INFO, OK, Run, error, initialization_info, plan, sent,
};
use common::listing::{THEIRS, count, fates, listed, opcodes};
use rstest::rstest;

fn is_eject(request: &AnyRequest) -> bool {
    matches!(request, AnyRequest::Noop(args) if args.ejecting == Field::Value(true))
}

fn one_book_through_eject() -> Run {
    Run::start(plan(&["a.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed)
        .reply(50, FREE_SPACE)
        .reply(60, OK)
}

#[test]
fn a_book_goes_out_after_the_handshake_and_ends_completed() {
    let run = one_book_through_eject();
    assert_eq!(
        run.steps
            .iter()
            .map(|step| opcodes(step))
            .collect::<Vec<_>>(),
        [
            vec![Opcode::GetInitializationInfo],
            vec![Opcode::GetDeviceInformation],
            vec![Opcode::SendBook],
            vec![],
            vec![Opcode::FreeSpace],
            vec![Opcode::Noop],
            vec![],
        ]
    );
    assert_eq!(run.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&run), [Fate::Delivered]);
}

#[test]
fn device_information_is_asked_for_in_the_same_step_as_the_initialization_reply() {
    let run = Run::start(plan(&["a.epub"])).reply(10, &initialization_info());
    assert_eq!(opcodes(run.last()), [Opcode::GetDeviceInformation]);
}

#[test]
fn the_initialization_request_advertises_the_calibre_version() {
    let run = Run::start(plan(&["a.epub"]));
    match sent(run.last()).as_slice() {
        [AnyRequest::GetInitializationInfo(args)] => {
            assert_eq!(
                serde_json::to_string(&args.calibre_version).unwrap(),
                serde_json::to_string(&CALIBRE_VERSION).unwrap()
            );
            assert_eq!(args.password_challenge, Field::Absent);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn eject_never_shares_a_step_with_book_bytes() {
    let run = one_book_through_eject();
    run.steps.iter().for_each(|step| {
        let streams = step
            .iter()
            .any(|output| matches!(output, Output::Stream { .. }));
        let ejects = sent(step).iter().any(is_eject);
        assert!(!(streams && ejects));
    });
    let streamed = Run::start(plan(&["a.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed);
    assert!(!sent(streamed.last()).iter().any(is_eject));
}

#[test]
fn eject_waits_for_the_free_space_reply() {
    let before_reply = Run::start(plan(&["a.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed);
    assert_eq!(opcodes(before_reply.last()), [Opcode::FreeSpace]);
    let ticked = before_reply.handle(9_000, Input::Tick);
    assert_eq!(opcodes(ticked.last()), Vec::<Opcode>::new());
    let answered = ticked.reply(9_001, FREE_SPACE);
    assert!(sent(answered.last()).iter().any(is_eject));
}

#[test]
fn a_reply_while_book_bytes_are_streaming_fails_and_the_book_may_be_partial() {
    let run = Run::start(plan(&["a.epub", "b.epub"]))
        .handshake()
        .reply(30, OK)
        .reply(35, FREE_SPACE);
    assert!(
        !run.outputs()
            .flat_map(|output| sent(core::slice::from_ref(output)))
            .any(|request| is_eject(&request))
    );
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::UnexpectedFrame { opcode: 0 })
    );
    assert_eq!(fates(&run), [Fate::PossiblyPartial, Fate::NotSent]);
}

#[test]
fn send_book_always_waits_for_ok_and_carries_the_kept_metadata() {
    let run = Run::start(plan(&["a.epub"])).handshake();
    match sent(run.last()).as_slice() {
        [AnyRequest::SendBook(args)] => {
            assert!(args.wants_send_ok_to_sendbook);
            assert_eq!(args.lpath, "a.epub");
            assert_eq!((args.this_book, args.total_books, args.length), (0, 1, 3));
            let metadata = args.metadata.value().unwrap();
            assert_eq!(metadata.lpath, Field::Value("a.epub".to_owned()));
            assert_eq!(metadata.size, Field::Value(3));
            assert_eq!(metadata.title, Field::Value("Plain Oracle Book".to_owned()));
            assert_eq!(metadata.tags, Field::Value(Box::default()));
            assert_eq!(
                (&metadata.series, &metadata.series_index),
                (&Field::Null, &Field::Null)
            );
            assert_eq!(
                metadata.uuid,
                Field::Value("07070707-0707-0707-0707-070707070707".to_owned())
            );
            assert_eq!(
                metadata.last_modified,
                Field::Value("2026-01-01T00:00:00+00:00".to_owned())
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(
        !run.last()
            .iter()
            .any(|output| matches!(output, Output::Stream { .. }))
    );
}

#[test]
fn the_next_send_book_follows_the_previous_books_bytes_at_once() {
    let run = Run::start(plan(&["a.epub", "b.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed);
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
}

#[test]
fn a_refused_book_is_reported_and_the_next_one_is_sent() {
    let refused = Run::start(plan(&["a.epub", "b.epub"]))
        .handshake()
        .reply(30, &error("Invalid file name"));
    assert_eq!(opcodes(refused.last()), [Opcode::SendBook]);
    assert!(refused.last().contains(&Output::Outcome(BookOutcome {
        book: BookIndex(0),
        fate: Fate::Refused {
            message: (&calibre_files_protocol::PeerText::from("Invalid file name")).into()
        },
    })));
    let run = refused
        .reply(40, OK)
        .handle(50, Input::BookStreamed)
        .reply(60, FREE_SPACE)
        .reply(70, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Completed);
    assert!(matches!(
        fates(&run).as_slice(),
        [Fate::Refused { .. }, Fate::Delivered]
    ));
}

#[test]
fn a_reply_past_its_deadline_ends_the_session() {
    let waiting = Run::start(plan(&["a.epub"])).handle(9_999, Input::Tick);
    assert!(waiting.end().is_none());
    let expired = waiting.handle(10_000, Input::Tick);
    assert_eq!(
        expired.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::ReplyTimeout {
            awaiting: Opcode::GetInitializationInfo
        }))
    );
}

#[test]
fn a_send_book_unanswered_past_its_deadline_leaves_the_book_possibly_partial() {
    let run = Run::start(plan(&["a.epub", "b.epub"]))
        .handshake()
        .handle(10_020, Input::Tick);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::SendBook
        })
    );
    assert_eq!(fates(&run), [Fate::PossiblyPartial, Fate::NotSent]);
}

#[test]
fn every_wait_sets_a_timer_at_its_deadline() {
    let run = Run::start(plan(&["a.epub"]));
    assert!(
        run.last()
            .contains(&Output::Timer(calibre_files_protocol::Millis(10_000)))
    );
    let run = run.reply(10, &initialization_info());
    assert!(
        run.last()
            .contains(&Output::Timer(calibre_files_protocol::Millis(10_010)))
    );
}

#[test]
fn a_book_whose_extension_the_reader_does_not_accept_is_skipped() {
    let run = Run::start(plan(&["a.cbr", "b.epub"])).handshake();
    assert!(run.last().contains(&Output::Outcome(BookOutcome {
        book: BookIndex(0),
        fate: Fate::SkippedUnacceptedExtension,
    })));
    assert!(
        run.last()
            .contains(&Output::Trace(ProtocolTrace::ExtensionNotAccepted {
                book: BookIndex(0)
            }))
    );
    match sent(run.last()).as_slice() {
        [AnyRequest::SendBook(args)] => {
            assert_eq!((args.lpath.as_str(), args.this_book), ("b.epub", 0));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn accepted_extensions_match_without_regard_to_case() {
    let run = Run::start(plan(&["a.EPUB"])).handshake();
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
}

#[test]
fn when_no_book_is_accepted_the_session_still_ends_through_the_barrier() {
    let run = Run::start(plan(&["a.cbr"])).handshake();
    assert_eq!(opcodes(run.last()), [Opcode::FreeSpace]);
    let run = run.reply(30, FREE_SPACE).reply(40, OK);
    assert_eq!(fates(&run), [Fate::SkippedUnacceptedExtension]);
}

#[rstest]
#[case::before_the_next_book(&["a.epub", "b.epub"], OK, Opcode::SendBook, &[Fate::PossiblyPartial, Fate::PossiblyPartial])]
#[case::after_the_last_book(&["a.epub"], FREE_SPACE, Opcode::FreeSpace, &[Fate::PossiblyPartial])]
fn the_first_reply_after_a_book_may_take_two_minutes(
    #[case] lpaths: &[&str],
    #[case] reply: &str,
    #[case] awaiting: Opcode,
    #[case] lost: &[Fate],
) {
    let written = || {
        Run::start(plan(lpaths))
            .handshake()
            .reply(30, OK)
            .handle(40, Input::BookStreamed)
            .handle(120_039, Input::Tick)
    };
    let answered = written().reply(120_039, reply);
    assert!(answered.last().contains(&Output::Outcome(BookOutcome {
        book: BookIndex(0),
        fate: Fate::Delivered
    })));
    assert!(answered.end().is_none());
    let ended = written().handle(120_040, Input::Tick);
    assert_eq!(
        ended.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout { awaiting })
    );
    assert_eq!(fates(&ended), lost);
}

#[test]
fn a_reply_that_follows_no_written_book_still_has_ten_seconds() {
    let refused = |run: Run| run.reply(30, &error("no"));
    for run in [
        refused(Run::start(plan(&["a.epub", "b.epub"])).handshake()),
        refused(Run::start(plan(&["a.epub"])).handshake()),
        Run::start(plan(&["a.cbr"]))
            .handshake()
            .handle(30, Input::Tick),
    ] {
        assert!(run.end().is_none());
        assert!(matches!(
            run.handle(10_030, Input::Tick).end().unwrap().reason,
            EndReason::Failed(SessionError::ReplyTimeout { .. })
        ));
    }
}

fn password_plan(password: &str) -> calibre_files_protocol::Plan {
    calibre_files_protocol::Plan {
        authentication: Authentication::Password {
            password: Password::new(password).unwrap(),
            challenge: Challenge::new("1234567890").unwrap(),
        },
        ..plan(&["a.epub"])
    }
}

fn hashed_initialization_info() -> String {
    format!("[0,{INITIALIZATION_INFO}]").replace(
        r#""passwordHash":"""#,
        r#""passwordHash":"0e4963336504d03e5998891967c12b4f155377cf""#,
    )
}

#[test]
fn a_password_mismatch_tells_the_reader_and_fails_the_handshake() {
    let run =
        Run::start(password_plan("not-the-password")).reply(10, &hashed_initialization_info());
    match sent(run.last()).as_slice() {
        [AnyRequest::DisplayMessage(args)] => assert_eq!(args.message_kind, 1),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::PasswordMismatch)
    );
    assert_eq!(fates(&run), [Fate::NotSent]);
}

#[test]
fn the_right_password_proceeds_and_the_challenge_is_sent() {
    let run = Run::start(password_plan("oracle-password"));
    match sent(run.last()).as_slice() {
        [AnyRequest::GetInitializationInfo(args)] => {
            assert_eq!(
                args.password_challenge,
                Field::Value("1234567890".to_owned())
            );
        }
        other => panic!("{other:?}"),
    }
    let run = run.reply(10, &hashed_initialization_info());
    assert_eq!(opcodes(run.last()), [Opcode::GetDeviceInformation]);
    assert!(
        run.last()
            .contains(&Output::Trace(ProtocolTrace::PasswordVerified))
    );
}

#[test]
fn traces_never_carry_the_password_challenge_or_hash() {
    let run = Run::start(password_plan("oracle-password")).reply(10, &hashed_initialization_info());
    let rejected =
        Run::start(password_plan("wrong-password")).reply(10, &hashed_initialization_info());
    run.outputs()
        .chain(rejected.outputs())
        .filter(|output| !matches!(output, Output::Send(_)))
        .map(|output| format!("{output:?}"))
        .for_each(|shown| {
            for secret in [
                "oracle-password",
                "wrong-password",
                "1234567890",
                "0e4963336504",
            ] {
                assert!(!shown.contains(secret), "{shown}");
            }
        });
}

#[test]
fn an_oversized_frame_fails_the_handshake() {
    let run = Run::start(plan(&["a.epub"])).handle(10, Input::Received(b"65537["));
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::Frame(
            FrameError::TooLarge {
                length: FrameLength::MAX + 1
            }
        )))
    );
}

#[test]
fn a_seven_digit_length_prefix_fails_the_handshake() {
    let run = Run::start(plan(&["a.epub"])).handle(10, Input::Received(b"0000001"));
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::Frame(
            FrameError::PrefixTooLong { digits: 7 }
        )))
    );
}

#[test]
fn an_unknown_reply_field_is_skipped_and_traced_by_name() {
    let run = Run::start(plan(&["a.epub"])).reply(
        10,
        &initialization_info().replace(
            r#""versionOK":true}"#,
            r#""versionOK":true,"isNew":{"deep":[1]}}"#,
        ),
    );
    assert_eq!(opcodes(run.last()), [Opcode::GetDeviceInformation]);
    assert!(run.last().iter().any(|output| matches!(
        output,
        Output::Trace(ProtocolTrace::UnknownFields { opcode: 0, names, count: 1 })
            if names.iter().map(calibre_files_protocol::FieldName::as_str).eq(["1.isNew"])
    )));
}

#[test]
fn a_refused_initialization_fails_the_handshake_with_the_sanitized_message() {
    let run = Run::start(plan(&["a.epub"])).reply(10, &error("busy\\u001b[2J"));
    assert!(matches!(
        &run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Refused { message }) if message.as_str() == "busy"
    ));
}

#[test]
fn the_device_is_identified_in_sanitized_form() {
    let run = Run::start(plan(&["a.epub"])).handshake();
    assert!(run.outputs().any(|output| matches!(
        output,
        Output::Device(device) if device.name.as_str() == "KOReader (Linux)" && device.app_version.as_str() == "v2026.07.1"
    )));
}

#[test]
fn the_readers_parting_noop_is_traced_and_a_close_after_the_eject_completes() {
    let run = Run::start(plan(&["a.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed)
        .reply(50, FREE_SPACE)
        .reply(55, "[12,{}]");
    assert!(
        run.last()
            .contains(&Output::Trace(ProtocolTrace::ClientNoop))
    );
    let run = run.handle(60, Input::PeerClosed);
    assert_eq!(run.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&run), [Fate::Delivered]);
}

#[test]
fn an_unanswered_eject_is_a_timeout_but_the_book_stays_delivered() {
    let run = Run::start(plan(&["a.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed)
        .reply(50, FREE_SPACE)
        .handle(10_050, Input::Tick);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop
        })
    );
    assert_eq!(fates(&run), [Fate::Delivered]);
}

#[test]
fn a_failed_stream_ends_the_session_with_the_book_possibly_partial() {
    let run = Run::start(plan(&["a.epub", "b.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(35, Input::StreamFailed);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::StreamFailed)
    );
    assert_eq!(fates(&run), [Fate::PossiblyPartial, Fate::NotSent]);
}

#[test]
fn input_out_of_order_is_a_typed_failure() {
    let run = Run::start(plan(&["a.epub"])).handle(5, Input::BookStreamed);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::OutOfOrderInput {
            input: InputKind::BookStreamed
        }))
    );
}

#[test]
fn an_ended_session_ignores_everything() {
    let ended = one_book_through_eject();
    let after = ended
        .handle(70, Input::Received(b"6[0,{}]"))
        .handle(80, Input::Tick);
    assert_eq!(after.last(), []);
    assert_eq!(
        after
            .outputs()
            .filter(|output| matches!(output, Output::End(_)))
            .count(),
        1
    );
}

fn confirming() -> Run {
    Run::start(calibre_files_protocol::Plan {
        confirmation: Confirmation::Ask {
            timeout: calibre_files_protocol::CONFIRMATION_TIMEOUT,
        },
        ..plan(&["a.epub"])
    })
    .handshake()
}

#[test]
fn asking_for_confirmation_waits_with_a_deadline_and_sends_nothing() {
    let run = confirming();
    assert_eq!(opcodes(run.last()), Vec::<Opcode>::new());
    assert!(run.last().contains(&Output::AwaitingConfirmation {
        until: Some(calibre_files_protocol::Millis(120_020))
    }));
    assert!(
        run.last()
            .contains(&Output::Timer(calibre_files_protocol::Millis(5_020)))
    );
}

#[test]
fn keepalives_go_out_one_at_a_time_five_seconds_after_each_reply() {
    let first = confirming().handle(5_020, Input::Tick);
    assert_eq!(opcodes(first.last()), [Opcode::Noop]);
    assert!(sent(first.last()).iter().all(|request| !is_eject(request)));
    let still_owed = first.handle(12_000, Input::Tick);
    assert_eq!(opcodes(still_owed.last()), Vec::<Opcode>::new());
    let answered = still_owed.reply(13_000, OK);
    assert!(
        answered
            .last()
            .contains(&Output::Timer(calibre_files_protocol::Millis(18_000)))
    );
    let early = answered.handle(17_999, Input::Tick);
    assert_eq!(opcodes(early.last()), Vec::<Opcode>::new());
    let second = early.handle(18_000, Input::Tick);
    assert_eq!(opcodes(second.last()), [Opcode::Noop]);
}

#[test]
fn an_unanswered_keepalive_times_out() {
    let run = confirming()
        .handle(5_020, Input::Tick)
        .handle(15_020, Input::Tick);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop
        })
    );
}

#[test]
fn accepting_sends_the_first_book() {
    let run = confirming().handle(1_000, Input::Confirm(Decision::Accept));
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
}

#[test]
fn accepting_while_a_keepalive_is_owed_waits_for_its_reply() {
    let run = confirming()
        .handle(5_020, Input::Tick)
        .handle(5_500, Input::Confirm(Decision::Accept));
    assert_eq!(opcodes(run.last()), Vec::<Opcode>::new());
    let run = run.reply(6_000, OK);
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
}

#[test]
fn declining_ejects_the_reader_and_ends_with_nothing_sent() {
    let declined = confirming().handle(1_000, Input::Confirm(Decision::Decline));
    assert!(sent(declined.last()).iter().any(is_eject));
    assert!(declined.end().is_none());
    let run = declined.reply(1_100, OK);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Declined(DeclineReason::User)
    );
    assert_eq!(fates(&run), [Fate::NotSent]);
}

#[test]
fn an_unanswered_confirmation_declines_by_timeout() {
    let run = core::iter::successors(Some(5_020_u64), |due| Some(due + 5_001))
        .take_while(|due| due + 1 < 120_020)
        .fold(confirming(), |run, due| {
            run.handle(due, Input::Tick).reply(due + 1, OK)
        });
    assert!(run.end().is_none());
    let timed_out = run.handle(120_020, Input::Tick);
    assert!(sent(timed_out.last()).iter().any(is_eject));
    let run = timed_out.reply(120_030, OK);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Declined(DeclineReason::Timeout)
    );
}

#[test]
fn extending_the_confirmation_moves_its_deadline() {
    let run = confirming().handle(
        1_000,
        Input::ExtendConfirmation {
            by: calibre_files_protocol::Millis(60_000),
        },
    );
    assert!(run.last().contains(&Output::AwaitingConfirmation {
        until: Some(calibre_files_protocol::Millis(180_020))
    }));
}

#[test]
fn confirming_without_being_asked_is_out_of_order() {
    let run = Run::start(plan(&["a.epub"]))
        .handshake()
        .handle(25, Input::Confirm(Decision::Accept));
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::OutOfOrderInput {
            input: InputKind::Confirm
        })
    );
}

#[test]
fn the_device_reply_must_be_what_was_asked_for() {
    let run = Run::start(plan(&["a.epub"]))
        .reply(10, &initialization_info())
        .reply(20, FREE_SPACE);
    assert!(matches!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::Decode {
            awaiting: Some(Opcode::GetDeviceInformation),
            ..
        }))
    ));
}

#[test]
fn a_book_in_a_series_sends_its_name_and_index() {
    let book = calibre_files_protocol::OutgoingBook {
        metadata: calibre_files_protocol::WireMetadata {
            series: Some(calibre_files_protocol::Series {
                name: calibre_files_protocol::WireText::new("Oracle Séries").unwrap(),
                index: calibre_files_protocol::SeriesIndex::new(2.5).unwrap(),
            }),
            ..common::driver::book("a.epub", 3).metadata
        },
        ..common::driver::book("a.epub", 3)
    };
    let run = Run::start(calibre_files_protocol::Plan {
        books: Some(calibre_files_protocol::Books::new(Box::new([book])).unwrap()),
        ..plan(&["a.epub"])
    })
    .handshake();
    match sent(run.last()).as_slice() {
        [AnyRequest::SendBook(args)] => {
            let metadata = args.metadata.value().unwrap();
            assert_eq!(metadata.series, Field::Value("Oracle Séries".to_owned()));
            assert_eq!(metadata.series_index, Field::Value(2.5));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn written_bytes_count_as_delivered_only_once_the_reader_answers_past_them() {
    let streamed = Run::start(plan(&["a.epub", "b.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed);
    assert!(
        !streamed
            .last()
            .iter()
            .any(|output| matches!(output, Output::Outcome(_)))
    );
    let answered = streamed.reply(50, OK);
    assert!(answered.last().contains(&Output::Outcome(BookOutcome {
        book: BookIndex(0),
        fate: Fate::Delivered,
    })));
}

#[test]
fn a_close_before_the_barrier_reply_leaves_the_written_book_possibly_partial() {
    let run = Run::start(plan(&["a.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed)
        .handle(50, Input::PeerClosed);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::PeerClosed {
            awaiting: Some(Opcode::FreeSpace)
        })
    );
    assert_eq!(fates(&run), [Fate::PossiblyPartial]);
    assert_eq!(
        run.outputs()
            .filter(|output| matches!(output, Output::Outcome(_)))
            .count(),
        1
    );
}

#[test]
fn a_late_confirmation_input_after_accepting_is_ignored() {
    let run = confirming()
        .handle(1_000, Input::Confirm(Decision::Accept))
        .handle(
            1_001,
            Input::ExtendConfirmation {
                by: calibre_files_protocol::Millis(1),
            },
        )
        .handle(1_002, Input::Confirm(Decision::Accept));
    assert!(run.end().is_none());
    assert_eq!(run.last(), []);
}

#[test]
fn one_stale_reply_before_the_initialization_reply_is_set_aside() {
    let run = Run::start(plan(&["a.epub"])).reply(5, OK);
    assert!(run.end().is_none());
    assert!(
        run.last()
            .contains(&Output::Trace(ProtocolTrace::StaleReplyDiscarded))
    );
    assert_eq!(opcodes(run.last()), Vec::<Opcode>::new());
    let run = run.reply(10, &initialization_info());
    assert_eq!(opcodes(run.last()), [Opcode::GetDeviceInformation]);
}

#[test]
fn a_second_stale_reply_fails_the_handshake() {
    let run = Run::start(plan(&["a.epub"])).reply(5, OK).reply(6, OK);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::RepeatedStaleReply))
    );
}

#[test]
fn a_stale_reply_does_not_extend_the_initialization_deadline() {
    let run = Run::start(plan(&["a.epub"]))
        .reply(5_000, OK)
        .handle(10_000, Input::Tick);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::ReplyTimeout {
            awaiting: Opcode::GetInitializationInfo
        }))
    );
}

#[test]
fn declining_while_a_keepalive_is_owed_ejects_after_its_reply() {
    let run = confirming()
        .handle(5_020, Input::Tick)
        .handle(5_500, Input::Confirm(Decision::Decline));
    assert_eq!(opcodes(run.last()), Vec::<Opcode>::new());
    let run = run.reply(6_000, OK);
    assert!(sent(run.last()).iter().any(is_eject));
    let run = run.reply(6_100, OK);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Declined(DeclineReason::User)
    );
}

#[test]
fn cancelling_while_confirming_ejects_the_reader() {
    let run = confirming().handle(1_000, Input::Cancel);
    assert!(sent(run.last()).iter().any(is_eject));
    let run = run.handle(1_100, Input::PeerClosed);
    assert_eq!(run.end().unwrap().reason, EndReason::Cancelled);
    assert_eq!(fates(&run), [Fate::NotSent]);
}

#[test]
fn cancelling_during_the_handshake_ejects_after_the_owed_reply() {
    let run = Run::start(plan(&["a.epub"]))
        .reply(10, &initialization_info())
        .handle(15, Input::Cancel);
    assert_eq!(opcodes(run.last()), Vec::<Opcode>::new());
    let run = run.reply(20, common::driver::DEVICE_INFORMATION);
    assert!(sent(run.last()).iter().any(is_eject));
    let run = run.reply(30, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Cancelled);
}

fn every_book_through() -> Run {
    Run::start(plan(&["a.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed)
}

fn cancel_changes_nothing(run: Run) -> Run {
    let cancelled = run.handle(55, Input::Cancel);
    assert_eq!(opcodes(cancelled.last()), Vec::<Opcode>::new());
    assert!(
        cancelled
            .last()
            .contains(&Output::Trace(ProtocolTrace::CancelAfterBooks))
    );
    cancelled
}

#[test]
fn a_cancel_at_the_barrier_with_every_book_through_changes_nothing() {
    let barrier = cancel_changes_nothing(every_book_through()).reply(60, FREE_SPACE);
    assert!(sent(barrier.last()).iter().any(is_eject));
    let run = barrier.reply(70, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&run), [Fate::Delivered]);
}

#[test]
fn a_cancel_awaiting_the_eject_reply_with_every_book_through_changes_nothing() {
    let run = cancel_changes_nothing(every_book_through().reply(50, FREE_SPACE)).reply(60, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&run), [Fate::Delivered]);
}

#[rstest]
#[case::reader_closes(Input::PeerClosed, SessionError::PeerClosed { awaiting: Some(Opcode::FreeSpace) })]
#[case::deadline(Input::Tick, SessionError::ReplyTimeout { awaiting: Opcode::FreeSpace })]
fn losing_the_reader_after_a_cancel_that_changed_nothing_still_fails(
    #[case] lost: Input<'static>,
    #[case] error: SessionError,
) {
    let run = cancel_changes_nothing(every_book_through()).handle(10_000_000, lost);
    assert_eq!(run.end().unwrap().reason, EndReason::Failed(error));
    assert_eq!(fates(&run), [Fate::PossiblyPartial]);
}

#[test]
fn a_cancel_awaiting_the_last_books_send_ok_changes_nothing() {
    let run = cancel_changes_nothing(Run::start(plan(&["a.epub"])).handshake())
        .reply(60, OK)
        .handle(70, Input::BookStreamed);
    assert_eq!(opcodes(run.last()), [Opcode::FreeSpace]);
    let run = run.reply(80, FREE_SPACE).reply(90, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&run), [Fate::Delivered]);
}

#[test]
fn a_cancel_while_streaming_the_last_accepted_book_keeps_later_skips() {
    let run = cancel_changes_nothing(
        Run::start(plan(&["a.epub", "b.cbr"]))
            .handshake()
            .reply(30, OK),
    )
    .handle(60, Input::BookStreamed);
    assert!(run.last().contains(&Output::Outcome(BookOutcome {
        book: BookIndex(1),
        fate: Fate::SkippedUnacceptedExtension,
    })));
    let run = run.reply(70, FREE_SPACE).reply(80, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Completed);
    assert_eq!(
        fates(&run),
        [Fate::Delivered, Fate::SkippedUnacceptedExtension]
    );
}

#[test]
fn an_abort_after_a_cancel_that_changed_nothing_still_ends_at_once() {
    let run = cancel_changes_nothing(Run::start(plan(&["a.epub"])).handshake().reply(30, OK))
        .handle(60, Input::Abort);
    assert!(!sent(run.last()).iter().any(is_eject));
    assert_eq!(run.end().unwrap().reason, EndReason::Aborted);
    assert_eq!(fates(&run), [Fate::PossiblyPartial]);
}

#[test]
fn a_cancel_during_a_book_with_more_to_send_still_cancels() {
    let run = Run::start(plan(&["a.epub", "b.cbr", "c.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(35, Input::Cancel);
    assert!(
        !run.last()
            .contains(&Output::Trace(ProtocolTrace::CancelAfterBooks))
    );
}

fn closes_through_the_barrier(run: Run, now: u64) -> Run {
    let barrier = run.reply(now, FREE_SPACE);
    assert!(sent(barrier.last()).iter().any(is_eject));
    let run = barrier.reply(now.saturating_add(10), OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Cancelled);
    run
}

#[test]
fn cancelling_while_waiting_for_send_ok_finishes_that_book_and_sends_no_more() {
    let streaming = Run::start(plan(&["a.epub", "b.epub"]))
        .handshake()
        .handle(25, Input::Cancel)
        .reply(30, OK);
    assert!(
        streaming
            .last()
            .iter()
            .any(|output| matches!(output, Output::Stream { .. }))
    );
    let streamed = streaming.handle(40, Input::BookStreamed);
    assert_eq!(opcodes(streamed.last()), [Opcode::FreeSpace]);
    let run = closes_through_the_barrier(streamed, 50);
    assert_eq!(fates(&run), [Fate::Delivered, Fate::NotSent]);
}

#[test]
fn cancelling_while_waiting_for_send_ok_then_a_refusal_closes_through_the_barrier() {
    let refused = Run::start(plan(&["a.epub", "b.epub"]))
        .handshake()
        .handle(25, Input::Cancel)
        .reply(30, &error("no"));
    assert_eq!(opcodes(refused.last()), [Opcode::FreeSpace]);
    let run = closes_through_the_barrier(refused, 40);
    assert!(matches!(
        fates(&run).as_slice(),
        [Fate::Refused { .. }, Fate::NotSent]
    ));
}

#[test]
fn cancelling_mid_stream_finishes_that_book_and_sends_no_more() {
    let streamed = Run::start(plan(&["a.epub", "b.epub", "c.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(35, Input::Cancel)
        .handle(40, Input::BookStreamed);
    assert_eq!(opcodes(streamed.last()), [Opcode::FreeSpace]);
    let run = closes_through_the_barrier(streamed, 50);
    assert_eq!(fates(&run), [Fate::Delivered, Fate::NotSent, Fate::NotSent]);
}

#[test]
fn cancelling_before_the_initialization_reply_ejects_after_it() {
    let run = Run::start(plan(&["a.epub"])).handle(5, Input::Cancel);
    assert_eq!(opcodes(run.last()), Vec::<Opcode>::new());
    let run = run.reply(10, &initialization_info());
    assert!(sent(run.last()).iter().any(is_eject));
    let run = run.reply(20, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Cancelled);
}

#[test]
fn cancelling_while_draining_ejects_after_the_keepalive_reply() {
    let run = confirming()
        .handle(5_020, Input::Tick)
        .handle(5_500, Input::Confirm(Decision::Accept))
        .handle(5_600, Input::Cancel)
        .reply(6_000, OK);
    assert!(sent(run.last()).iter().any(is_eject));
    let run = run.reply(6_100, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Cancelled);
    assert_eq!(fates(&run), [Fate::NotSent]);
}

fn cancelled(run: Run) -> Run {
    run.handle(1_000_000, Input::Cancel)
}

#[rstest]
#[case::awaiting_initialization(Run::start(plan(&["a.epub", "b.epub"])), &[Fate::NotSent, Fate::NotSent])]
#[case::closing_in_the_handshake(cancelled(Run::start(plan(&["a.epub"])).reply(10, &initialization_info())), &[Fate::NotSent])]
#[case::confirming(confirming(), &[Fate::NotSent])]
#[case::awaiting_send_ok(Run::start(plan(&["a.epub", "b.epub"])).handshake(), &[Fate::PossiblyPartial, Fate::NotSent])]
#[case::streaming(Run::start(plan(&["a.epub", "b.epub"])).handshake().reply(30, OK), &[Fate::PossiblyPartial, Fate::NotSent])]
#[case::streaming_after_a_cancel(cancelled(Run::start(plan(&["a.epub", "b.epub"])).handshake().reply(30, OK)), &[Fate::PossiblyPartial, Fate::NotSent])]
#[case::written_but_unanswered(Run::start(plan(&["a.epub"])).handshake().reply(30, OK).handle(40, Input::BookStreamed), &[Fate::PossiblyPartial])]
#[case::awaiting_the_eject_reply(Run::start(plan(&["a.epub"])).handshake().reply(30, OK).handle(40, Input::BookStreamed).reply(50, FREE_SPACE), &[Fate::Delivered])]
fn aborting_ends_at_once_without_an_eject(#[case] run: Run, #[case] expected: &[Fate]) {
    let aborted = run.handle(2_000_000, Input::Abort);
    assert!(!sent(aborted.last()).iter().any(is_eject));
    assert_eq!(aborted.end().unwrap().reason, EndReason::Aborted);
    assert_eq!(fates(&aborted), expected);
}

#[rstest]
#[case::closing_awaiting_initialization(Run::start(plan(&["a.epub"])).handle(5, Input::Cancel), EndReason::Cancelled, Opcode::GetInitializationInfo, &[Fate::NotSent])]
#[case::closing_awaiting_device_information(Run::start(plan(&["a.epub"])).reply(10, &initialization_info()).handle(15, Input::Cancel), EndReason::Cancelled, Opcode::GetDeviceInformation, &[Fate::NotSent])]
#[case::closing_after_a_decline_while_a_keepalive_is_owed(confirming().handle(5_020, Input::Tick).handle(5_500, Input::Confirm(Decision::Decline)), EndReason::Declined(DeclineReason::User), Opcode::Noop, &[Fate::NotSent])]
#[case::closing_while_draining(confirming().handle(5_020, Input::Tick).handle(5_500, Input::Confirm(Decision::Accept)).handle(5_600, Input::Cancel), EndReason::Cancelled, Opcode::Noop, &[Fate::NotSent])]
#[case::awaiting_the_eject_reply_after_a_cancel(confirming().handle(1_000, Input::Cancel), EndReason::Cancelled, Opcode::Noop, &[Fate::NotSent])]
#[case::awaiting_the_eject_reply_after_a_decline(confirming().handle(1_000, Input::Confirm(Decision::Decline)), EndReason::Declined(DeclineReason::User), Opcode::Noop, &[Fate::NotSent])]
#[case::awaiting_the_barrier_after_a_mid_book_cancel(Run::start(plan(&["a.epub", "b.epub"])).handshake().reply(30, OK).handle(35, Input::Cancel).handle(40, Input::BookStreamed), EndReason::Cancelled, Opcode::FreeSpace, &[Fate::PossiblyPartial, Fate::NotSent])]
#[case::awaiting_the_eject_reply_after_a_mid_book_cancel(Run::start(plan(&["a.epub", "b.epub"])).handshake().reply(30, OK).handle(35, Input::Cancel).handle(40, Input::BookStreamed).reply(50, FREE_SPACE), EndReason::Cancelled, Opcode::Noop, &[Fate::Delivered, Fate::NotSent])]
fn once_the_user_has_stopped_losing_the_reader_ends_for_the_users_reason(
    #[case] run: Run,
    #[case] reason: EndReason,
    #[case] awaiting: Opcode,
    #[case] expected: &[Fate],
    #[values(Input::PeerClosed, Input::Tick)] lost: Input<'static>,
) {
    let ended = run.handle(10_000_000, lost);
    assert!(
        ended
            .last()
            .contains(&Output::Trace(ProtocolTrace::ErrorWhileClosing {
                error: match lost {
                    Input::PeerClosed => SessionError::PeerClosed {
                        awaiting: Some(awaiting)
                    },
                    _ => SessionError::ReplyTimeout { awaiting },
                }
            }))
    );
    assert_eq!(ended.end().unwrap().reason, reason);
    assert_eq!(fates(&ended), expected);
}

const ASK: Replacement = Replacement::Ask {
    timeout: calibre_files_protocol::Millis(60_000),
};

fn asked_for_the_list(replacement: Replacement) -> Run {
    Run::start(calibre_files_protocol::Plan {
        replacement,
        ..plan(&["a.epub"])
    })
    .handshake()
}

fn phase(run: &Run) -> Option<Phase> {
    run.outputs()
        .filter_map(|output| match output {
            Output::Trace(ProtocolTrace::PhaseChanged { to, .. }) => Some(*to),
            _ => None,
        })
        .last()
}

#[rstest]
#[case::confirming(confirming(), Phase::Confirming)]
#[case::confirming_while_a_keepalive_is_owed(confirming().handle(5_020, Input::Tick), Phase::Confirming)]
#[case::draining(confirming().handle(5_020, Input::Tick).handle(5_500, Input::Confirm(Decision::Accept)), Phase::Draining)]
#[case::closing(confirming().handle(5_020, Input::Tick).handle(5_500, Input::Confirm(Decision::Decline)), Phase::Closing)]
#[case::awaiting_the_book_count(asked_for_the_list(ASK), Phase::AwaitingBookCount)]
#[case::awaiting_the_book_count_replacing_nothing(
    asked_for_the_list(Replacement::Never),
    Phase::AwaitingBookCount
)]
#[case::reading_the_list(asked_for_the_list(ASK).reply(30, &count(2)), Phase::ReadingList)]
#[case::reading_the_list_replacing_nothing(asked_for_the_list(Replacement::Never).reply(30, &count(2)), Phase::ReadingList)]
#[case::asking_to_replace(asked_for_the_list(ASK).reply(30, &count(1)).reply(40, &listed("a.epub", THEIRS)), Phase::Asking)]
#[case::asking_to_send_anyway(asked_for_the_list(ASK).reply(30, &count(3)).reply(40, r#"[0,"a.epub"]"#), Phase::Asking)]
#[case::draining_the_list(asked_for_the_list(ASK).handle(30, Input::Cancel), Phase::DrainingList)]
#[case::draining_the_list_replacing_nothing(asked_for_the_list(Replacement::Never).handle(30, Input::Cancel), Phase::DrainingList)]
#[case::awaiting_send_ok(Run::start(plan(&["a.epub"])).handshake(), Phase::AwaitingSendOk)]
#[case::streaming(Run::start(plan(&["a.epub"])).handshake().reply(30, OK), Phase::Streaming)]
#[case::awaiting_free_space(Run::start(plan(&["a.epub"])).handshake().reply(30, OK).handle(40, Input::BookStreamed), Phase::AwaitingFreeSpace)]
#[case::awaiting_the_eject_reply(Run::start(plan(&["a.epub"])).handshake().reply(30, OK).handle(40, Input::BookStreamed).reply(50, FREE_SPACE), Phase::AwaitingEjectReply)]
fn no_handshake_fails_once_the_reader_has_identified_itself(
    #[case] run: Run,
    #[case] reached: Phase,
    #[values(
        Input::PeerClosed,
        Input::StreamFailed,
        Input::BookStreamed,
        Input::Abort,
        Input::Received(b"not a frame"),
        Input::Received(br#"26[20,{"message":"refused"}]"#)
    )]
    failure: Input<'static>,
) {
    assert_eq!(phase(&run), Some(reached));
    assert!(
        run.outputs()
            .any(|output| matches!(output, Output::Device(_)))
    );
    let ended = run
        .handle(1_000_000, failure)
        .handle(2_000_000, Input::Tick)
        .handle(3_000_000, Input::PeerClosed);
    let reason = &ended.end().unwrap().reason;
    assert!(
        !matches!(reason, EndReason::HandshakeFailed(_)),
        "{reason:?}"
    );
}

#[test]
fn a_stale_reply_while_closing_in_the_handshake_is_set_aside_before_the_eject() {
    let run = Run::start(plan(&["a.epub"]))
        .handle(5, Input::Cancel)
        .reply(8, OK);
    assert!(
        run.last()
            .contains(&Output::Trace(ProtocolTrace::StaleReplyDiscarded))
    );
    assert_eq!(opcodes(run.last()), Vec::<Opcode>::new());
    let run = run.reply(10, &initialization_info());
    assert!(sent(run.last()).iter().any(is_eject));
    let run = run.reply(20, OK);
    assert_eq!(run.end().unwrap().reason, EndReason::Cancelled);
}

#[test]
fn a_reply_owed_while_closing_the_handshake_that_does_not_decode_fails_the_handshake() {
    let run = Run::start(plan(&["a.epub"]))
        .reply(10, &initialization_info())
        .handle(15, Input::Cancel)
        .reply(20, r#"[0,{"device_info":7}]"#);
    assert!(!sent(run.last()).iter().any(is_eject));
    assert!(matches!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::Decode {
            awaiting: Some(Opcode::GetDeviceInformation),
            ..
        }))
    ));
}

#[test]
fn a_second_stale_reply_while_closing_the_handshake_fails_the_handshake() {
    let run = Run::start(plan(&["a.epub"]))
        .handle(5, Input::Cancel)
        .reply(8, OK)
        .reply(9, OK);
    assert!(!sent(run.last()).iter().any(is_eject));
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::HandshakeFailed(HandshakeFailure::Protocol(SessionError::RepeatedStaleReply))
    );
}

#[rstest]
#[case::after_a_cancel(confirming().handle(1_000, Input::Cancel), EndReason::Cancelled)]
#[case::after_a_decline(confirming().handle(1_000, Input::Confirm(Decision::Decline)), EndReason::Declined(DeclineReason::User))]
#[case::after_a_mid_book_cancel(Run::start(plan(&["a.epub", "b.epub"])).handshake().reply(30, OK).handle(35, Input::Cancel).handle(40, Input::BookStreamed).reply(50, FREE_SPACE), EndReason::Cancelled)]
fn a_failed_eject_reply_after_the_user_stopped_ends_for_the_users_reason(
    #[case] run: Run,
    #[case] reason: EndReason,
    #[values("refused", "undecodable")] reply: &str,
) {
    let ended = run.reply(
        2_000,
        &match reply {
            "refused" => error("no"),
            _ => "[0,7]".to_owned(),
        },
    );
    assert_eq!(ended.end().unwrap().reason, reason);
    assert!(ended.last().iter().any(|output| matches!(
        output,
        Output::Trace(ProtocolTrace::ErrorWhileClosing {
            error: SessionError::Refused {
                awaiting: Opcode::Noop,
                ..
            } | SessionError::Decode {
                awaiting: Some(Opcode::Noop),
                ..
            }
        })
    )));
}

#[test]
fn a_refused_eject_after_every_book_still_fails() {
    let run = Run::start(plan(&["a.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(40, Input::BookStreamed)
        .reply(50, FREE_SPACE)
        .reply(60, &error("no"));
    assert!(matches!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::Refused {
            awaiting: Opcode::Noop,
            ..
        })
    ));
}

#[test]
fn books_after_a_graceful_cancel_are_not_sent_even_if_unaccepted() {
    let run = Run::start(plan(&["a.epub", "b.cbr", "c.epub"]))
        .handshake()
        .reply(30, OK)
        .handle(35, Input::Cancel)
        .handle(40, Input::BookStreamed);
    assert!(!run.outputs().any(|output| matches!(
        output,
        Output::Trace(ProtocolTrace::ExtensionNotAccepted { .. })
    )));
    let run = closes_through_the_barrier(run, 50);
    assert_eq!(fates(&run), [Fate::Delivered, Fate::NotSent, Fate::NotSent]);
}

#[test]
fn a_cancel_after_a_decline_keeps_the_decline() {
    let run = confirming()
        .handle(5_020, Input::Tick)
        .handle(5_500, Input::Confirm(Decision::Decline))
        .handle(5_600, Input::Cancel)
        .reply(6_000, OK);
    assert!(sent(run.last()).iter().any(is_eject));
    let run = run.reply(6_100, OK);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Declined(DeclineReason::User)
    );
}

#[rstest]
#[case::awaiting_send_ok_closed(Run::start(plan(&["a.epub", "b.epub"])).handshake().handle(25, Input::Cancel), Input::PeerClosed, SessionError::PeerClosed { awaiting: Some(Opcode::SendBook) })]
#[case::awaiting_send_ok_deadline(Run::start(plan(&["a.epub", "b.epub"])).handshake().handle(25, Input::Cancel), Input::Tick, SessionError::ReplyTimeout { awaiting: Opcode::SendBook })]
#[case::streaming_closed(Run::start(plan(&["a.epub", "b.epub"])).handshake().reply(30, OK).handle(35, Input::Cancel), Input::PeerClosed, SessionError::PeerClosed { awaiting: None })]
#[case::streaming_read_failed(Run::start(plan(&["a.epub", "b.epub"])).handshake().reply(30, OK).handle(35, Input::Cancel), Input::StreamFailed, SessionError::StreamFailed)]
fn losing_the_reader_mid_book_after_a_cancel_ends_cancelled(
    #[case] run: Run,
    #[case] lost: Input<'static>,
    #[case] error: SessionError,
) {
    let ended = run.handle(10_000_000, lost);
    assert!(
        ended
            .last()
            .contains(&Output::Trace(ProtocolTrace::ErrorWhileClosing { error }))
    );
    assert_eq!(ended.end().unwrap().reason, EndReason::Cancelled);
    assert_eq!(fates(&ended), [Fate::PossiblyPartial, Fate::NotSent]);
}
