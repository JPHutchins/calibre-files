// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use calibre_files_protocol::{
    BookUuid, Books, Confirmation, Decision, EndReason, Fate, FieldName, Input, InputKind,
    ListFault, Lpath, MAX_LISTED, Millis, Opcode, Output, Phase, Plan, ProtocolTrace, Replacement,
    ReplacementQuestion, SessionError, Version,
};
use common::driver::{OK, Run, book, error, plan, wire};
use common::listing::{
    DIFFERENT, OURS, THEIRS, count, fates, listed, next_timer, on_reader, opcodes,
    through_the_books, unread,
};
use rstest::rstest;

const TIMEOUT: Millis = Millis(60_000);
const ASK: Replacement = Replacement::Ask { timeout: TIMEOUT };

fn without_books(replacement: Replacement) -> Plan {
    Plan {
        books: None,
        replacement,
        ..plan(&["a.epub"])
    }
}

fn confirming(replacement: Replacement) -> Run {
    Run::start(Plan {
        confirmation: Confirmation::Ask { timeout: TIMEOUT },
        ..without_books(replacement)
    })
    .handshake()
}

/// With `a.epub` the same and `b.epub` different; the list is through at 41.
fn choosing(replacement: Replacement) -> Run {
    Run::start(without_books(replacement))
        .handshake()
        .reply(30, &count(2))
        .reply(40, &listed("a.epub", OURS))
        .reply(41, &listed("B.epub", THEIRS))
}

/// With two entries of the list still to come, and a keepalive behind them.
fn choosing_without_a_list(replacement: Replacement) -> Run {
    Run::start(without_books(replacement))
        .handshake()
        .reply(30, &count(3))
        .reply(40, r#"[0,"a.epub"]"#)
}

fn choose(run: Run, now: u64, lpaths: &[&str]) -> Run {
    run.handle(
        now,
        Input::Books(&Books::new(lpaths.iter().map(|lpath| book(lpath, 3)).collect()).unwrap()),
    )
}

fn version(run: &Run, lpath: &str) -> Option<Version> {
    run.session
        .listed(&Lpath::new(lpath).unwrap())
        .map(|listed| listed.version(BookUuid::from_bytes([7; 16])))
}

fn asked(run: &Run) -> Option<ReplacementQuestion> {
    run.last().iter().find_map(|output| match output {
        Output::AwaitingReplacement { question, .. } => Some(*question),
        _ => None,
    })
}

fn reached(run: &Run, phase: Phase) -> bool {
    run.outputs()
        .any(|output| matches!(output, Output::Trace(ProtocolTrace::PhaseChanged { to, .. }) if *to == phase))
}

#[rstest]
fn the_list_is_read_without_books_whatever_is_replaced(
    #[values(Replacement::Always, ASK, Replacement::Never)] replacement: Replacement,
) {
    let run = choosing(replacement);
    assert!(run.last().contains(&Output::ListRead));
    assert_eq!(opcodes(run.last()), []);
    assert_eq!(on_reader(&run), None);
    assert!(reached(&run, Phase::Choosing));
    assert_eq!(version(&run, "A.epub"), Some(Version::Same));
    assert_eq!(version(&run, "b.epub"), Some(Version::Different));
    assert_eq!(version(&run, "c.epub"), None);
}

#[test]
fn nothing_is_listed_before_the_list_is_through() {
    let run = Run::start(without_books(ASK))
        .handshake()
        .reply(30, &count(2))
        .reply(40, &listed("a.epub", OURS));
    assert_eq!(version(&run, "a.epub"), None);
    assert_eq!(
        version(&run.reply(41, &listed("b.epub", THEIRS)), "a.epub"),
        Some(Version::Same)
    );
}

#[test]
fn a_book_of_a_format_that_the_reader_doesnt_accept_is_not_listed() {
    let run = Run::start(without_books(ASK))
        .handshake()
        .reply(30, &count(1))
        .reply(40, &listed("a.cbr", OURS));
    assert_eq!(version(&run, "a.cbr"), None);
}

#[test]
fn an_empty_list_is_read_too() {
    let run = Run::start(without_books(ASK))
        .handshake()
        .reply(30, &count(0));
    assert!(run.last().contains(&Output::ListRead));
}

fn waited(run: Run, keepalives: u64) -> Run {
    (1..=keepalives).fold(run, |run, turn| {
        let now = turn.saturating_mul(6_000);
        let sent = run.handle(now, Input::Tick);
        assert_eq!(opcodes(sent.last()), [Opcode::Noop]);
        sent.reply(now.saturating_add(500), OK)
    })
}

#[test]
fn the_reader_is_kept_for_hours_and_then_sent_the_books() {
    let run = choose(waited(choosing(ASK), 2_000), 12_001_000, &["a.epub"]);
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
    assert_eq!(fates(&through_the_books(run, 1)), [Fate::Delivered]);
}

#[test]
fn a_reader_that_leaves_a_keepalive_unanswered_for_ten_seconds_is_gone() {
    let silent = choosing(ASK)
        .handle(5_041, Input::Tick)
        .handle(15_040, Input::Tick);
    assert!(silent.end().is_none());
    let run = silent.handle(15_041, Input::Tick);
    let end = run.end().unwrap();
    assert_eq!(
        end.reason,
        EndReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop
        })
    );
    assert!(end.outcomes.is_empty());
}

