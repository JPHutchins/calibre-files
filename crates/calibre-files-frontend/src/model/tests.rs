// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod arriving;
mod choosing;
mod replacement;
mod result;

use core::net::Ipv4Addr;

use calibre_files_book::Text;
use calibre_files_core::{
    Address, AttemptFailure, BookFile, BookLength, BookOutcome, BookReport, Cancel, ConfirmDevice,
    DeviceIdentity, DeviceText, DiscoveryStatus, Event, EventKind, Milliseconds, ReportReason,
    SessionId, SessionReport, StartFailure, StartSendError,
};
use calibre_files_protocol::{BookIndex, Fate, Lpath, Opcode, PeerText, SessionError};

use super::Model;
use crate::boundary::{
    Action, Answer, CoreRequest, Ending, Input, Output, Question, Timer, Unstarted,
};
use crate::notice::{EndReason, Notice, Numbered};
use crate::view::{BookState, Confirming, Reader};

const SESSION: SessionId = SessionId(7);
const READER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 42);

fn books() -> Box<[BookFile]> {
    Box::new([
        BookFile("/books/Hobbit - Tolkien.epub".into()),
        BookFile("/books/Dune - Herbert.epub".into()),
    ])
}

fn text(raw: &str) -> DeviceText {
    DeviceText::from(&PeerText::from(raw))
}

fn event(kind: EventKind) -> Input {
    Input::Event(Event {
        session: SESSION,
        kind,
    })
}

fn listening(discovery: DiscoveryStatus) -> EventKind {
    EventKind::Listening {
        port: 9090,
        addresses: Box::new([Address {
            address: Ipv4Addr::new(192, 0, 2, 10),
            interface: Text::from("wlan0".to_owned()),
            primary: true,
        }]),
        discovery,
    }
}

fn identity() -> DeviceIdentity {
    DeviceIdentity {
        name: text("Kobo Libra"),
        app_version: text("v2026.07.1"),
        device_version: text("v2026.07.1"),
    }
}

fn connected() -> EventKind {
    EventKind::DeviceConnected {
        from: READER,
        identity: identity(),
    }
}

fn report(reason: ReportReason, outcomes: [BookOutcome; 2]) -> SessionReport {
    SessionReport {
        session: SESSION,
        reason,
        device: None,
        books: outcomes
            .into_iter()
            .map(|outcome| BookReport {
                book: BookFile("/books/Hobbit - Tolkien.epub".into()),
                lpath: None,
                outcome,
            })
            .collect(),
        attempts: 0,
    }
}

fn ended(report: &SessionReport) -> Input {
    event(EventKind::SessionEnded {
        report: report.clone(),
    })
}

fn run(inputs: impl IntoIterator<Item = Input>) -> (Model, Vec<Output>) {
    inputs.into_iter().fold(
        (Model::new(books()).step(Input::Checked).0, Vec::new()),
        |(model, outputs), input| {
            let (model, more) = model.step(input);
            (model, outputs.into_iter().chain(more).collect())
        },
    )
}

fn outputs(inputs: impl IntoIterator<Item = Input>) -> Vec<Output> {
    run(inputs).1
}

fn caused(inputs: impl IntoIterator<Item = Input>) -> Vec<Output> {
    outputs(inputs)
        .into_iter()
        .filter(|output| !matches!(output, Output::Observed(_)))
        .collect()
}

fn cancel(request: fn(Cancel) -> CoreRequest) -> Output {
    Output::Request(request(Cancel { session: SESSION }))
}

#[test]
fn listening_says_where_and_how_to_connect_and_starts_the_hint_timer() {
    let kind = listening(DiscoveryStatus::Answering { port: 54982 });
    let Input::Event(observed) = event(kind.clone()) else {
        unreachable!()
    };
    let EventKind::Listening { addresses, .. } = kind else {
        unreachable!()
    };
    assert_eq!(
        outputs([Input::Event(observed.clone())]),
        [
            Output::Observed(observed),
            Output::Notice(Notice::Listening {
                port: 9090,
                addresses,
            }),
            Output::Notice(Notice::Discovery {
                port: 9090,
                status: DiscoveryStatus::Answering { port: 54982 },
            }),
            Output::Start(Timer::FirewallHint),
        ]
    );
}

