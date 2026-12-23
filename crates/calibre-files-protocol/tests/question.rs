// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use calibre_files_protocol::{
    Confirmation, Decision, EndReason, Fate, Input, InputKind, LIST_DEADLINE, ListFault, Millis,
    Opcode, Output, Plan, ProtocolTrace, Replacement, ReplacementAnswer, ReplacementQuestion,
    SessionError,
};
use common::driver::{OK, Run, plan};
use common::listing::{
    DIFFERENT, OURS, THEIRS, count, fates, listed, next_timer, on_reader, opcodes,
    through_the_books, unread,
};
use rstest::rstest;

const TIMEOUT: u64 = 60_000;
const BROKEN: ReplacementQuestion = ReplacementQuestion::SendAnyway {
    fault: ListFault::Broken,
};
fn asking(lpaths: &[&str]) -> Plan {
    Plan {
        replacement: Replacement::Ask {
            timeout: Millis(TIMEOUT),
        },
        ..plan(lpaths)
    }
}

/// `a.epub` is new to the reader, `b.epub` a different version; asked at 40.
fn replace_asked() -> Run {
    Run::start(asking(&["a.epub", "b.epub"]))
        .handshake()
        .reply(30, &count(1))
        .reply(40, &listed("b.epub", THEIRS))
}

/// With two entries of the list still to come; asked at 40.
fn send_anyway_asked() -> Run {
    Run::start(asking(&["a.epub", "b.epub"]))
        .handshake()
        .reply(30, &count(3))
        .reply(40, r#"[0,"a.epub"]"#)
}

fn answer(run: Run, now: u64, question: ReplacementQuestion, decision: Decision) -> Run {
    run.handle(now, Input::AnswerReplacement { question, decision })
}

fn asked(run: &Run) -> Option<(ReplacementQuestion, Millis)> {
    run.last().iter().find_map(|output| match output {
        Output::AwaitingReplacement { question, until } => Some((*question, *until)),
        _ => None,
    })
}

fn settled(run: &Run) -> Vec<ReplacementAnswer> {
    run.outputs()
        .filter_map(|output| match output {
            Output::ReplacementSettled(answer) => Some(*answer),
            _ => None,
        })
        .collect()
}

#[test]
fn different_versions_are_asked_about_once_the_list_is_through() {
    let run = replace_asked();
    assert_eq!(on_reader(&run).unwrap().different.len(), 1);
    assert_eq!(
        asked(&run),
        Some((ReplacementQuestion::Replace, Millis(40 + TIMEOUT)))
    );
    assert_eq!(opcodes(run.last()), []);
}

#[test]
fn nothing_is_asked_when_no_version_differs() {
    let run = Run::start(asking(&["a.epub"]))
        .handshake()
        .reply(30, &count(1))
        .reply(40, &listed("a.epub", OURS));
    assert_eq!(asked(&run), None);
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
}

#[test]
fn a_yes_replaces_the_different_version() {
    let run = answer(
        replace_asked(),
        1_000,
        ReplacementQuestion::Replace,
        Decision::Accept,
    );
    assert_eq!(settled(&run), [ReplacementAnswer::Accepted]);
    assert_eq!(opcodes(run.last()), [Opcode::SendBook]);
    assert_eq!(
        fates(&through_the_books(run, 2)),
        [Fate::Delivered, Fate::Delivered]
    );
}

#[rstest]
#[case::no(1_000, Input::AnswerReplacement { question: ReplacementQuestion::Replace, decision: Decision::Decline }, ReplacementAnswer::Declined)]
#[case::no_answer(40 + TIMEOUT, Input::Tick, ReplacementAnswer::Unanswered)]
fn without_a_yes_the_different_version_stays_and_the_rest_is_sent(
    #[case] now: u64,
    #[case] input: Input<'static>,
    #[case] settled_as: ReplacementAnswer,
) {
    let run = replace_asked().handle(now, input);
    assert_eq!(settled(&run), [settled_as]);
    let ended = through_the_books(run, 1);
    assert_eq!(ended.end().unwrap().reason, EndReason::Completed);
    assert_eq!(fates(&ended), [Fate::Delivered, DIFFERENT]);
}

#[test]
fn an_unanswered_question_stays_open_until_its_deadline() {
    let run = replace_asked()
        .handle(5_040, Input::Tick)
        .reply(5_050, OK)
        .handle(39 + TIMEOUT, Input::Tick);
    assert_eq!(settled(&run), []);
}

#[test]
fn an_unread_list_is_asked_about_at_once_while_the_rest_of_it_arrives() {
    let run = send_anyway_asked();
    assert_eq!(asked(&run), Some((BROKEN, Millis(40 + TIMEOUT))));
    assert_eq!(opcodes(run.last()), [Opcode::Noop]);
    assert!(on_reader(&run).is_none());
    let more = run
        .reply(50, &listed("a.epub", OURS))
        .reply(10_000, &listed("b.epub", OURS));
    assert!(more.end().is_none() && settled(&more).is_empty());
    assert_eq!(next_timer(&more), Some(Millis(20_000)));
}

#[test]
fn keepalives_start_once_the_rest_of_the_list_has_arrived() {
    let drained = send_anyway_asked().reply(50, OK);
    assert!(
        drained
            .last()
            .contains(&Output::Trace(ProtocolTrace::ListDrained))
    );
    assert_eq!(next_timer(&drained), Some(Millis(5_050)));
    let alive = drained.handle(5_050, Input::Tick);
    assert_eq!(opcodes(alive.last()), [Opcode::Noop]);
}

#[test]
fn keepalives_go_out_five_seconds_after_each_reply_while_the_user_is_asked() {
    let first = replace_asked().handle(5_040, Input::Tick);
    assert_eq!(opcodes(first.last()), [Opcode::Noop]);
    let waiting = first.reply(5_100, OK).handle(10_099, Input::Tick);
    assert_eq!(opcodes(waiting.last()), []);
    let second = waiting.handle(10_100, Input::Tick);
    assert_eq!(opcodes(second.last()), [Opcode::Noop]);
    let lost = second.handle(20_100, Input::Tick);
    assert_eq!(
        lost.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop
        })
    );
}

