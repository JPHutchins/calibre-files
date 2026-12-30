// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use calibre_files_protocol::{
    AfterBooks, BookUuid, Books, Confirmation, Decision, EndReason, Fate, Input, ListFault, Lpath,
    Millis, Opcode, OutgoingBook, Output, Plan, ProtocolTrace, Replacement, ReplacementQuestion,
    SessionError, Version, WireMetadata,
};
use common::driver::{FREE_SPACE, OK, Run, book, plan};
use common::listing::{OURS, THEIRS, count, fates, listed, opcodes, unread};
use rstest::rstest;

const TIMEOUT: Millis = Millis(60_000);
const ASK: Replacement = Replacement::Ask { timeout: TIMEOUT };
const SEND_ANYWAY: ReplacementQuestion = ReplacementQuestion::SendAnyway {
    fault: ListFault::Broken,
};

fn with_its_books(replacement: Replacement, lpaths: &[&str]) -> Plan {
    Plan {
        replacement,
        after: AfterBooks::GoOn,
        ..plan(lpaths)
    }
}

fn without_books(replacement: Replacement) -> Plan {
    Plan {
        books: None,
        ..with_its_books(replacement, &["a.epub"])
    }
}

/// With `a.epub` the same and `b.epub` different.
fn choosing(replacement: Replacement) -> Run {
    Run::start(without_books(replacement))
        .handshake()
        .reply(30, &count(2))
        .reply(40, &listed("a.epub", OURS))
        .reply(41, &listed("b.epub", THEIRS))
}