#[test]
fn without_discovery_it_says_so() {
    assert!(
        caused([event(listening(DiscoveryStatus::Unavailable))]).contains(&Output::Notice(
            Notice::Discovery {
                port: 9090,
                status: DiscoveryStatus::Unavailable
            }
        ))
    );
}

#[test]
fn the_firewall_hint_names_the_ports_unless_a_reader_was_heard() {
    let due = || Input::Due(Timer::FirewallHint);
    assert_eq!(
        caused([
            event(listening(DiscoveryStatus::Answering { port: 54982 })),
            due()
        ])
        .last(),
        Some(&Output::Notice(Notice::FirewallHint {
            tcp: 9090,
            discovery: Some(54982)
        }))
    );
    let heard = caused([
        event(listening(DiscoveryStatus::Off)),
        event(EventKind::DeviceDiscovered {
            from: READER,
            answered: true,
        }),
        due(),
    ]);
    assert!(
        !heard
            .iter()
            .any(|output| matches!(output, Output::Notice(Notice::FirewallHint { .. }))),
        "{heard:?}"
    );
    assert_eq!(caused([due()]), []);
}

#[test]
fn a_stop_before_the_session_is_known_is_asked_for_once_it_is() {
    let stop = || Input::Action(Action::Stop);
    assert_eq!(
        caused([
            stop(),
            stop(),
            event(listening(DiscoveryStatus::Off)),
            stop()
        ])
        .into_iter()
        .filter(|output| !matches!(
            output,
            Output::Notice(Notice::Listening { .. } | Notice::Discovery { .. })
        ))
        .collect::<Vec<_>>(),
        [
            Output::Notice(Notice::Stopping),
            cancel(CoreRequest::Cancel),
            cancel(CoreRequest::Abort),
            Output::Start(Timer::FirewallHint),
            cancel(CoreRequest::Abort),
        ]
    );
}

#[test]
fn a_stop_while_the_files_are_checked_ends_the_run_with_nothing_sent() {
    let (model, outputs) = Model::new(books()).step(Input::Action(Action::Stop));
    assert_eq!(
        outputs,
        [
            Output::Notice(Notice::Ended(EndReason::Cancelled)),
            Output::Notice(Notice::Tally {
                delivered: 0,
                of: 2
            }),
            Output::Ended(Ending::Stopped { books: 2 }),
        ]
    );
    assert!(model.view().books.iter().all(|book| book.state
        == BookState::Finished {
            outcome: BookOutcome::Sent(Fate::NotSent),
            length: None,
        }));
    assert_eq!(model.step(Input::Checked).1, []);
}

#[test]
fn a_stop_cancels_a_session_heard_of_before_the_files_were_said_to_be_checked() {
    let (model, _) = Model::new(books()).step(event(connected()));
    assert_eq!(
        model.step(Input::Action(Action::Stop)).1,
        [
            Output::Notice(Notice::Stopping),
            cancel(CoreRequest::Cancel)
        ]
    );
}

#[test]
fn a_second_stop_once_the_session_is_known_aborts_and_is_said_once() {
    let stop = || Input::Action(Action::Stop);
    assert_eq!(
        caused([event(connected()), stop(), stop()])
            .into_iter()
            .skip(1)
            .collect::<Vec<_>>(),
        [
            Output::Notice(Notice::Stopping),
            cancel(CoreRequest::Cancel),
            cancel(CoreRequest::Abort),
        ]
    );
}

#[test]
fn the_question_is_put_once_and_the_answer_confirms() {
    let requested = || {
        event(EventKind::ConfirmationRequested {
            remaining: Some(Milliseconds(120_000)),
        })
    };
    let question = Question::Send {
        books: Some(2),
        device: text("Kobo Libra"),
        from: READER,
    };
    let (model, outputs) = run([
        event(connected()),
        requested(),
        requested(),
        Input::Action(Action::Answer(Answer::Yes)),
    ]);
    assert_eq!(
        outputs
            .into_iter()
            .filter(|output| matches!(output, Output::Ask(_) | Output::Request(_)))
            .collect::<Vec<_>>(),
        [
            Output::Ask(question),
            Output::Request(CoreRequest::Confirm(ConfirmDevice {
                session: SESSION,
                accept: true
            })),
        ]
    );
    assert_eq!(model.view().confirmation, Confirming::Answered(Answer::Yes));
}