#[rstest]
#[case::yes(Decision::Accept, &[Fate::Delivered, Fate::Delivered])]
#[case::no(Decision::Decline, &[Fate::Delivered, DIFFERENT])]
fn an_answer_while_a_keepalive_is_owed_waits_for_its_reply(
    #[case] decision: Decision,
    #[case] expected: &[Fate],
) {
    let answered = answer(
        replace_asked().handle(5_040, Input::Tick),
        5_500,
        ReplacementQuestion::Replace,
        decision,
    );
    assert_eq!(opcodes(answered.last()), []);
    let sending = answered.reply(5_600, OK);
    assert_eq!(opcodes(sending.last()), [Opcode::SendBook]);
    let sent = expected
        .iter()
        .filter(|fate| **fate == Fate::Delivered)
        .count();
    assert_eq!(fates(&through_the_books(sending, sent)), expected);
}

#[test]
fn send_anyway_sends_every_book_after_the_rest_of_the_list() {
    let answered = answer(send_anyway_asked(), 1_000, BROKEN, Decision::Accept)
        .reply(1_100, &listed("a.epub", OURS));
    assert_eq!(opcodes(answered.last()), []);
    let sending = answered.reply(1_200, OK);
    assert_eq!(opcodes(sending.last()), [Opcode::SendBook]);
    assert_eq!(
        fates(&through_the_books(sending, 2)),
        [Fate::Delivered, Fate::Delivered]
    );
}