fn choosing_without_a_list() -> Run {
    Run::start(without_books(ASK))
        .handshake()
        .reply(30, &count(3))
        .reply(40, r#"[0,"a.epub"]"#)
}

fn chosen(run: Run, now: u64, books: impl IntoIterator<Item = OutgoingBook>) -> Run {
    run.handle(
        now,
        Input::Books(&Books::new(books.into_iter().collect()).unwrap()),
    )
}

fn choose(run: Run, now: u64, lpaths: &[&str]) -> Run {
    chosen(run, now, lpaths.iter().map(|lpath| book(lpath, 3)))
}

fn with_other_contents(lpath: &str) -> OutgoingBook {
    let same = book(lpath, 3);
    OutgoingBook {
        metadata: WireMetadata {
            uuid: BookUuid::from_bytes([8; 16]),
            ..same.metadata
        },
        ..same
    }
}

fn taken(run: Run, now: u64, books: usize) -> Run {
    (0..books)
        .fold(run, |run, _| {
            run.reply(now, OK).handle(now, Input::BookStreamed)
        })
        .reply(now, FREE_SPACE)
}

fn after_c() -> Run {
    taken(choose(choosing(ASK), 50, &["c.epub"]), 60, 1)
}

fn answer(run: Run, now: u64, question: ReplacementQuestion, decision: Decision) -> Run {
    run.handle(now, Input::AnswerReplacement { question, decision })
}

fn sends(run: &Run) -> Vec<Vec<Fate>> {
    run.outputs()
        .filter_map(|output| match output {
            Output::BooksDone { outcomes } => Some(
                outcomes
                    .iter()
                    .map(|outcome| outcome.fate.clone())
                    .collect(),
            ),
            _ => None,
        })
        .collect()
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

fn is_eject(output: &Output) -> bool {
    matches!(output, Output::Send(frame) if frame.body().starts_with(br#"[12,{"ejecting""#))
}

fn ejects(run: &Run) -> bool {
    run.last().iter().any(is_eject)
}

fn stays(run: &Run) -> bool {
    run.end().is_none() && !run.outputs().any(is_eject)
}

#[test]
fn a_reader_that_was_accepted_gets_a_second_send_without_another_question() {
    let first = Run::start(Plan {
        confirmation: Confirmation::Ask { timeout: TIMEOUT },
        ..with_its_books(Replacement::Always, &["a.epub", "b.epub"])
    })
    .handshake()
    .handle(25, Input::Confirm(Decision::Accept));
    let through = taken(first, 30, 2);
    assert_eq!(sends(&through), [[Fate::Delivered, Fate::Delivered]]);
    assert!(
        through
            .last()
            .contains(&Output::Trace(ProtocolTrace::BooksDone {
                delivered: 2,
                of: 2
            }))
    );
    let second = taken(choose(through.reply(40, &count(0)), 50, &["c.epub"]), 60, 1);
    assert_eq!(sends(&second).last(), Some(&vec![Fate::Delivered]));
    assert!(stays(&second));
    let asks = |output: &&Output| matches!(output, Output::AwaitingConfirmation { .. });
    assert_eq!(second.outputs().filter(asks).count(), 1);
}

#[test]
fn what_was_sent_is_laid_over_a_list_that_was_read_whole() {
    let through = taken(choose(choosing(ASK), 50, &["C.epub"]), 60, 1);
    assert_eq!(opcodes(through.last()), []);
    assert!(through.last().contains(&Output::ListRead));
    assert_eq!(
        ["a.epub", "b.epub", "c.epub"].map(|lpath| version(&through, lpath)),
        [
            Some(Version::Same),
            Some(Version::Different),
            Some(Version::Same)
        ]
    );
}

#[test]
fn a_book_that_differs_from_one_just_sent_under_its_name_is_asked_about() {
    let second = chosen(after_c(), 70, [with_other_contents("C.epub")]);
    assert_eq!(asked(&second), Some(ReplacementQuestion::Replace));
    assert_eq!(opcodes(second.last()), []);
}

#[test]
fn an_older_book_on_the_list_is_asked_about_in_a_second_send() {
    let second = choose(after_c(), 70, &["b.epub"]);
    assert_eq!(asked(&second), Some(ReplacementQuestion::Replace));
    let kept = answer(second, 80, ReplacementQuestion::Replace, Decision::Decline);
    assert_eq!(opcodes(kept.last()), [Opcode::FreeSpace]);
    let done = kept.reply(90, FREE_SPACE);
    assert_eq!(sends(&done).last(), Some(&vec![common::listing::DIFFERENT]));
    assert!(stays(&done));
}

#[rstest]
#[case::was_never_asked_for(Run::start(with_its_books(Replacement::Always, &["a.epub"])).handshake())]
#[case::was_only_compared_with_the_books_of_the_send(
    Run::start(with_its_books(ASK, &["a.epub"]))
        .handshake()
        .reply(25, &count(1))
        .reply(26, &listed("b.epub", THEIRS))
)]
fn a_list_that_isnt_known_whole_is_read_after_the_send(#[case] sending: Run) {
    let through = taken(sending, 30, 1);
    assert_eq!(opcodes(through.last()), [Opcode::GetBookCount]);
    let read = through
        .reply(40, &count(2))
        .reply(41, &listed("a.epub", THEIRS))
        .reply(42, &listed("b.epub", THEIRS));
    assert!(read.last().contains(&Output::ListRead));
    assert_eq!(version(&read, "a.epub"), Some(Version::Same));
    assert_eq!(version(&read, "b.epub"), Some(Version::Different));
}

#[test]
fn a_list_that_was_given_up_is_not_asked_for_again() {
    let sending = |run, now| {
        answer(
            choose(run, now, &["a.epub"]),
            now,
            SEND_ANYWAY,
            Decision::Accept,
        )
    };
    let through = taken(sending(choosing_without_a_list().reply(50, OK), 60), 70, 1);
    assert_eq!(opcodes(through.last()), []);
    assert!(
        through
            .last()
            .contains(&Output::ListUnread(ListFault::Broken))
    );
    let second = choose(through, 80, &["a.epub"]);
    assert_eq!(asked(&second), Some(SEND_ANYWAY));
    let done = answer(second, 90, SEND_ANYWAY, Decision::Decline);
    assert_eq!(
        sends(&done),
        [[Fate::Delivered], [unread(ListFault::Broken)]]
    );
}

#[rstest]
#[case::with_nothing_owed(choosing_without_a_list().reply(50, OK), 0)]
#[case::with_a_keepalive_owed(choosing_without_a_list().reply(50, OK).handle(5_050, Input::Tick), 1)]
#[case::with_the_rest_of_the_list_still_coming(choosing_without_a_list(), 1)]
fn a_reader_whose_books_are_all_left_out_stays(#[case] run: Run, #[case] owed: usize) {
    let left_out = answer(
        choose(run, 5_060, &["a.epub"]),
        5_070,
        SEND_ANYWAY,
        Decision::Decline,
    );
    assert_eq!(sends(&left_out), [[unread(ListFault::Broken)]]);
    assert_eq!(opcodes(left_out.last()), []);
    let second = (0..owed).fold(left_out, |run, _| run.reply(5_080, OK));
    assert!(stays(&second));
    let sending = answer(
        choose(second, 5_090, &["a.epub"]),
        5_100,
        SEND_ANYWAY,
        Decision::Accept,
    );
    assert_eq!(opcodes(sending.last()), [Opcode::SendBook]);
}

#[test]
fn a_reader_whose_list_breaks_when_nothing_may_be_replaced_stays() {
    let given_up = Run::start(with_its_books(Replacement::Never, &["a.epub"]))
        .handshake()
        .reply(30, &count(2))
        .reply(40, r#"[0,"a.epub"]"#);
    assert_eq!(opcodes(given_up.last()), [Opcode::Noop]);
    assert_eq!(sends(&given_up), [[unread(ListFault::Broken)]]);
    let drained = given_up.reply(50, &listed("a.epub", OURS)).reply(60, OK);
    assert!(stays(&drained));
    let second = choose(drained, 70, &["b.epub"]);
    assert_eq!(sends(&second).len(), 2);
    assert!(stays(&second));
}

/// The answer to it isn't one to the book's announcement.
#[test]
fn a_keepalive_that_is_owed_is_answered_before_the_next_send() {
    let waiting = after_c().handle(5_060, Input::Tick);
    assert_eq!(opcodes(waiting.last()), [Opcode::Noop]);
    let second = choose(waiting, 5_070, &["d.epub"]);
    assert_eq!(opcodes(second.last()), []);
    let answered = second.reply(5_080, OK);
    assert_eq!(opcodes(answered.last()), [Opcode::SendBook]);
    let streams = |output: &Output| matches!(output, Output::Stream { .. });
    assert!(!answered.last().iter().any(streams));
}

#[rstest]
#[case::before_it_is_taken(0)]
#[case::while_it_is_sent(1)]
#[case::once_it_is_through(2)]
fn a_stop_during_the_last_book_lets_the_reader_go_after_it(#[case] steps: usize) {
    let inputs: [&dyn Fn(Run) -> Run; 2] = [&|run| run.reply(50, OK), &|run| {
        run.handle(50, Input::BookStreamed)
    }];
    let through =
        |run, steps: &[&dyn Fn(Run) -> Run]| steps.iter().fold(run, |run, step| step(run));
    let (before, after) = inputs.split_at(steps);
    let stopped = through(choose(choosing(ASK), 50, &["c.epub"]), before).handle(50, Input::Cancel);
    let barrier = through(stopped, after);
    assert!(stays(&barrier));
    let ejecting = barrier.reply(60, FREE_SPACE);
    assert!(ejects(&ejecting));
    let ended = ejecting.reply(70, OK);
    assert_eq!(ended.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&ended), [Fate::Delivered]);
    assert_eq!(sends(&ended), Vec::<Vec<Fate>>::new());
}

#[test]
fn a_stop_with_more_to_send_is_a_cancelled_end() {
    let streaming = choose(choosing(ASK), 50, &["c.epub", "d.epub"]).reply(60, OK);
    let barrier = streaming
        .handle(65, Input::Cancel)
        .handle(70, Input::BookStreamed);
    assert!(stays(&barrier));
    let ended = barrier.reply(80, FREE_SPACE).reply(90, OK);
    assert_eq!(ended.end().unwrap().reason, EndReason::Cancelled);
    assert_eq!(fates(&ended), [Fate::Delivered, Fate::NotSent]);
}

#[test]
fn a_stop_after_a_send_ejects_and_ends_without_books() {
    let stopped = after_c().handle(70, Input::Cancel);
    assert!(ejects(&stopped));
    let end = stopped.reply(80, OK);
    assert_eq!(end.end().unwrap().reason, EndReason::Cancelled);
    assert!(end.end().unwrap().outcomes.is_empty());
}

#[test]
fn a_reader_that_leaves_after_a_send_takes_no_books_with_it() {
    let left = after_c().handle(70, Input::PeerClosed);
    let end = left.end().unwrap();
    assert_eq!(
        end.reason,
        EndReason::Failed(SessionError::PeerClosed { awaiting: None })
    );
    assert!(end.outcomes.is_empty());
    assert_eq!(sends(&left), [[Fate::Delivered]]);
}
