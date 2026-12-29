// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use calibre_files_protocol::{
    BookIndex, Books, Confirmation, Decision, EndReason, Fate, FieldName, FrameError,
    IgnoredFields, Input, LIST_DEADLINE, ListFault, MAX_LISTED, Millis, OnReader, Opcode, Output,
    Phase, Plan, ProtocolTrace, Replacement, SessionError,
};
use common::calibre::AnyRequest;
use common::driver::{OK, Run, book, error, plan, sent, wire};
use common::listing::{
    DIFFERENT, OURS, THEIRS, count, fates, listed, next_timer, on_reader, opcodes,
    through_the_books, unread,
};
use rstest::rstest;

fn asking_nobody(lpaths: &[&str]) -> Plan {
    Plan {
        replacement: Replacement::Never,
        ..plan(lpaths)
    }
}

fn listing(plan: Plan, books: u64) -> Run {
    Run::start(plan).handshake().reply(30, &count(books))
}

fn indices(books: &[u32]) -> Box<[BookIndex]> {
    books.iter().copied().map(BookIndex).collect()
}

fn traced(run: &Run, wanted: &ProtocolTrace) -> bool {
    run.outputs()
        .any(|output| matches!(output, Output::Trace(trace) if trace == wanted))
}

#[test]
fn the_list_is_asked_for_as_calibre_does_before_the_first_book() {
    let run = Run::start(asking_nobody(&["a.epub"])).handshake();
    match sent(run.last()).as_slice() {
        [AnyRequest::GetBookCount(args)] => {
            assert!(args.can_stream && args.can_scan && args.will_use_cached_metadata);
            assert!(args.can_support_book_format_sync && !args.supports_sync);
        }
        other => panic!("{other:?}"),
    }
    let empty = run.reply(30, &count(0));
    assert_eq!(opcodes(empty.last()), [Opcode::SendBook]);
}

#[test]
fn the_list_is_asked_for_only_after_the_user_accepted_the_reader() {
    let confirming = Run::start(Plan {
        confirmation: Confirmation::Ask {
            timeout: Millis(120_000),
        },
        ..asking_nobody(&["a.epub"])
    })
    .handshake();
    assert_eq!(opcodes(confirming.last()), []);
    let accepted = confirming.handle(5_020, Input::Tick);
    assert_eq!(opcodes(accepted.last()), [Opcode::Noop]);
    let draining = accepted.handle(5_030, Input::Confirm(Decision::Accept));
    assert_eq!(opcodes(draining.last()), []);
    let asked = draining.reply(5_040, OK);
    assert_eq!(opcodes(asked.last()), [Opcode::GetBookCount]);
}

#[test]
fn a_plan_that_always_replaces_never_asks_for_the_list() {
    let run = Run::start(plan(&["a.epub"])).handshake();
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
}

#[test]
fn no_book_is_sent_until_the_whole_list_has_arrived() {
    let first = listing(asking_nobody(&["a.epub"]), 2).reply(40, &listed("b.epub", THEIRS));
    assert_eq!(opcodes(first.last()), []);
    assert_eq!(on_reader(&first), None);
    let second = first.reply(41, &listed("c.epub", THEIRS));
    assert_eq!(opcodes(second.last()), [Opcode::SendBook]);
}