#[test]
fn after_send_anyway_the_rest_of_the_list_may_pause_for_ten_seconds() {
    let accepted = answer(send_anyway_asked(), 9_000, BROKEN, Decision::Accept);
    assert_eq!(next_timer(&accepted), Some(Millis(19_000)));
    let paused = accepted
        .reply(18_999, &listed("a.epub", OURS))
        .handle(28_998, Input::Tick);
    assert!(paused.end().is_none());
    let lost = paused.handle(28_999, Input::Tick);
    assert_eq!(
        lost.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop
        })
    );
    assert_eq!(fates(&lost), [Fate::NotSent, Fate::NotSent]);
}

#[rstest]
#[case::left_alone(send_anyway_asked())]
#[case::given_more_time(send_anyway_asked().handle(9_000, Input::ExtendConfirmation { by: Millis(30_000) }))]
fn a_reader_silent_for_ten_seconds_while_send_anyway_is_asked_ends_the_session(#[case] run: Run) {
    let waiting = run.handle(10_039, Input::Tick);
    assert!(waiting.end().is_none());
    assert_eq!(next_timer(&waiting), Some(Millis(10_040)));
    let lost = waiting.handle(10_040, Input::Tick);
    assert_eq!(settled(&lost), []);
    assert_eq!(
        lost.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop
        })
    );
    assert_eq!(fates(&lost), [Fate::NotSent, Fate::NotSent]);
}

/// The two minutes of the list are up at 120 020.
#[test]
fn send_anyway_can_be_answered_after_the_two_minutes_of_the_list() {
    const LATE: ReplacementQuestion = ReplacementQuestion::SendAnyway {
        fault: ListFault::Late,
    };
    let arriving = (1..=17).fold(
        Run::start(asking(&["a.epub", "b.epub"]))
            .handshake()
            .reply(30, &count(100)),
        |run, entry| run.reply(entry * 9_900, &listed("a.epub", OURS)),
    );
    assert!(arriving.outputs().any(|output| matches!(
        output,
        Output::AwaitingReplacement { question, .. } if *question == LATE
    )));
    assert!(arriving.end().is_none() && settled(&arriving).is_empty());
    let sending = answer(arriving, 170_000, LATE, Decision::Accept).reply(170_100, OK);
    assert_eq!(settled(&sending), [ReplacementAnswer::Accepted]);
    assert_eq!(opcodes(sending.last()), [Opcode::SendBook]);
}

#[test]
fn after_send_anyway_the_rest_of_the_list_may_take_two_minutes() {
    let accepted = answer(send_anyway_asked(), 1_000, BROKEN, Decision::Accept);
    let deadline = 1_000 + LIST_DEADLINE.0;
    let arriving = (1..=12)
        .map(|entry| 1_000 + entry * 9_900)
        .chain([deadline - 1])
        .fold(accepted, |run, now| run.reply(now, &listed("a.epub", OURS)));
    assert!(arriving.end().is_none());
    let late = arriving.reply(deadline, &listed("a.epub", OURS));
    assert!(matches!(
        late.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout { .. })
    ));
}

#[rstest]
#[case::no(1_000, Input::AnswerReplacement { question: BROKEN, decision: Decision::Decline }, ReplacementAnswer::Declined)]
#[case::no_answer(40 + TIMEOUT, Input::Tick, ReplacementAnswer::Unanswered)]
fn without_a_yes_to_send_anyway_every_book_is_left_out(
    #[case] now: u64,
    #[case] input: Input<'static>,
    #[case] settled_as: ReplacementAnswer,
) {
    let run = send_anyway_asked().handle(now, input);
    assert_eq!(settled(&run), [settled_as]);
    assert_eq!(opcodes(run.last()), []);
    let ejecting = run.reply(now, &listed("a.epub", OURS)).reply(now, OK);
    assert_eq!(opcodes(ejecting.last()), [Opcode::Noop]);
    let ended = ejecting.reply(now, OK);
    assert_eq!(ended.end().unwrap().reason, EndReason::Completed);
    assert_eq!(
        fates(&ended),
        [unread(ListFault::Broken), unread(ListFault::Broken)]
    );
}