#[test]
fn an_answer_before_the_question_is_ignored_and_the_question_still_put() {
    let requested = event(EventKind::ConfirmationRequested {
        remaining: Some(Milliseconds(120_000)),
    });
    let (model, early) = run([
        event(connected()),
        Input::Action(Action::Answer(Answer::Yes)),
    ]);
    assert_eq!(model.view().confirmation, Confirming::NotAsked);
    assert!(
        !early
            .iter()
            .any(|output| matches!(output, Output::Request(_)))
    );
    let (model, asked) = model.step(requested);
    assert!(matches!(asked.last(), Some(Output::Ask(_))));
    assert!(matches!(model.view().confirmation, Confirming::Asking(_)));
}

#[test]
fn a_second_answer_changes_nothing() {
    let (model, _) = run([
        event(connected()),
        event(EventKind::ConfirmationRequested {
            remaining: Some(Milliseconds(120_000)),
        }),
        Input::Action(Action::Answer(Answer::No)),
    ]);
    let (model, second) = model.step(Input::Action(Action::Answer(Answer::Yes)));
    assert_eq!(second, []);
    assert_eq!(model.view().confirmation, Confirming::Answered(Answer::No));
}

#[test]
fn a_question_before_the_reader_is_known_names_nobody() {
    let (model, _) = run([event(EventKind::ConfirmationRequested {
        remaining: Some(Milliseconds(1)),
    })]);
    assert_eq!(
        model.view().confirmation,
        Confirming::Asking(Question::Send {
            books: Some(2),
            device: DeviceText::default(),
            from: Ipv4Addr::UNSPECIFIED,
        })
    );
}

#[test]
fn every_book_delivered_then_the_eject_unanswered_is_a_warning_after_the_end() {
    let report = report(
        ReportReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop,
        }),
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::Sent(Fate::Delivered),
        ],
    );
    assert_eq!(
        caused([ended(&report)]),
        [
            Output::Notice(Notice::Tally {
                delivered: 2,
                of: 2
            }),
            Output::Ended(Ending::Report(report)),
            Output::Notice(Notice::StoppedRespondingAfterEvery),
        ]
    );
}

#[test]
fn a_write_timeout_mid_book_says_so_and_names_the_book_to_free() {
    let report = report(
        ReportReason::WriteTimedOut,
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::Sent(Fate::PossiblyPartial),
        ],
    );
    assert_eq!(
        caused([ended(&report)]),
        [
            Output::Notice(Notice::Ended(EndReason::StoppedReceiving)),
            Output::Notice(Notice::Tally {
                delivered: 1,
                of: 2
            }),
            Output::Ended(Ending::Report(report)),
            Output::Notice(Notice::PartialBook {
                file: BookFile("/books/Hobbit - Tolkien.epub".into())
            }),
        ]
    );
}

#[test]
fn a_start_failure_is_reported_once_whichever_end_arrives_first() {
    let failure = StartFailure::PortInUse { port: 9090 };
    let error = StartSendError::NotStarted(failure.clone());
    let report = report(
        ReportReason::NotStarted(failure),
        [
            BookOutcome::Sent(Fate::NotSent),
            BookOutcome::Sent(Fate::NotSent),
        ],
    );
    let refused = || Input::Unstarted(Unstarted::Refused(error.clone()));
    for inputs in [[ended(&report), refused()], [refused(), ended(&report)]] {
        assert_eq!(
            caused(inputs),
            [
                Output::Notice(Notice::NotStarted(error.clone())),
                Output::Ended(Ending::Refused(error.clone())),
            ]
        );
    }
}

#[test]
fn a_refusal_before_any_session_ends_the_run_at_once() {
    assert_eq!(
        outputs([Input::Unstarted(Unstarted::Refused(
            StartSendError::NoBooks
        ))]),
        [
            Output::Notice(Notice::NotStarted(StartSendError::NoBooks)),
            Output::Ended(Ending::Refused(StartSendError::NoBooks)),
        ]
    );
}