#[rstest]
#[case::absent(&[listed("b.epub", OURS)], &[], &[])]
#[case::same(&[listed("a.epub", OURS)], &[0], &[])]
#[case::same_in_another_case(&[listed("A.EPUB", OURS)], &[0], &[])]
#[case::different(&[listed("a.epub", THEIRS)], &[], &[0])]
#[case::different_in_another_case(&[listed("A.ePub", THEIRS)], &[], &[0])]
#[case::uuid_null(&[listed("a.epub", "null")], &[], &[0])]
#[case::uuid_not_text(&[listed("a.epub", "7")], &[], &[0])]
#[case::uuid_too_large_a_number(&[listed("a.epub", "1e999")], &[], &[0])]
#[case::uuid_with_a_sign(&[listed("a.epub", r#""+7070707-0707-0707-0707-070707070707""#)], &[], &[0])]
#[case::uuid_without_hyphens(&[listed("a.epub", r#""07070707070707070707070707070707""#)], &[], &[0])]
#[case::uuid_empty(&[listed("a.epub", r#""""#)], &[], &[0])]
#[case::uuid_missing(&[r#"[0,{"lpath":"a.epub"}]"#.to_owned()], &[], &[0])]
#[case::twice_the_same(&[listed("a.epub", OURS), listed("A.epub", OURS)], &[0], &[])]
#[case::the_same_then_different(&[listed("a.epub", OURS), listed("a.epub", THEIRS)], &[], &[0])]
#[case::the_same_then_without_uuid(&[listed("a.epub", OURS), listed("a.epub", "null")], &[], &[0])]
#[case::different_then_the_same(&[listed("a.epub", THEIRS), listed("a.epub", OURS)], &[], &[0])]
fn a_book_is_compared_by_its_name_and_then_its_uuid(
    #[case] list: &[String],
    #[case] same: &[u32],
    #[case] different: &[u32],
) {
    let run = list.iter().fold(
        listing(
            asking_nobody(&["a.epub"]),
            u64::try_from(list.len()).unwrap(),
        ),
        |run, book| run.reply(40, book),
    );
    assert_eq!(
        on_reader(&run),
        Some(&OnReader {
            same: indices(same),
            different: indices(different)
        })
    );
}

#[rstest]
#[case::missing(r#"[0,{"uuid":"x"}]"#)]
#[case::null(r#"[0,{"lpath":null,"uuid":"x"}]"#)]
#[case::not_text(r#"[0,{"lpath":{"a":[1]},"uuid":"x"}]"#)]
#[case::too_large_a_number(r#"[0,{"lpath":1e999,"uuid":"x"}]"#)]
#[case::empty(r#"[0,{"lpath":"","uuid":"x"}]"#)]
fn an_entry_that_names_no_file_is_passed_over_and_counted(#[case] unnamed: &str) {
    let run = listing(asking_nobody(&["a.epub"]), 2)
        .reply(40, unnamed)
        .reply(41, &listed("a.epub", OURS));
    assert!(traced(
        &run,
        &ProtocolTrace::ListRead {
            listed: 2,
            unnamed: 1,
            same: 1,
            different: 0,
            unknown: IgnoredFields::default()
        }
    ));
}

fn unknown(run: &Run) -> Vec<(Vec<&str>, u32)> {
    run.outputs()
        .filter_map(|output| match output {
            Output::Trace(
                ProtocolTrace::ListRead { unknown, .. }
                | ProtocolTrace::ListGivenUp { unknown, .. },
            ) => Some((
                unknown.names.iter().map(FieldName::as_str).collect(),
                unknown.count,
            )),
            _ => None,
        })
        .collect()
}