#[rstest]
#[case::stopped(Input::Cancel, EndReason::Cancelled)]
#[case::stopped_at_once(Input::Abort, EndReason::Aborted)]
#[case::the_reader_left(Input::PeerClosed, EndReason::Failed(SessionError::PeerClosed { awaiting: None }))]
fn a_session_that_ends_without_books_has_no_outcomes(
    #[case] input: Input<'static>,
    #[case] reason: EndReason,
) {
    let run = choosing(ASK).handle(50, input).reply(60, OK);
    let end = run.end().unwrap();
    assert_eq!(end.reason, reason);
    assert!(end.outcomes.is_empty());
}

#[test]
fn books_that_come_after_a_stop_are_ignored() {
    let run = choose(choosing(ASK).handle(50, Input::Cancel), 55, &["a.epub"]);
    assert_eq!(run.last(), []);
    let ended = run.reply(60, OK);
    assert_eq!(ended.end().unwrap().reason, EndReason::Cancelled);
    assert!(ended.end().unwrap().outcomes.is_empty());
}

#[rstest]
#[case::planned(Run::start(plan(&["a.epub"])))]
#[case::chosen(choose(choosing(ASK), 50, &["a.epub"]))]
fn books_for_a_session_that_has_some_are_out_of_order(#[case] run: Run) {
    assert!(matches!(
        choose(run, 60, &["a.epub"]).end().unwrap().reason,
        EndReason::Failed(SessionError::OutOfOrderInput {
            input: InputKind::Books
        }) | EndReason::HandshakeFailed(calibre_files_protocol::HandshakeFailure::Protocol(
            SessionError::OutOfOrderInput {
                input: InputKind::Books
            }
        ))
    ));
}

#[test]
fn chosen_books_are_compared_as_planned_ones_are() {
    let run = choose(choosing(ASK), 50, &["b.epub", "a.epub", "c.epub"]);
    let compared = on_reader(&run).unwrap();
    assert_eq!(*compared.same, [calibre_files_protocol::BookIndex(1)]);
    assert_eq!(*compared.different, [calibre_files_protocol::BookIndex(0)]);
    assert!(run.outputs().any(|output| matches!(
        output,
        Output::Trace(ProtocolTrace::ListRead {
            listed: 2,
            same: 1,
            different: 1,
            ..
        })
    )));
    assert_eq!(asked(&run), Some(ReplacementQuestion::Replace));
    let declined = run.handle(
        60,
        Input::AnswerReplacement {
            question: ReplacementQuestion::Replace,
            decision: Decision::Decline,
        },
    );
    assert_eq!(
        fates(&through_the_books(declined, 2)),
        [DIFFERENT, Fate::Delivered, Fate::Delivered]
    );
}

#[test]
fn never_leaves_out_what_the_list_says_is_different() {
    let run = choose(choosing(Replacement::Never), 50, &["b.epub", "a.epub"]);
    assert_eq!(
        fates(&through_the_books(run, 1)),
        [DIFFERENT, Fate::Delivered]
    );
}

#[test]
fn always_sends_every_chosen_book_and_says_nothing_of_the_list() {
    let run = choose(choosing(Replacement::Always), 50, &["b.epub", "a.epub"]);
    assert_eq!(on_reader(&run), None);
    assert_eq!(
        fates(&through_the_books(run, 2)),
        [Fate::Delivered, Fate::Delivered]
    );
}