#[test]
fn nothing_follows_the_end() {
    let report = report(
        ReportReason::Cancelled,
        [
            BookOutcome::Sent(Fate::NotSent),
            BookOutcome::Sent(Fate::NotSent),
        ],
    );
    let (model, _) = run([event(listening(DiscoveryStatus::Off)), ended(&report)]);
    for late in [
        Input::Action(Action::Stop),
        Input::Action(Action::Answer(Answer::Yes)),
        Input::Due(Timer::FirewallHint),
        event(connected()),
    ] {
        assert_eq!(model.clone().step(late), (model.clone(), vec![]));
    }
}

fn completed() -> Input {
    let delivered = || BookOutcome::Sent(Fate::Delivered);
    ended(&report(ReportReason::Completed, [delivered(), delivered()]))
}

#[test]
fn a_stop_asked_for_before_the_end_is_the_users_own_however_the_run_ended() {
    use crate::view::Run;

    let stop = || Input::Action(Action::Stop);
    let run_after = |inputs: Vec<Input>| run(inputs).0.view().run;
    assert_eq!(run_after(vec![event(connected())]), Run::Underway);
    assert_eq!(run_after(vec![event(connected()), stop()]), Run::Underway);
    assert_eq!(run_after(vec![event(connected()), completed()]), Run::Ended);
    assert_eq!(
        run_after(vec![event(connected()), stop(), completed()]),
        Run::Stopped
    );
    assert_eq!(run_after(vec![completed(), stop()]), Run::Ended);
    let (checking, _) = Model::new(books()).step(stop());
    assert_eq!(checking.view().run, Run::Stopped);
}

#[test]
fn once_the_run_has_ended_it_no_longer_listens_or_asks() {
    let asking = || {
        event(EventKind::ConfirmationRequested {
            remaining: Some(Milliseconds(120_000)),
        })
    };
    let answer = || Input::Action(Action::Answer(Answer::Yes));
    let started = || [event(listening(DiscoveryStatus::Off)), event(connected())];
    let confirmation = |inputs: Vec<Input>| {
        let (model, _) = run(started().into_iter().chain(inputs).chain([completed()]));
        assert_eq!(model.view().listening, None);
        model.view().confirmation.clone()
    };
    assert_eq!(confirmation(vec![]), Confirming::NotAsked);
    assert_eq!(confirmation(vec![asking()]), Confirming::Unanswered);
    assert_eq!(
        confirmation(vec![asking(), answer()]),
        Confirming::Answered(Answer::Yes)
    );
}

#[test]
fn each_book_moves_from_waiting_through_sending_to_its_outcome() {
    let length = BookLength::new(1000).unwrap();
    let started = event(EventKind::BookStarted {
        index: BookIndex(1),
        lpath: Lpath::new("Dune - Herbert.epub").unwrap(),
        length,
    });
    let progress = event(EventKind::Progress {
        index: BookIndex(1),
        sent: 400,
        length,
    });
    let states = |inputs: Vec<Input>| -> Vec<BookState> {
        run(inputs)
            .0
            .view()
            .books
            .iter()
            .map(|book| book.state.clone())
            .collect()
    };
    assert_eq!(
        states(vec![started.clone(), progress.clone()]),
        [BookState::Waiting, BookState::Sending { sent: 400, length }]
    );
    let finished = event(EventKind::BookFinished {
        index: BookIndex(1),
        outcome: BookOutcome::Sent(Fate::Delivered),
    });
    let report = report(
        ReportReason::Completed,
        [
            BookOutcome::Sent(Fate::NotSent),
            BookOutcome::Sent(Fate::Delivered),
        ],
    );
    let delivered = BookState::Finished {
        outcome: BookOutcome::Sent(Fate::Delivered),
        length: Some(length),
    };
    assert_eq!(
        states(vec![started.clone(), progress.clone(), finished.clone()]),
        [BookState::Waiting, delivered.clone()]
    );
    assert_eq!(
        states(vec![started, progress, finished, ended(&report)]),
        [
            BookState::Finished {
                outcome: BookOutcome::Sent(Fate::NotSent),
                length: None,
            },
            delivered,
        ]
    );
    let notices = caused([event(EventKind::BookFinished {
        index: BookIndex(1),
        outcome: BookOutcome::TooLarge,
    })]);
    assert_eq!(
        notices,
        [Output::Notice(Notice::Finished {
            book: Numbered {
                index: BookIndex(1),
                of: 2,
                file: Some(BookFile("/books/Dune - Herbert.epub".into())),
            },
            outcome: BookOutcome::TooLarge,
        })]
    );
}

