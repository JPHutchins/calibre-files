// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{
    AnswerReplacement, BookFile, BookIndex, BookLength, BookOutcome, EventKind, Fate, LeftOut,
    ListFault, Milliseconds, ReplacementAnswer, ReplacementQuestion,
};
use rstest::rstest;

use super::{SESSION, completed, connected, event};
use crate::boundary::{Action, Answer, CoreRequest, Input, Output, Question};
use crate::model::Model;
use crate::notice::{Notice, Numbered};
use crate::view::{Confirming, OnReader};

fn file(place: u32) -> BookFile {
    BookFile(format!("/books/{place}.epub").into())
}

fn numbered(place: u32, of: u32) -> Numbered {
    Numbered {
        index: BookIndex(place),
        of: usize::try_from(of).unwrap(),
        file: Some(file(place)),
    }
}

fn compared(same: &[u32], different: &[u32]) -> Input {
    let indices = |places: &[u32]| places.iter().copied().map(BookIndex).collect();
    event(EventKind::BooksCompared {
        same: indices(same),
        different: indices(different),
    })
}

pub(super) fn requested(question: ReplacementQuestion) -> Input {
    event(EventKind::ReplacementRequested {
        question,
        remaining: Milliseconds(120_000),
    })
}

fn settled(answer: ReplacementAnswer) -> Input {
    event(EventKind::ReplacementSettled { answer })
}

fn answer(answer: Answer) -> Input {
    Input::Action(Action::Answer(answer))
}

fn finished(place: u32, fate: Fate) -> Input {
    event(EventKind::BookFinished {
        index: BookIndex(place),
        outcome: BookOutcome::Sent(fate),
    })
}

/// Only what was caused, as [`Output::Observed`] repeats the inputs.
fn run(books: u32, inputs: impl IntoIterator<Item = Input>) -> (Model, Vec<Output>) {
    let model = Model::new((0..books).map(file).collect());
    [Input::Checked, event(connected())]
        .into_iter()
        .chain(inputs)
        .fold((model, Vec::new()), |(model, _), input| {
            let (model, outputs) = model.step(input);
            (
                model,
                outputs
                    .into_iter()
                    .filter(|output| !matches!(output, Output::Observed(_)))
                    .collect(),
            )
        })
}

/// What the last input caused.
fn last(books: u32, inputs: impl IntoIterator<Item = Input>) -> Vec<Output> {
    run(books, inputs).1
}

#[test]
fn each_book_shows_whether_the_reader_has_it() {
    let (model, outputs) = run(3, [compared(&[0], &[2])]);
    assert_eq!(outputs, []);
    assert_eq!(
        model
            .view()
            .books
            .iter()
            .map(|book| book.on_reader)
            .collect::<Vec<_>>(),
        [Some(OnReader::Same), None, Some(OnReader::Different)]
    );
}

#[rstest]
#[case(Answer::Yes, true)]
#[case(Answer::No, false)]
fn the_different_versions_are_asked_about_and_the_answer_settles_them(
    #[case] given: Answer,
    #[case] accept: bool,
) {
    let (model, asked) = run(
        3,
        [
            compared(&[0], &[1, 2]),
            requested(ReplacementQuestion::Replace),
        ],
    );
    let question = Question::Replace {
        books: Box::new([file(1), file(2)]),
    };
    assert_eq!(model.view().asking(), Some(&question));
    assert_eq!(asked, [Output::Ask(question)]);
    let (model, answered) = model.step(answer(given));
    assert_eq!(
        answered,
        [Output::Request(CoreRequest::Replace(AnswerReplacement {
            session: SESSION,
            question: ReplacementQuestion::Replace,
            accept,
        }))]
    );
    assert_eq!(model.view().asking(), None);
    assert_eq!(model.view().replacement, Confirming::Answered(given));
    assert_eq!(model.step(answer(Answer::Yes)).1, []);
}

#[rstest]
fn an_unread_list_is_asked_about_and_the_answer_names_its_fault(
    #[values(ListFault::TooLong, ListFault::Broken, ListFault::Late)] fault: ListFault,
) {
    let question = ReplacementQuestion::SendAnyway { fault };
    let (model, asked) = run(1, [requested(question)]);
    assert_eq!(asked, [Output::Ask(Question::SendAnyway { fault })]);
    assert_eq!(
        model.step(answer(Answer::Yes)).1,
        [Output::Request(CoreRequest::Replace(AnswerReplacement {
            session: SESSION,
            question,
            accept: true,
        }))]
    );
}

#[test]
fn each_question_has_an_answer_of_its_own() {
    let confirmation = event(EventKind::ConfirmationRequested {
        remaining: Some(Milliseconds(120_000)),
    });
    let (model, _) = run(
        1,
        [
            confirmation,
            answer(Answer::Yes),
            compared(&[], &[0]),
            requested(ReplacementQuestion::Replace),
        ],
    );
    assert!(matches!(
        model.view().asking(),
        Some(Question::Replace { .. })
    ));
    let (model, _) = model.step(answer(Answer::No));
    assert_eq!(
        (&model.view().confirmation, &model.view().replacement),
        (
            &Confirming::Answered(Answer::Yes),
            &Confirming::Answered(Answer::No)
        )
    );
}

