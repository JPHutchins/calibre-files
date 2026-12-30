// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{BookFile, BookOutcome, EventKind, Fate, ReportReason, SessionReport};
use calibre_files_protocol::DeclineReason;
use rstest::rstest;

use super::choosing::{
    DUNE, ENTER, HOBBIT, NOTHING_CHOSEN, STOP, after, answer, asked, caused, chosen, left, let_go,
    marked, marking, marks, opened, place, stepped,
};
use super::{SESSION, connected, ended, event, report};
use crate::boundary::{Action, Answer, Begin, CoreRequest, Ending, Input, Output};
use crate::model::Model;
use crate::notice::Notice;
use crate::pick::{Entry, Named};
use crate::view::{Confirming, Reader, Run};

const BACK: Input = Input::Action(Action::Back);

fn first_delivered(reason: ReportReason) -> SessionReport {
    report(
        reason,
        [Fate::Delivered, Fate::NotSent].map(BookOutcome::Sent),
    )
}

fn sent() -> Input {
    event(EventKind::SendEnded {
        report: first_delivered(ReportReason::Completed),
    })
}

/// Dune and Hobbit are on their way to a reader that was accepted over the list.
fn sending() -> Model {
    after(
        [
            event(connected()),
            asked(),
            answer(Answer::Yes),
            event(EventKind::ListRead),
        ]
        .into_iter()
        .chain(chosen())
        .chain([Input::Checked]),
    )
}

fn ticked(model: &Model) -> &[BookFile] {
    &model.view().choosing.as_ref().unwrap().picking.ticked
}