#[test]
fn a_book_the_end_cuts_short_keeps_its_size() {
    let length = BookLength::new(1000).unwrap();
    let not_sent = || BookOutcome::Sent(Fate::NotSent);
    let (model, _) = run([
        event(EventKind::BookStarted {
            index: BookIndex(0),
            lpath: Lpath::new("Hobbit - Tolkien.epub").unwrap(),
            length,
        }),
        ended(&report(ReportReason::Cancelled, [not_sent(), not_sent()])),
    ]);
    assert_eq!(
        model
            .view()
            .books
            .iter()
            .map(|book| book.state.clone())
            .collect::<Vec<_>>(),
        [Some(length), None].map(|length| BookState::Finished {
            outcome: not_sent(),
            length,
        })
    );
}

#[test]
fn the_reader_is_heard_then_connected_and_stays_connected() {
    let reader = |inputs: Vec<Input>| run(inputs).0.view().reader.clone();
    let left = event(EventKind::AttemptEnded {
        from: Ipv4Addr::new(10, 0, 0, 9),
        reason: AttemptFailure::ReaderLeft,
    });
    assert_eq!(reader(vec![]), Reader::Unheard);
    assert_eq!(
        reader(vec![left.clone()]),
        Reader::Failed {
            from: Ipv4Addr::new(10, 0, 0, 9),
            reason: AttemptFailure::ReaderLeft,
        }
    );
    assert_eq!(
        reader(vec![event(connected()), left]),
        Reader::Connected {
            from: READER,
            identity: identity()
        }
    );
}

#[test]
fn the_books_are_being_read_until_it_listens_or_the_run_ends() {
    use calibre_files_core::InvalidInputs;

    let reading = |inputs: Vec<Input>| {
        inputs
            .into_iter()
            .fold(Model::new(books()), |model, input| model.step(input).0)
            .view()
            .reading()
    };
    let created = || event(EventKind::SessionCreated { books: 2 });
    let not_sent = || BookOutcome::Sent(Fate::NotSent);
    let failure = StartFailure::PortInUse { port: 9090 };
    let ended = |reason| ended(&report(reason, [not_sent(), not_sent()]));
    let refused = |error| Input::Unstarted(Unstarted::Refused(error));
    assert!(reading(vec![]));
    assert!(reading(vec![Input::Checked]));
    assert!(reading(vec![Input::Checked, created()]));
    for inputs in [
        vec![
            Input::Checked,
            created(),
            event(listening(DiscoveryStatus::Off)),
        ],
        vec![Input::Action(Action::Stop)],
        vec![Input::Unstarted(Unstarted::Invalid(InvalidInputs {
            problems: Box::new([]),
        }))],
        vec![Input::Checked, refused(StartSendError::SessionBusy)],
        vec![Input::Checked, created(), ended(ReportReason::Cancelled)],
        vec![
            Input::Checked,
            created(),
            ended(ReportReason::NothingToSend),
        ],
        vec![
            Input::Checked,
            created(),
            ended(ReportReason::NotStarted(failure.clone())),
            refused(StartSendError::NotStarted(failure)),
        ],
    ] {
        assert!(!reading(inputs.clone()), "{inputs:?}");
    }
}

#[test]
fn invalid_books_are_each_told_then_end_the_run() {
    use calibre_files_core::{InputProblem, InvalidInputs, ProblemKind};

    let problem = InputProblem {
        book: BookFile("/books/missing.epub".into()),
        kind: ProblemKind::NotFound,
    };
    let inputs = InvalidInputs {
        problems: Box::new([problem.clone()]),
    };
    assert_eq!(
        outputs([Input::Unstarted(Unstarted::Invalid(inputs.clone()))]),
        [
            Output::Notice(Notice::Problem(problem)),
            Output::Ended(Ending::Invalid(inputs)),
        ]
    );
}