#[rstest]
#[case::read(r#"[0,{"lpath":"b.epub","isNew":1,"other":2}]"#)]
#[case::given_up(r#"[20,{"message":"no","isNew":1,"other":2}]"#)]
fn unknown_fields_of_the_list_are_named_once(#[case] last: &str) {
    let run = Run::start(asking_nobody(&["a.epub"]))
        .handshake()
        .reply(30, r#"[0,{"count":3,"willScan":true,"later":[1]}]"#)
        .reply(40, r#"[0,{"lpath":"a.epub","priKey":1,"isNew":1}]"#)
        .reply(41, r#"[0,{"lpath":"c.epub","isNew":1}]"#)
        .reply(42, last);
    assert_eq!(unknown(&run), [(vec!["1.later", "1.isNew", "1.other"], 5)]);
}

#[rstest]
#[case::too_large_a_number("1e999")]
#[case::an_object(r#"{"t":[{"u":1}]}"#)]
#[case::repeated(r#"1,"priKey":2,"last_modified":3,"last_modified":4"#)]
fn a_field_that_isnt_used_may_hold_anything(#[case] value: &str) {
    let run = listing(asking_nobody(&["a.epub"]), 1).reply(
        40,
        &format!(r#"[0,{{"lpath":"a.epub","uuid":{OURS},"priKey":{value}}}]"#),
    );
    assert_eq!(on_reader(&run).unwrap().same, indices(&[0]));
    assert_eq!(unknown(&run), [(vec![], 0)]);
}

#[test]
fn an_unknown_field_that_one_message_repeats_is_named_once() {
    let run = listing(asking_nobody(&["a.epub"]), 1)
        .reply(40, r#"[0,{"lpath":"a.epub","isNew":1,"isNew":2}]"#);
    assert_eq!(unknown(&run), [(vec!["1.isNew"], 2)]);
    let count = Run::start(asking_nobody(&["a.epub"]))
        .handshake()
        .reply(30, r#"[0,{"count":0,"isNew":1,"isNew":2}]"#);
    assert_eq!(unknown(&count), [(vec!["1.isNew"], 2)]);
}

#[test]
fn at_most_eight_unknown_fields_of_a_list_are_named_and_all_are_counted() {
    let run = Run::start(asking_nobody(&["a.epub"]))
        .handshake()
        .reply(30, r#"[0,{"count":3,"f1":0,"f2":0,"f3":0}]"#)
        .reply(40, r#"[0,{"lpath":"b.epub","f4":0,"f5":0,"f6":0}]"#)
        .reply(41, r#"[0,{"lpath":"c.epub","f7":0,"f8":0,"f9":0}]"#)
        .reply(42, r#"[0,{"lpath":"d.epub","f10":0,"f11":0}]"#);
    assert_eq!(
        unknown(&run),
        [(
            vec![
                "1.f1", "1.f2", "1.f3", "1.f4", "1.f5", "1.f6", "1.f7", "1.f8"
            ],
            11
        )]
    );
}

#[test]
fn the_unknown_fields_of_a_count_that_is_too_high_are_named() {
    let run = Run::start(asking_nobody(&["a.epub"]))
        .handshake()
        .reply(30, r#"[0,{"count":100001,"later":1}]"#);
    assert_eq!(unknown(&run), [(vec!["1.later"], 1)]);
}

#[test]
fn each_of_two_planned_books_with_one_name_is_compared() {
    let run = listing(asking_nobody(&["a.epub", "A.epub"]), 1).reply(40, &listed("a.epub", THEIRS));
    assert_eq!(on_reader(&run).unwrap().different, indices(&[0, 1]));
}

#[test]
fn a_different_version_is_left_out_and_the_rest_is_sent() {
    let run = listing(asking_nobody(&["c.epub", "b.epub", "a.epub"]), 2)
        .reply(40, &listed("a.epub", OURS))
        .reply(41, &listed("b.epub", THEIRS));
    let ended = through_the_books(run, 2);
    assert_eq!(ended.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&ended), [Fate::Delivered, DIFFERENT, Fate::Delivered]);
}

#[test]
fn a_cancel_before_a_book_that_is_left_out_changes_nothing() {
    let run = listing(asking_nobody(&["a.epub", "b.epub"]), 1)
        .reply(40, &listed("b.epub", THEIRS))
        .handle(45, Input::Cancel);
    let ended = through_the_books(run, 1);
    assert_eq!(ended.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&ended), [Fate::Delivered, DIFFERENT]);
}

#[test]
fn a_book_of_an_unaccepted_format_is_not_compared() {
    let run = listing(asking_nobody(&["a.cbr", "b.epub"]), 1).reply(40, &listed("a.cbr", THEIRS));
    assert_eq!(on_reader(&run).unwrap().different, indices(&[]));
    let ended = through_the_books(run, 1);
    assert_eq!(
        fates(&ended),
        [Fate::SkippedUnacceptedExtension, Fate::Delivered]
    );
}

fn numbers(run: &Run) -> Vec<(u32, u32)> {
    sent(&run.outputs().cloned().collect::<Vec<_>>())
        .iter()
        .filter_map(|request| match request {
            AnyRequest::SendBook(args) => Some((args.this_book, args.total_books)),
            _ => None,
        })
        .collect()
}

#[rstest]
#[case::every_book_is_sent(["a.epub", "b.epub", "c.epub"], &[], &[(0, 3), (1, 3), (2, 3)])]
#[case::the_first_left_out(["a.epub", "b.epub", "c.epub"], &["a.epub"], &[(0, 2), (1, 2)])]
#[case::the_last_left_out(["a.epub", "b.epub", "c.epub"], &["c.epub"], &[(0, 2), (1, 2)])]
#[case::a_format_not_accepted(["a.epub", "b.cbr", "c.epub"], &[], &[(0, 2), (1, 2)])]
#[case::both(["a.cbr", "b.epub", "c.epub"], &["c.epub"], &[(0, 1)])]
fn the_reader_is_told_of_only_the_books_that_are_sent(
    #[case] planned: [&str; 3],
    #[case] different: &[&str],
    #[case] told: &[(u32, u32)],
) {
    let run = different.iter().fold(
        listing(
            asking_nobody(&planned),
            u64::try_from(different.len()).unwrap(),
        ),
        |run, lpath| run.reply(40, &listed(lpath, THEIRS)),
    );
    assert_eq!(numbers(&through_the_books(run, told.len())), told);
}

#[test]
fn a_plan_that_always_replaces_counts_no_book_of_an_unaccepted_format() {
    let run = Run::start(plan(&["a.cbr", "b.epub"])).handshake();
    assert_eq!(numbers(&through_the_books(run, 1)), [(0, 1)]);
}

#[test]
fn the_list_is_not_asked_for_when_no_book_would_be_sent() {
    let run = Run::start(asking_nobody(&["a.cbr"])).handshake();
    assert_eq!(opcodes(run.last()), [Opcode::FreeSpace]);
}

#[test]
fn a_list_read_in_one_go_is_traced_once() {
    let books: Vec<u8> = (0..1_000)
        .flat_map(|index| wire(&listed(&format!("other{index}.epub"), THEIRS)))
        .collect();
    let run = listing(asking_nobody(&["a.epub"]), 1_000).handle(40, Input::Received(&books));
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
    let traces: Vec<&ProtocolTrace> = run
        .last()
        .iter()
        .filter_map(|output| match output {
            Output::Trace(trace) => Some(trace),
            _ => None,
        })
        .collect();
    assert!(matches!(
        traces.as_slice(),
        [
            ProtocolTrace::ListRead { listed: 1_000, .. },
            ProtocolTrace::FrameSent {
                opcode: Opcode::SendBook,
                ..
            },
            ProtocolTrace::PhaseChanged {
                from: Phase::ReadingList,
                to: Phase::AwaitingSendOk
            },
        ]
    ));
}

/// The keepalive whose reply marks the end of what is left of the list.
fn given_up(run: &Run, fault: ListFault) -> bool {
    opcodes(run.last()) == [Opcode::Noop]
        && traced(
            run,
            &ProtocolTrace::ListGivenUp {
                fault,
                unknown: IgnoredFields::default(),
            },
        )
        && on_reader(run).is_none()
}

#[test]
fn a_list_of_the_most_books_is_read_and_a_longer_one_is_given_up_at_its_count() {
    let longest = listing(asking_nobody(&["a.epub"]), u64::from(MAX_LISTED));
    assert_eq!(opcodes(longest.last()), []);
    assert_eq!(MAX_LISTED, 100_000);
    for too_long in [100_001, u64::from(u32::MAX) + 2, u64::MAX] {
        let run = listing(asking_nobody(&["a.epub"]), too_long);
        assert!(given_up(&run, ListFault::TooLong), "{too_long}");
    }
}

#[rstest]
#[case::refused(&error("no"))]
#[case::negative(r#"[0,{"count":-1}]"#)]
#[case::not_a_number(r#"[0,{"count":"1"}]"#)]
#[case::missing(OK)]
#[case::another_message("[5,{}]")]
#[case::not_json("[0,{]")]
fn a_count_that_cant_be_read_breaks_the_list(#[case] reply: &str) {
    let run = Run::start(asking_nobody(&["a.epub"]))
        .handshake()
        .reply(30, reply);
    assert!(given_up(&run, ListFault::Broken));
}

#[rstest]
#[case::refused(&error("no"))]
#[case::not_an_entry(r#"[0,"a.epub"]"#)]
#[case::half_a_character(&listed(r"\ud800.epub", OURS))]
#[case::another_message("[5,{}]")]
#[case::not_json("[0,{]")]
fn an_entry_that_cant_be_read_breaks_the_list(#[case] entry: &str) {
    let run = listing(asking_nobody(&["a.epub"]), 3)
        .reply(40, &listed("a.epub", OURS))
        .reply(41, entry);
    assert!(given_up(&run, ListFault::Broken));
}

#[test]
fn a_count_that_doesnt_come_in_ten_seconds_makes_the_list_late() {
    let waiting = Run::start(asking_nobody(&["a.epub"]))
        .handshake()
        .handle(10_019, Input::Tick);
    assert_eq!(opcodes(waiting.last()), []);
    assert!(given_up(
        &waiting.handle(10_020, Input::Tick),
        ListFault::Late
    ));
}

#[test]
fn an_entry_ten_seconds_after_the_one_before_makes_the_list_late() {
    let waiting = listing(asking_nobody(&["a.epub"]), 3)
        .reply(10_029, &listed("b.epub", OURS))
        .handle(20_028, Input::Tick);
    assert_eq!(opcodes(waiting.last()), []);
    assert!(given_up(
        &waiting.handle(20_029, Input::Tick),
        ListFault::Late
    ));
}

/// Without a tick, as while the reader keeps the link busy.
#[test]
fn a_list_not_through_in_two_minutes_is_late_however_fast_its_entries_come() {
    assert_eq!(LIST_DEADLINE, Millis(120_000));
    let reading = (1..=11).fold(listing(asking_nobody(&["a.epub"]), 100), |run, entry| {
        run.reply(entry * 9_999, &listed("b.epub", OURS))
    });
    let nearly = reading
        .reply(119_000, &listed("b.epub", OURS))
        .reply(120_019, &listed("b.epub", OURS));
    assert_eq!(opcodes(nearly.last()), []);
    assert_eq!(next_timer(&nearly), Some(Millis(120_020)));
    assert!(given_up(
        &nearly.reply(120_020, &listed("b.epub", OURS)),
        ListFault::Late
    ));
}

fn broken() -> Run {
    listing(asking_nobody(&["a.epub", "b.cbr"]), 3).reply(40, r#"[0,"a.epub"]"#)
}

#[test]
fn what_is_left_of_a_list_given_up_is_read_before_the_eject() {
    let read = broken()
        .reply(50, &listed("a.epub", OURS))
        .reply(51, "[0,{]")
        .reply(52, "[12,{}]");
    assert!(read.end().is_none());
    assert_eq!(opcodes(read.last()), []);
    let ejected = read.reply(60, OK);
    assert!(matches!(
        sent(ejected.last()).as_slice(),
        [AnyRequest::Noop(args)] if args.ejecting == common::calibre::Field::Value(true)
    ));
    let ended = ejected.reply(70, OK);
    assert_eq!(ended.end().unwrap().reason, EndReason::Completed);
    assert_eq!(
        fates(&ended),
        [unread(ListFault::Broken), Fate::SkippedUnacceptedExtension]
    );
}

#[rstest]
#[case::closed(40, Input::PeerClosed)]
#[case::silent(10_040, Input::Tick)]
#[case::endless(10_040, Input::Received(b"6[0,[]"))]
fn losing_the_reader_after_a_list_given_up_still_completes(
    #[case] now: u64,
    #[case] lost: Input<'static>,
) {
    let ended = broken().handle(now, lost);
    assert_eq!(ended.end().unwrap().reason, EndReason::Completed);
    assert_eq!(
        fates(&ended),
        [unread(ListFault::Broken), Fate::SkippedUnacceptedExtension]
    );
}

#[rstest]
#[case::before_the_count(Run::start(asking_nobody(&["a.epub"])).handshake())]
#[case::within_the_list(listing(asking_nobody(&["a.epub"]), 3).reply(35, &listed("a.epub", OURS)))]
fn a_stop_during_the_list_ejects_once_the_list_is_through(#[case] run: Run) {
    let stopped = run.handle(40, Input::Cancel);
    assert_eq!(opcodes(stopped.last()), [Opcode::Noop]);
    let through = stopped.reply(50, &listed("b.epub", OURS));
    assert_eq!(opcodes(through.last()), []);
    let ended = through.reply(60, OK).reply(70, OK);
    assert_eq!(ended.end().unwrap().reason, EndReason::Cancelled);
    assert_eq!(fates(&ended), [Fate::NotSent]);
}

#[rstest]
#[case::stopped(Input::Cancel)]
#[case::stopped_at_once(Input::Abort)]
#[case::closed(Input::PeerClosed)]
#[case::broken_framing(Input::Received(b"9999999[0,{}]"))]
fn the_unknown_fields_of_a_list_that_is_cut_short_are_named_once(#[case] cut: Input<'static>) {
    let run = Run::start(asking_nobody(&["a.epub"]))
        .handshake()
        .reply(30, r#"[0,{"count":3,"later":1}]"#)
        .reply(40, r#"[0,{"lpath":"b.epub","isNew":1}]"#)
        .handle(50, cut)
        .handle(20_000, Input::Tick);
    assert!(run.end().is_some());
    assert_eq!(
        run.outputs()
            .filter_map(|output| match output {
                Output::Trace(ProtocolTrace::UnknownFields {
                    opcode,
                    names,
                    count,
                }) => Some((
                    *opcode,
                    names.iter().map(FieldName::as_str).collect::<Vec<_>>(),
                    *count,
                )),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [(u8::from(Opcode::Ok), vec!["1.later", "1.isNew"], 2)]
    );
}

#[test]
fn a_stop_during_the_list_waits_ten_seconds_for_its_end() {
    let stopped = listing(asking_nobody(&["a.epub"]), 3)
        .handle(40, Input::Cancel)
        .reply(10_039, &listed("b.epub", OURS));
    assert!(stopped.end().is_none());
    let ended = stopped.handle(10_040, Input::Tick);
    assert_eq!(ended.end().unwrap().reason, EndReason::Cancelled);
}

#[test]
fn broken_framing_in_the_list_ends_the_connection() {
    let run = listing(asking_nobody(&["a.epub"]), 3).handle(40, Input::Received(b"9999999[0,{}]"));
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::Frame(FrameError::PrefixTooLong { digits: 7 }))
    );
    assert_eq!(fates(&run), [Fate::NotSent]);
}

#[test]
fn the_reader_closing_during_the_list_fails_the_session() {
    let run = listing(asking_nobody(&["a.epub"]), 3).handle(40, Input::PeerClosed);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::PeerClosed {
            awaiting: Some(Opcode::GetBookCount)
        })
    );
}

#[test]
fn a_full_plan_is_compared_with_a_full_list() {
    let names: Vec<String> = (0..Books::MAX)
        .map(|index| format!("book{index}.epub"))
        .collect();
    let whole = Plan {
        books: Some(Books::new(names.iter().map(|name| book(name, 3)).collect()).unwrap()),
        ..asking_nobody(&["a.epub"])
    };
    let list: Vec<u8> = (0..MAX_LISTED)
        .flat_map(|index| wire(&listed(&format!("BOOK{index}.epub"), THEIRS)))
        .collect();
    let run = list
        .chunks(65_536)
        .fold(listing(whole, u64::from(MAX_LISTED)), |run, read| {
            run.handle(40, Input::Received(read))
        });
    assert_eq!(on_reader(&run).unwrap().different.len(), Books::MAX);
    assert_eq!(opcodes(run.last()), [Opcode::FreeSpace]);
}
