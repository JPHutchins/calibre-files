// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{
    AddBooks, AddBooksError, BookFile, BookOutcome, EventKind, Fate, ReportReason, SendChosen,
};
use rstest::rstest;

use super::choosing::{
    DUNE, ENTER, HOBBIT, NOTHING_CHOSEN, STOP, after, answer, asked, caused, chosen, let_go, place,
    stepped,
};
use super::{SESSION, books, connected, ended, event, report};
use crate::boundary::{Action, Answer, Begin, CoreRequest, HandOver, Input, Output, Timer};
use crate::model::Model;
use crate::notice::Notice;
use crate::pick::Named;
use crate::view::Run;

const EMMA: &str = "/books/Emma - Austen.epub";
const TAKEN: Output = Output::HandedOver(HandOver::Taken);
const REFUSED: Output = Output::HandedOver(HandOver::Refused);
const NOT_ADDED: Input = Input::NotAdded(AddBooksError::ReaderConnected);

fn files(paths: &[&str]) -> Box<[BookFile]> {
    paths.iter().map(|&path| BookFile(path.into())).collect()
}

fn handed(paths: &[&str]) -> Input {
    Input::Handed(files(paths))
}

fn joined(books: usize) -> Output {
    Output::Notice(Notice::Joined { books })
}

fn check(paths: &[&str]) -> Output {
    Output::Check(files(paths))
}

fn add(paths: &[&str]) -> Output {
    Output::Request(CoreRequest::Add(AddBooks {
        session: SESSION,
        books: files(paths),
    }))
}

fn added(paths: &[&str]) -> Input {
    event(EventKind::BooksAdded {
        books: files(paths),
    })
}

fn sending(model: &Model) -> Vec<&str> {
    model
        .view()
        .books
        .iter()
        .map(|book| &*book.file.0)
        .collect()
}

fn ticked(model: &Model) -> Vec<&str> {
    let choosing = model.view().choosing.as_ref().unwrap();
    choosing
        .picking
        .ticked
        .iter()
        .map(|file| &*file.0)
        .collect()
}

/// Dune and Hobbit wait for a reader.
fn waiting() -> Model {
    after(chosen().into_iter().chain([Input::Checked]))
}

fn sent() -> Input {
    event(EventKind::SendEnded {
        report: report(
            ReportReason::Completed,
            [Fate::Delivered, Fate::Delivered].map(BookOutcome::Sent),
        ),
    })
}

fn both_ticked() -> impl Iterator<Item = Input> {
    chosen().into_iter().filter(|input| *input != ENTER)
}

#[test]
fn from_the_list_they_are_sent_next_and_the_ticks_stay() {
    let list = after(both_ticked());
    assert_eq!(
        caused(&list, handed(&[EMMA])),
        [check(&[EMMA]), Output::Start(Timer::FirewallHint), TAKEN]
    );
    let send = stepped(list, [handed(&[EMMA])]);
    assert_eq!(
        caused(&send, Input::Checked),
        [Output::Request(CoreRequest::Send(SendChosen {
            session: SESSION,
            books: files(&[EMMA]),
        }))]
    );
    let back = stepped(send, [Input::Checked, sent(), Input::Action(Action::Back)]);
    assert_eq!(ticked(&back), [DUNE, HOBBIT]);
}

#[test]
fn over_the_list_a_question_about_the_reader_stays_open() {
    let asking = after([event(connected()), asked()]);
    let question = asking.view().asking().cloned();
    let send = stepped(asking, [handed(&[EMMA])]);
    assert!(question.is_some());
    assert_eq!(send.view().asking().cloned(), question);
    assert!(matches!(
        &*caused(&send, answer(Answer::Yes)),
        [Output::Request(CoreRequest::Confirm(confirm))] if confirm.accept
    ));
}

#[test]
fn from_the_result_they_are_sent_next_over_the_session_that_is_there() {
    let result = stepped(waiting(), [event(connected()), sent()]);
    assert_eq!(result.view().run, Run::Ended);
    assert_eq!(
        caused(&result, handed(&[EMMA])),
        [check(&[EMMA]), Output::Start(Timer::FirewallHint), TAKEN]
    );
    let send = stepped(result, [handed(&[EMMA])]);
    assert_eq!(send.view().run, Run::Underway);
    assert_eq!(sending(&send), [EMMA]);
    assert!(matches!(
        &*caused(&send, Input::Checked),
        [Output::Request(CoreRequest::Send(chosen))] if chosen.session == SESSION
    ));
}

#[test]
fn from_the_result_of_a_session_that_ended_another_one_listens() {
    let nobody = report(
        ReportReason::NoDevice,
        [Fate::NotSent, Fate::NotSent].map(BookOutcome::Sent),
    );
    let result = stepped(waiting(), [ended(&nobody)]);
    assert_eq!(
        caused(&result, handed(&[EMMA])),
        [Output::Begin(Begin::Listening), check(&[EMMA]), TAKEN]
    );
}

#[test]
fn before_the_send_begins_they_join_it() {
    let checking = after(chosen());
    assert_eq!(caused(&checking, handed(&[EMMA])), [joined(1), TAKEN]);
    let more = stepped(checking, [handed(&[EMMA])]);
    assert_eq!(sending(&more), [DUNE, HOBBIT, EMMA]);
    assert!(matches!(
        &*caused(&more, Input::Checked),
        [Output::Request(CoreRequest::Send(send))] if send.books == files(&[DUNE, HOBBIT, EMMA])
    ));
}