#[rstest]
#[case::nothing_to_ask(&["a.epub"], None)]
#[case::asked(&["b.epub"], Some(ReplacementQuestion::Replace))]
fn a_keepalive_that_is_owed_is_answered_before_a_chosen_book_goes(
    #[case] lpaths: &[&str],
    #[case] question: Option<ReplacementQuestion>,
) {
    let run = choose(choosing(ASK).handle(5_041, Input::Tick), 5_050, lpaths);
    assert_eq!(opcodes(run.last()), []);
    assert_eq!(asked(&run), question);
    let answered = match question {
        Some(question) => run.handle(
            5_055,
            Input::AnswerReplacement {
                question,
                decision: Decision::Accept,
            },
        ),
        None => run,
    };
    assert_eq!(opcodes(answered.last()), []);
    assert_eq!(
        opcodes(answered.reply(5_060, OK).last()),
        [Opcode::SendBook]
    );
}

#[rstest]
fn a_list_that_cant_be_read_is_told_and_keeps_the_reader(
    #[values(Replacement::Always, ASK, Replacement::Never)] replacement: Replacement,
) {
    let run = choosing_without_a_list(replacement);
    assert!(run.last().contains(&Output::ListUnread(ListFault::Broken)));
    assert_eq!(opcodes(run.last()), [Opcode::Noop]);
    assert_eq!(version(&run, "a.epub"), None);
    let drained = run
        .reply(50, &listed("a.epub", OURS))
        .reply(51, &listed("b.epub", OURS))
        .reply(52, OK);
    assert_eq!(next_timer(&drained), Some(Millis(5_052)));
    assert!(waited(drained, 100).end().is_none());
}

#[rstest]
#[case::whose_rest_is_through(choosing_without_a_list(ASK).reply(50, OK))]
#[case::whose_rest_is_still_coming(choosing_without_a_list(ASK))]
fn after_an_unread_list_the_user_is_asked_once_the_books_are_known(#[case] run: Run) {
    let question = ReplacementQuestion::SendAnyway {
        fault: ListFault::Broken,
    };
    let answered = |decision| {
        choose(choosing_without_a_list(ASK), 60, &["a.epub"])
            .handle(70, Input::AnswerReplacement { question, decision })
            .reply(80, OK)
    };
    assert_eq!(asked(&choose(run, 60, &["a.epub"])), Some(question));
    assert_eq!(
        opcodes(answered(Decision::Accept).last()),
        [Opcode::SendBook]
    );
    assert_eq!(
        fates(&answered(Decision::Decline).reply(90, OK)),
        [unread(ListFault::Broken)]
    );
}

#[test]
fn after_an_unread_list_always_sends_and_never_leaves_out() {
    let chosen =
        |replacement| choose(choosing_without_a_list(replacement), 60, &["a.epub"]).reply(70, OK);
    assert_eq!(
        opcodes(chosen(Replacement::Always).last()),
        [Opcode::SendBook]
    );
    assert_eq!(
        fates(&chosen(Replacement::Never).reply(80, OK)),
        [unread(ListFault::Broken)]
    );
}

#[test]
fn nobody_is_asked_about_an_unread_list_when_no_chosen_book_would_be_sent() {
    let run = choose(choosing_without_a_list(ASK).reply(50, OK), 60, &["a.cbr"]);
    assert_eq!(asked(&run), None);
    assert_eq!(opcodes(run.last()), [Opcode::FreeSpace]);
}

#[test]
fn a_question_about_the_reader_stays_open_until_the_books_are_chosen() {
    let open = confirming(ASK);
    assert!(
        open.last()
            .contains(&Output::AwaitingConfirmation { until: None })
    );
    let waited = waited(open, 100);
    assert!(waited.end().is_none());
    let chosen = choose(waited, 601_000, &["a.epub"]);
    assert!(chosen.last().contains(&Output::AwaitingConfirmation {
        until: Some(Millis(661_000))
    }));
    let accepted = chosen.handle(601_500, Input::Confirm(Decision::Accept));
    assert_eq!(opcodes(accepted.last()), [Opcode::GetBookCount]);
    let unanswered = choose(confirming(ASK), 1_000, &["a.epub"])
        .handle(5_020, Input::Tick)
        .reply(5_030, OK)
        .handle(61_000, Input::Tick);
    assert_eq!(opcodes(unanswered.last()), [Opcode::Noop]);
    assert!(reached(&unanswered, Phase::AwaitingEjectReply));
}