fn highlighted(model: &Model) -> &str {
    match model.view().choosing.as_ref().unwrap().picking.current() {
        Some(Entry::Book { file, .. }) => &file.0,
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_was_sent_is_marked_at_once_and_only_the_rest_stays_ticked() {
    let sending = sending();
    let tally = Output::Notice(Notice::Tally {
        delivered: 1,
        of: 2,
    });
    let over = Output::SendOver(Ending::Report(first_delivered(ReportReason::Completed)));
    assert_eq!(
        caused(&sending, sent()),
        [tally, over, marking(&[DUNE, HOBBIT])]
    );
    let result = stepped(sending, [sent(), marked(&[DUNE])]);
    assert_eq!(result.view().run, Run::Ended);
    assert_eq!(result.view().choosing, None);
    assert!(result.view().listening.is_some());
    assert_eq!(caused(&result, BACK), []);
    let list = result.step(BACK).0;
    assert_eq!(list.view().run, Run::Underway);
    assert_eq!(marks(&list), [DUNE]);
    assert_eq!(ticked(&list), [BookFile(HOBBIT.into())]);
    assert_eq!(highlighted(&list), HOBBIT);
}

#[test]
fn a_second_send_goes_over_the_same_session_without_asking_about_the_reader() {
    let list = stepped(sending(), [sent(), BACK]);
    assert_eq!(caused(&list, asked()), []);
    assert!(matches!(
        &*caused(&list.step(ENTER).0, Input::Checked),
        [Output::Request(CoreRequest::Send(send))]
            if send.session == SESSION && *send.books == [BookFile(HOBBIT.into())]
    ));
}

#[test]
fn a_second_send_asks_again_whether_to_replace_the_readers_books() {
    use calibre_files_core::ReplacementQuestion;

    use super::replacement::requested;
    use crate::boundary::Question;

    let question = ReplacementQuestion::Replace;
    let replaced = stepped(sending(), [requested(question), answer(Answer::Yes)]);
    assert_eq!(
        replaced.view().replacement,
        Confirming::Answered(Answer::Yes)
    );
    assert!(matches!(
        *caused(
            &stepped(replaced, [sent(), BACK, ENTER, Input::Checked]),
            requested(question)
        ),
        [Output::Ask(Question::Replace { .. })]
    ));
}

#[rstest]
#[case::nobody_came(ReportReason::NoDevice)]
#[case::declined(ReportReason::Declined(DeclineReason::User))]
fn after_a_session_that_ended_the_list_waits_for_a_reader_again(#[case] reason: ReportReason) {
    let result = sending().step(ended(&first_delivered(reason))).0;
    assert_eq!(result.view().run, Run::Ended);
    assert_eq!(result.view().listening, None);
    assert_eq!(caused(&result, BACK), [Output::Begin(Begin::Listening)]);
    let list = result.step(BACK).0;
    assert_eq!(list.view().reader, Reader::Unheard);
    assert_eq!(list.view().confirmation, Confirming::NotAsked);
    assert_eq!(ticked(&list), [BookFile(HOBBIT.into())]);
    assert!(matches!(
        *caused(&list.step(event(connected())).0, asked()),
        [Output::Ask(_)]
    ));
}

#[test]
fn a_reader_that_connects_beside_the_result_is_asked_about_over_the_list() {
    let result = stepped(sending(), [sent(), left(), event(connected())]);
    assert_eq!(caused(&result, asked()), []);
    let result = result.step(asked()).0;
    assert_eq!(result.view().asking(), None);
    assert!(matches!(*caused(&result, BACK), [Output::Ask(_)]));
    assert_eq!(caused(&result.step(left()).0, BACK), []);
}

#[test]
fn quitting_from_the_result_lets_the_reader_go_first_and_again_ends_at_once() {
    use super::cancel;

    let result = sending().step(sent()).0;
    assert_eq!(caused(&result, STOP), [cancel(CoreRequest::Cancel)]);
    let quitting = result.step(STOP).0;
    assert_eq!(quitting.view().run, Run::Stopped);
    assert_eq!(caused(&quitting, BACK), []);
    assert_eq!(caused(&quitting, let_go()), [NOTHING_CHOSEN]);
    assert_eq!(
        caused(&quitting, STOP),
        [cancel(CoreRequest::Abort), NOTHING_CHOSEN]
    );
}

#[test]
fn a_send_that_was_stopped_leads_nowhere() {
    let cancelled = first_delivered(ReportReason::Cancelled);
    assert_eq!(
        caused(&sending().step(STOP).0, ended(&cancelled)).last(),
        Some(&Output::Ended(Ending::Report(cancelled)))
    );
}

#[test]
fn a_named_book_that_no_row_can_show_isnt_ticked() {
    use calibre_files_core::{InputProblem, InvalidInputs, ProblemKind};

    use crate::boundary::Unstarted;

    let named: Box<[BookFile]> = [DUNE, HOBBIT, "/books/cover.jpg"]
        .map(|path| BookFile(path.into()))
        .into();
    let missing = Input::Unstarted(Unstarted::Invalid(InvalidInputs {
        problems: Box::new([InputProblem {
            book: BookFile(DUNE.into()),
            kind: ProblemKind::NotFound,
        }]),
    }));
    let model = Model::going_on(
        named.clone(),
        Named {
            folder: place(),
            files: named,
        },
    )
    .0;
    let list = stepped(model, [missing, BACK, opened()]);
    assert_eq!(ticked(&list), [BookFile(HOBBIT.into())]);
}

#[test]
fn a_hint_that_is_due_beside_the_result_or_over_the_list_isnt_given() {
    use crate::boundary::Timer;

    let due = Input::Due(Timer::FirewallHint);
    let result = after(chosen().into_iter().chain([
        Input::Checked,
        event(EventKind::SendEnded {
            report: first_delivered(ReportReason::NoDevice),
        }),
    ]));
    assert!(result.view().listening.is_some());
    assert_eq!(caused(&result, due.clone()), []);
    assert_eq!(caused(&result.step(BACK).0, due), []);
}

#[test]
fn named_books_lead_to_the_folder_of_the_first_one() {
    let named: Box<[BookFile]> = ["Hobbit", "Dune"].map(|name| BookFile(name.into())).into();
    let (model, first) = Model::going_on(
        named.clone(),
        Named {
            folder: place(),
            files: Box::new([BookFile(HOBBIT.into()), BookFile(DUNE.into())]),
        },
    );
    assert_eq!(first, [Output::Check(named)]);
    let nobody_came = ended(&first_delivered(ReportReason::NoDevice));
    let result = stepped(model, [Input::Checked, nobody_came]);
    assert_eq!(
        caused(&result, BACK),
        [Output::Read(place()), Output::Begin(Begin::Listening)]
    );
    let list = stepped(result, [BACK, opened()]);
    assert_eq!(ticked(&list), [BookFile(DUNE.into())]);
    assert_eq!(highlighted(&list), HOBBIT);
}