#[test]
fn before_the_session_is_heard_of_they_join_the_checked_books() {
    let ready = stepped(
        Model::choosing(place()).0,
        [super::choosing::opened()]
            .into_iter()
            .chain(chosen())
            .chain([Input::Checked]),
    );
    assert_eq!(caused(&ready, handed(&[EMMA])), [joined(1), TAKEN]);
    let known = caused(
        &stepped(ready, [handed(&[EMMA])]),
        event(EventKind::SessionCreated { books: 0 }),
    );
    assert!(matches!(
        &*known,
        [Output::Request(CoreRequest::Send(send))] if send.books.len() == 3
    ));
}

#[test]
fn a_send_that_waits_for_a_reader_takes_them_once_the_core_has() {
    let waiting = waiting();
    assert_eq!(caused(&waiting, handed(&[EMMA])), [add(&[EMMA])]);
    let asked = stepped(waiting, [handed(&[EMMA])]);
    assert_eq!(sending(&asked), [DUNE, HOBBIT]);
    assert_eq!(caused(&asked, added(&[EMMA])), [joined(1), TAKEN]);
    assert_eq!(
        sending(&stepped(asked, [added(&[EMMA])])),
        [DUNE, HOBBIT, EMMA]
    );
}

#[test]
fn delivered_books_that_joined_lose_their_ticks_too() {
    let emma = after(both_ticked());
    let joined = stepped(
        emma,
        [
            handed(&[EMMA]),
            Input::Checked,
            handed(&[HOBBIT]),
            added(&[HOBBIT]),
            sent(),
            Input::Action(Action::Back),
        ],
    );
    assert_eq!(ticked(&joined), [DUNE]);
}

#[test]
fn a_send_whose_session_isnt_known_takes_them_as_soon_as_it_is() {
    let begun = Model::new(books()).step(Input::Checked).0;
    assert_eq!(caused(&begun, handed(&[EMMA])), []);
    assert_eq!(
        caused(
            &stepped(begun, [handed(&[EMMA])]),
            event(EventKind::SessionCreated { books: 2 })
        ),
        [add(&[EMMA])]
    );
}

#[test]
fn once_a_reader_has_connected_the_core_refuses_them_and_the_send_goes_on() {
    let asked = stepped(waiting(), [event(connected()), handed(&[EMMA])]);
    assert_eq!(caused(&asked, NOT_ADDED), [REFUSED]);
    let goes_on = stepped(asked, [NOT_ADDED]);
    assert_eq!(sending(&goes_on), [DUNE, HOBBIT]);
    assert_eq!(caused(&goes_on, handed(&[EMMA])), [add(&[EMMA])]);
}

#[test]
fn refused_by_a_send_that_has_ended_they_are_sent_next() {
    let result = stepped(waiting(), [event(connected()), handed(&[EMMA]), sent()]);
    assert_eq!(
        caused(&result, NOT_ADDED),
        [check(&[EMMA]), Output::Start(Timer::FirewallHint), TAKEN]
    );
}

#[test]
fn a_book_that_is_there_already_isnt_added_twice() {
    let waiting = waiting();
    assert_eq!(caused(&waiting, handed(&[DUNE])), [TAKEN]);
    assert_eq!(caused(&waiting, handed(&[DUNE, EMMA])), [add(&[EMMA])]);
    let checking = after(chosen());
    assert_eq!(caused(&checking, handed(&[HOBBIT])), [TAKEN]);
    assert_eq!(
        caused(&checking, handed(&[HOBBIT, EMMA])),
        [joined(1), TAKEN]
    );
}

#[test]
fn a_book_that_was_named_another_way_isnt_added_twice() {
    let named = Named {
        folder: place(),
        files: files(&[DUNE]),
    };
    let checking = Model::going_on(files(&["Dune - Herbert.epub"]), named).0;
    assert_eq!(caused(&checking, handed(&[DUNE])), [TAKEN]);
}

#[test]
fn others_are_refused_until_the_first_are_answered() {
    let asked = stepped(waiting(), [handed(&[EMMA])]);
    assert_eq!(caused(&asked, handed(&[EMMA])), [REFUSED]);
    assert_eq!(caused(&asked, added(&[EMMA])), [joined(1), TAKEN]);
}

#[rstest]
#[case::the_list_lets_its_reader_go(after([event(connected()), STOP]))]
#[case::the_result_lets_its_reader_go(stepped(waiting(), [event(connected()), sent(), STOP]))]
#[case::a_send_is_stopping(stepped(waiting(), [STOP]))]
#[case::the_end(after([STOP]))]
fn a_window_that_is_closing_takes_none(#[case] closing: Model) {
    assert_eq!(caused(&closing, handed(&[EMMA])), [REFUSED]);
}

#[test]
fn no_books_are_left_unanswered_at_the_end() {
    let begun = Model::new(books()).step(Input::Checked).0;
    let stopping = stepped(begun, [handed(&[EMMA])]);
    assert_eq!(caused(&stopping, STOP).last(), Some(&REFUSED));
    let asked = stepped(waiting(), [handed(&[EMMA]), event(connected()), sent()]);
    let over = caused(&stepped(asked, [STOP]), let_go());
    assert_eq!(over, [NOTHING_CHOSEN, REFUSED]);
}