#[test]
fn an_accepted_reader_is_read_before_the_books_are_chosen() {
    let run = confirming(ASK).handle(1_000, Input::Confirm(Decision::Accept));
    assert_eq!(opcodes(run.last()), [Opcode::GetBookCount]);
}

#[rstest]
#[case::while_the_reader_is_asked_about(confirming(ASK))]
#[case::while_the_books_are_chosen(choosing(ASK))]
fn more_time_for_a_question_without_a_limit_changes_nothing(#[case] run: Run) {
    let extended = run.handle(1_000, Input::ExtendConfirmation { by: Millis(1_000) });
    assert_eq!(extended.last(), []);
}

/// The list goes on, as nobody knows how much of it is on its way.
#[rstest]
#[case::compared(ASK, &["a.epub", "b.epub"], true)]
#[case::not_asked_about(Replacement::Always, &["b.epub"], false)]
fn books_chosen_while_the_list_is_read_are_compared_at_its_end(
    #[case] replacement: Replacement,
    #[case] lpaths: &[&str],
    #[case] compared: bool,
) {
    let reading = Run::start(without_books(replacement))
        .handshake()
        .reply(30, &count(2))
        .reply(40, &listed("a.epub", OURS));
    let chosen = choose(reading, 41, lpaths);
    assert_eq!(chosen.last(), []);
    let through = chosen.reply(42, &listed("b.epub", THEIRS));
    assert_eq!(on_reader(&through).is_some(), compared);
    assert_eq!(asked(&through).is_some(), compared);
    assert_eq!(opcodes(through.last()).is_empty(), compared);
}

#[test]
fn a_list_that_breaks_after_the_books_were_chosen_is_overruled_by_always() {
    let reading = Run::start(without_books(Replacement::Always))
        .handshake()
        .reply(30, &count(2));
    let broken = choose(reading, 35, &["a.epub"]).reply(40, &error("no"));
    assert_eq!(opcodes(broken.last()), [Opcode::Noop]);
    assert_eq!(opcodes(broken.reply(50, OK).last()), [Opcode::SendBook]);
}

fn named(run: &Run) -> Vec<Vec<&str>> {
    run.outputs()
        .filter_map(|output| match output {
            Output::Trace(
                ProtocolTrace::ListRead { unknown, .. }
                | ProtocolTrace::ListGivenUp { unknown, .. },
            ) => Some(unknown.names.iter().map(FieldName::as_str).collect()),
            Output::Trace(ProtocolTrace::UnknownFields { names, .. }) => {
                Some(names.iter().map(FieldName::as_str).collect())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_unknown_fields_of_a_list_that_was_read_are_named_once() {
    let choosing = || {
        Run::start(without_books(ASK))
            .handshake()
            .reply(30, r#"[0,{"count":1,"later":1}]"#)
            .reply(40, &listed("a.epub", OURS))
    };
    assert_eq!(
        named(&choosing().handle(50, Input::PeerClosed)),
        [["1.later"]]
    );
    assert_eq!(
        named(&choose(choosing(), 50, &["a.epub"]).handle(60, Input::PeerClosed)),
        [["1.later"]]
    );
}

#[test]
fn every_entry_of_the_longest_list_is_kept_and_a_longer_one_is_not_read() {
    let whole = (0..MAX_LISTED)
        .flat_map(|index| wire(&listed(&format!("book{index}.epub"), OURS)))
        .collect::<Vec<u8>>();
    let run = whole.chunks(65_536).fold(
        Run::start(without_books(ASK))
            .handshake()
            .reply(30, &count(u64::from(MAX_LISTED))),
        |run, read| run.handle(40, Input::Received(read)),
    );
    assert_eq!(version(&run, "book0.epub"), Some(Version::Same));
    assert_eq!(version(&run, "book99999.epub"), Some(Version::Same));
    let longer = Run::start(without_books(ASK))
        .handshake()
        .reply(30, &count(u64::from(MAX_LISTED) + 1));
    assert!(
        longer
            .last()
            .contains(&Output::ListUnread(ListFault::TooLong))
    );
}