#[test]
fn more_books_than_the_question_names_are_each_told_before_it() {
    let asked = |different: &[u32]| {
        last(
            9,
            [
                compared(&[0], different),
                requested(ReplacementQuestion::Replace),
            ],
        )
    };
    assert_eq!(asked(&[2, 4, 6]).len(), 1);
    let outputs = asked(&[2, 4, 6, 8]);
    assert!(matches!(outputs.last(), Some(Output::Ask(_))));
    assert_eq!(
        outputs.get(..4),
        Some(
            [2, 4, 6, 8]
                .map(|place| Output::Notice(Notice::DifferentVersion {
                    book: numbered(place, 9),
                }))
                .as_slice()
        )
    );
}

#[test]
fn asking_again_tells_the_books_no_second_time() {
    assert_eq!(
        last(
            4,
            [
                compared(&[], &[0, 1, 2, 3]),
                requested(ReplacementQuestion::Replace),
                requested(ReplacementQuestion::Replace),
            ],
        ),
        []
    );
}

#[test]
fn a_stop_closes_the_question() {
    let (model, _) = run(
        1,
        [
            compared(&[], &[0]),
            requested(ReplacementQuestion::Replace),
            Input::Action(Action::Stop),
        ],
    );
    assert_eq!(model.view().replacement, Confirming::Unanswered);
    assert_eq!(model.step(answer(Answer::Yes)).1, []);
}

#[test]
fn a_book_left_out_before_the_reader_came_is_not_counted_in_the_confirmation() {
    let asked = last(
        3,
        [
            event(EventKind::BookFinished {
                index: BookIndex(1),
                outcome: BookOutcome::SameNameAs(BookIndex(0)),
            }),
            event(EventKind::ConfirmationRequested {
                remaining: Some(Milliseconds(120_000)),
            }),
        ],
    );
    assert!(matches!(
        asked.as_slice(),
        [Output::Ask(Question::Send { books: Some(2), .. })]
    ));
}

#[test]
fn a_question_that_nobody_answered_in_time_says_so_and_takes_no_answer() {
    let (model, outputs) = run(
        1,
        [
            compared(&[], &[0]),
            requested(ReplacementQuestion::Replace),
            settled(ReplacementAnswer::Unanswered),
        ],
    );
    assert_eq!(outputs, [Output::Notice(Notice::NobodyAnswered)]);
    assert_eq!(model.view().replacement, Confirming::Unanswered);
    assert_eq!(model.step(answer(Answer::Yes)).1, []);
}

#[rstest]
#[case(ReplacementAnswer::Accepted, Answer::Yes)]
#[case(ReplacementAnswer::Declined, Answer::No)]
fn an_answer_that_the_core_took_is_nothing_to_tell(
    #[case] taken: ReplacementAnswer,
    #[case] given: Answer,
) {
    let (model, outputs) = run(1, [requested(ReplacementQuestion::Replace), settled(taken)]);
    assert_eq!(outputs, []);
    assert_eq!(model.view().replacement, Confirming::Answered(given));
}

#[rstest]
fn a_book_left_out_unasked_says_how_to_send_it(
    #[values(
        LeftOut::DifferentOnReader,
        LeftOut::ListUnread(ListFault::TooLong),
        LeftOut::ListUnread(ListFault::Broken),
        LeftOut::ListUnread(ListFault::Late)
    )]
    why: LeftOut,
) {
    let fate = Fate::LeftOut { why };
    assert_eq!(
        last(1, [finished(0, fate.clone())]),
        [Output::Notice(Notice::KeptUnasked {
            book: numbered(0, 1),
            why,
        })]
    );
    let declined = [
        requested(match why {
            LeftOut::DifferentOnReader => ReplacementQuestion::Replace,
            LeftOut::ListUnread(fault) => ReplacementQuestion::SendAnyway { fault },
        }),
        answer(Answer::No),
        finished(0, fate.clone()),
    ];
    assert_eq!(
        last(1, declined),
        [Output::Notice(Notice::Finished {
            book: numbered(0, 1),
            outcome: BookOutcome::Sent(fate),
        })]
    );
}

#[test]
fn a_book_that_is_sent_says_whether_the_reader_has_it() {
    use calibre_files_protocol::Lpath;

    let length = BookLength::new(1000).unwrap();
    let sending = |same: &[u32], different: &[u32]| {
        last(
            1,
            [
                compared(same, different),
                event(EventKind::BookStarted {
                    index: BookIndex(0),
                    lpath: Lpath::new("0.epub").unwrap(),
                    length,
                }),
            ],
        )
    };
    let told = |on_reader| {
        [Output::Notice(Notice::Sending {
            book: numbered(0, 1),
            length,
            on_reader,
        })]
    };
    assert_eq!(sending(&[0], &[]), told(Some(OnReader::Same)));
    assert_eq!(sending(&[], &[0]), told(Some(OnReader::Different)));
    assert_eq!(sending(&[], &[]), told(None));
}

#[test]
fn the_end_closes_the_question() {
    let (model, _) = run(
        2,
        [
            compared(&[], &[0]),
            requested(ReplacementQuestion::Replace),
            completed(),
        ],
    );
    assert_eq!(model.view().asking(), None);
    assert_eq!(model.view().replacement, Confirming::Unanswered);
}

#[rstest]
fn a_question_about_the_readers_books_isnt_asked_after_a_stop(
    #[values(
        ReplacementQuestion::Replace,
        ReplacementQuestion::SendAnyway { fault: ListFault::Late }
    )]
    question: ReplacementQuestion,
) {
    let (model, outputs) = run(
        4,
        [
            compared(&[], &[0, 1, 2, 3]),
            Input::Action(Action::Stop),
            requested(question),
        ],
    );
    assert_eq!(outputs, []);
    assert_eq!(model.view().asking(), None);
}