#[rstest]
#[case::no(1_000, Input::AnswerReplacement { question: BROKEN, decision: Decision::Decline }, EndReason::Completed, unread(ListFault::Broken))]
#[case::no_answer(40 + TIMEOUT, Input::Tick, EndReason::Completed, unread(ListFault::Broken))]
#[case::a_stop(1_000, Input::Cancel, EndReason::Cancelled, Fate::NotSent)]
fn without_a_yes_to_send_anyway_the_rest_of_the_list_has_ten_seconds_in_all(
    #[case] closed: u64,
    #[case] input: Input<'static>,
    #[case] reason: EndReason,
    #[case] fate: Fate,
) {
    let entry_at = |run: Run, now| run.reply(now, &listed("a.epub", OURS));
    let asked = [9_900, 19_800, 29_700, 39_600, 49_500, 59_400]
        .into_iter()
        .take_while(|now| *now < closed)
        .fold(send_anyway_asked(), entry_at);
    let arriving = [closed.strict_add(5_000), closed.strict_add(9_999)]
        .into_iter()
        .fold(asked.handle(closed, input), entry_at);
    assert!(arriving.end().is_none());
    let ended = entry_at(arriving, closed.strict_add(10_000));
    assert_eq!(ended.end().unwrap().reason, reason);
    assert_eq!(fates(&ended), [fate.clone(), fate]);
}

#[rstest]
#[case::replace(replace_asked(), "[12,{}]".to_owned())]
#[case::send_anyway(send_anyway_asked(), listed("a.epub", OURS))]
fn a_reader_that_never_stops_sending_doesnt_hold_the_question_open(
    #[case] run: Run,
    #[case] message: String,
) {
    let run = run.reply(40 + TIMEOUT, &message);
    assert_eq!(settled(&run), [ReplacementAnswer::Unanswered]);
}

#[test]
fn a_question_that_times_out_with_its_keepalive_ends_at_once() {
    let run = Run::start(Plan {
        replacement: Replacement::Ask {
            timeout: Millis(15_000),
        },
        ..plan(&["a.epub"])
    })
    .handshake()
    .reply(30, &count(1))
    .reply(40, &listed("a.epub", THEIRS))
    .handle(5_040, Input::Tick)
    .handle(15_040, Input::Tick);
    assert_eq!(settled(&run), [ReplacementAnswer::Unanswered]);
    assert_eq!(
        run.end().unwrap().reason,
        EndReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop
        })
    );
}

#[test]
fn a_question_without_any_time_is_settled_as_soon_as_it_is_asked() {
    let run = Run::start(Plan {
        replacement: Replacement::Ask { timeout: Millis(0) },
        ..plan(&["a.epub"])
    })
    .handshake()
    .handle(10_020, Input::Tick);
    assert_eq!(settled(&run), [ReplacementAnswer::Unanswered]);
    assert_eq!(next_timer(&run), Some(Millis(20_020)));
}

#[rstest]
#[case::replace(replace_asked(), ReplacementQuestion::Replace)]
#[case::send_anyway(send_anyway_asked(), BROKEN)]
fn extending_moves_the_open_questions_deadline(
    #[case] run: Run,
    #[case] question: ReplacementQuestion,
) {
    let extended = run.handle(1_000, Input::ExtendConfirmation { by: Millis(30_000) });
    assert_eq!(
        asked(&extended),
        Some((question, Millis(40 + TIMEOUT + 30_000)))
    );
}

#[rstest]
#[case::send_anyway_to_replace(replace_asked(), BROKEN)]
#[case::replace_to_send_anyway(send_anyway_asked(), ReplacementQuestion::Replace)]
#[case::another_fault(send_anyway_asked(), ReplacementQuestion::SendAnyway { fault: ListFault::Late })]
#[case::before_any_question(Run::start(asking(&["a.epub"])).handshake(), ReplacementQuestion::Replace)]
fn an_answer_to_a_question_that_wasnt_asked_is_out_of_order(
    #[case] run: Run,
    #[case] question: ReplacementQuestion,
) {
    let answered = answer(run, 1_000, question, Decision::Accept);
    assert_eq!(settled(&answered), []);
    assert_eq!(
        answered.end().unwrap().reason,
        EndReason::Failed(SessionError::OutOfOrderInput {
            input: InputKind::AnswerReplacement
        })
    );
}

#[test]
fn a_late_answer_to_the_confirmation_doesnt_settle_the_question() {
    let run = Run::start(Plan {
        confirmation: Confirmation::Ask {
            timeout: Millis(TIMEOUT),
        },
        ..asking(&["a.epub"])
    })
    .handshake()
    .handle(25, Input::Confirm(Decision::Accept))
    .reply(30, &count(1))
    .reply(40, &listed("a.epub", THEIRS))
    .handle(50, Input::Confirm(Decision::Accept));
    assert!(settled(&run).is_empty() && run.end().is_none());
    assert_eq!(opcodes(run.last()), []);
}

#[test]
fn an_answer_or_more_time_after_the_question_was_settled_changes_nothing() {
    let run = answer(
        replace_asked(),
        1_000,
        ReplacementQuestion::Replace,
        Decision::Decline,
    );
    let late = answer(run, 1_001, ReplacementQuestion::Replace, Decision::Accept)
        .handle(1_002, Input::ExtendConfirmation { by: Millis(1_000) });
    assert_eq!(settled(&late), [ReplacementAnswer::Declined]);
    assert_eq!(
        fates(&through_the_books(late, 1)),
        [Fate::Delivered, DIFFERENT]
    );
}

#[rstest]
#[case::replace(replace_asked(), &[Opcode::Noop])]
#[case::keepalive_owed(replace_asked().handle(5_040, Input::Tick), &[])]
#[case::send_anyway(send_anyway_asked(), &[])]
#[case::rest_of_the_list(answer(send_anyway_asked(), 1_000, BROKEN, Decision::Accept), &[])]
fn a_stop_during_or_after_the_question_ejects_with_nothing_sent(
    #[case] run: Run,
    #[case] at_once: &[Opcode],
) {
    let stopped = run.handle(5_100, Input::Cancel);
    assert_eq!(opcodes(stopped.last()), at_once);
    let ended = stopped.reply(5_200, OK).reply(5_300, OK);
    assert_eq!(ended.end().unwrap().reason, EndReason::Cancelled);
    assert_eq!(fates(&ended), [Fate::NotSent, Fate::NotSent]);
}

#[test]
fn a_stop_behind_the_list_waits_ten_seconds_and_a_second_one_no_longer() {
    let stopped = answer(send_anyway_asked(), 1_000, BROKEN, Decision::Accept)
        .handle(2_000, Input::Cancel)
        .handle(5_000, Input::Cancel)
        .reply(11_999, &listed("a.epub", OURS));
    assert!(stopped.end().is_none());
    let ended = stopped.handle(12_000, Input::Tick);
    assert_eq!(ended.end().unwrap().reason, EndReason::Cancelled);
}

#[rstest]
#[case::replace(replace_asked(), None)]
#[case::send_anyway(send_anyway_asked(), Some(Opcode::Noop))]
fn the_reader_closing_during_the_question_fails_the_session(
    #[case] run: Run,
    #[case] awaiting: Option<Opcode>,
) {
    let ended = run.handle(1_000, Input::PeerClosed);
    assert_eq!(
        ended.end().unwrap().reason,
        EndReason::Failed(SessionError::PeerClosed { awaiting })
    );
    assert_eq!(fates(&ended), [Fate::NotSent, Fate::NotSent]);
}
