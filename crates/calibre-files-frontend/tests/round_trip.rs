// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A plugin or a GUI on the far side of a serialized boundary has to see the same session.

#![allow(clippy::unwrap_used)]

use core::fmt::Debug;
use core::net::Ipv4Addr;

use calibre_files_book::Text;
use calibre_files_core::{
    Address, AnswerReplacement, AttemptFailure, BookFile, BookIndex, BookLength, BookOutcome,
    BookReport, Cancel, ConfirmDevice, ConnectedDevice, Departure, DeviceIdentity, DeviceText,
    DiscoveryStatus, Event, EventKind, Fate, HandshakeFailure, InputProblem, InvalidInputs, IoKind,
    LeftOut, ListFault, Mark, Milliseconds, ProblemKind, ReplacementAnswer, ReplacementQuestion,
    ReportReason, SendChosenError, SessionError, SessionId, SessionReport, StartFailure,
    StartSendError, Version,
};
use calibre_files_frontend::{
    Action, Answer, Book, BookState, Confirming, CoreRequest, EndReason, Ending, Input, Listening,
    Notice, Numbered, OnReader, Output, Question, Reader, Timer, Unstarted, View,
};
use calibre_files_protocol::{
    DeclineReason, DecodeError, FrameError, InputKind, JsonCategory, JsonFault, Lpath, Opcode,
    PeerText,
};
use serde::Serialize;
use serde::de::DeserializeOwned;

fn round_trips<T: Serialize + DeserializeOwned + PartialEq + Debug>(values: &[T]) {
    for value in values {
        let written = serde_json::to_string(value).unwrap();
        assert_eq!(
            &serde_json::from_str::<T>(&written).unwrap(),
            value,
            "{written}"
        );
    }
}

const READER: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 42);

fn text(raw: &str) -> DeviceText {
    DeviceText::from(&PeerText::from(raw))
}

fn identity() -> DeviceIdentity {
    DeviceIdentity {
        name: text("Kobo Libra"),
        app_version: text("v1"),
        device_version: text("v2"),
    }
}

fn file() -> BookFile {
    BookFile("/books/Dune - Herbert.epub".into())
}

fn length() -> BookLength {
    BookLength::new(1000).unwrap()
}

fn numbered() -> Numbered {
    Numbered {
        index: BookIndex(0),
        of: 1,
        file: Some(file()),
    }
}

fn addresses() -> Box<[Address]> {
    Box::new([Address {
        address: Ipv4Addr::new(192, 168, 1, 20),
        interface: Text::from("wlan0".to_owned()),
        primary: true,
    }])
}

fn report() -> SessionReport {
    SessionReport {
        session: SessionId(7),
        reason: ReportReason::Failed(SessionError::Refused {
            awaiting: Opcode::Noop,
            message: text("Busy"),
        }),
        device: Some(ConnectedDevice {
            from: READER,
            identity: identity(),
        }),
        books: Box::new([BookReport {
            book: file(),
            lpath: Some(Lpath::new("Dune - Herbert.epub").unwrap()),
            outcome: BookOutcome::Sent(Fate::Refused {
                message: text("Disk full"),
            }),
        }]),
        attempts: 2,
    }
}

fn invalid() -> InvalidInputs {
    InvalidInputs {
        problems: Box::new([InputProblem {
            book: file(),
            kind: ProblemKind::Unreadable(IoKind::PermissionDenied),
        }]),
    }
}

fn kinds() -> Vec<EventKind> {
    vec![
        EventKind::SessionCreated { books: 1 },
        EventKind::Listening {
            port: 9090,
            addresses: addresses(),
            discovery: DiscoveryStatus::Answering { port: 54982 },
        },
        EventKind::DeviceDiscovered {
            from: READER,
            answered: false,
        },
        EventKind::DeviceConnected {
            from: READER,
            identity: identity(),
        },
        EventKind::AttemptEnded {
            from: READER,
            reason: AttemptFailure::Handshake(HandshakeFailure::Refused {
                message: text("no"),
            }),
        },
        EventKind::ConfirmationRequested {
            remaining: Some(Milliseconds(120_000)),
        },
        EventKind::ConfirmationRequested { remaining: None },
        EventKind::ReaderGone {
            from: READER,
            why: Departure::Left(SessionError::PeerClosed { awaiting: None }),
        },
        EventKind::ReaderGone {
            from: READER,
            why: Departure::TurnedAway,
        },
        EventKind::BooksAdded {
            books: Box::new([file()]),
        },
        EventKind::ListRead,
        EventKind::ListUnread {
            fault: ListFault::Broken,
        },
        EventKind::BooksMarked {
            marks: Box::new([Version::Same, Version::Different].map(|version| Mark {
                file: file(),
                version,
            })),
        },
        EventKind::BooksCompared {
            same: Box::new([BookIndex(0)]),
            different: Box::new([BookIndex(1), BookIndex(2)]),
        },
        EventKind::ReplacementRequested {
            question: ReplacementQuestion::Replace,
            remaining: Milliseconds(120_000),
        },
        EventKind::ReplacementRequested {
            question: ReplacementQuestion::SendAnyway {
                fault: ListFault::TooLong,
            },
            remaining: Milliseconds(120_000),
        },
        EventKind::ReplacementSettled {
            answer: ReplacementAnswer::Unanswered,
        },
        EventKind::BookStarted {
            index: BookIndex(0),
            lpath: Lpath::new("Dune - Herbert.epub").unwrap(),
            length: length(),
        },
        EventKind::Progress {
            index: BookIndex(0),
            sent: 500,
            length: length(),
        },
        EventKind::BookFinished {
            index: BookIndex(0),
            outcome: BookOutcome::Unnameable,
        },
        EventKind::SendEnded { report: report() },
        EventKind::SessionEnded { report: report() },
    ]
}

fn events() -> Vec<Event> {
    kinds()
        .into_iter()
        .map(|kind| Event {
            session: SessionId(7),
            kind,
        })
        .collect()
}

fn question() -> Question {
    Question::Send {
        books: Some(1),
        device: text("Kobo Libra"),
        from: READER,
    }
}

fn notices() -> Vec<Notice> {
    vec![
        Notice::Listening {
            port: 9090,
            addresses: addresses(),
        },
        Notice::Discovery {
            port: 9090,
            status: DiscoveryStatus::Unavailable,
        },
        Notice::ReaderFound { from: READER },
        Notice::ReaderIgnored { from: READER },
        Notice::Connected {
            from: READER,
            identity: identity(),
        },
        Notice::AttemptEnded {
            from: READER,
            reason: AttemptFailure::ReaderLeft,
        },
        Notice::Sending {
            book: numbered(),
            length: length(),
            on_reader: Some(OnReader::Same),
        },
        Notice::DifferentVersion { book: numbered() },
        Notice::Joined { books: 2 },
        Notice::NobodyAnswered,
        Notice::KeptUnasked {
            book: numbered(),
            why: LeftOut::DifferentOnReader,
        },
        Notice::Progress {
            book: numbered(),
            sent: 1,
            length: length(),
        },
        Notice::Finished {
            book: Numbered {
                file: None,
                ..numbered()
            },
            outcome: BookOutcome::Sent(Fate::PossiblyPartial),
        },
        Notice::Stopping,
        Notice::FirewallHint {
            tcp: 9090,
            discovery: None,
        },
        Notice::Tally {
            delivered: 0,
            of: 1,
        },
        Notice::StoppedRespondingAfterEvery,
        Notice::PartialBook { file: file() },
        Notice::NotStarted(StartSendError::NotStarted(StartFailure::Bind {
            port: 9090,
            kind: IoKind::AddrInUse,
        })),
        Notice::Problem(InputProblem {
            book: file(),
            kind: ProblemKind::NoExtension,
        }),
    ]
    .into_iter()
    .chain(
        [
            EndReason::NoReader,
            EndReason::GaveUp { attempts: 3 },
            EndReason::Declined,
            EndReason::Unanswered,
            EndReason::Cancelled,
            EndReason::StoppedAtOnce,
            EndReason::Failed(SessionError::ReplyTimeout {
                awaiting: Opcode::Noop,
            }),
            EndReason::StoppedReceiving,
            EndReason::ListenerFailed(IoKind::Other),
            EndReason::NothingToSend,
        ]
        .map(Notice::Ended),
    )
    .collect()
}

#[test]
fn every_input_reads_back() {
    use calibre_files_core::AddBooksError;
    use calibre_files_frontend::{PickAction, PickInput};

    round_trips(
        &events()
            .into_iter()
            .map(Input::Event)
            .chain([
                Input::Checked,
                Input::Action(Action::Stop),
                Input::Action(Action::Back),
                Input::Action(Action::Answer(Answer::No)),
                Input::Due(Timer::FirewallHint),
                Input::Unstarted(Unstarted::Refused(StartSendError::TooManyBooks {
                    most: 10_000,
                })),
                Input::Unstarted(Unstarted::Invalid(invalid())),
                Input::Unstarted(Unstarted::NotTaken(SendChosenError::TooManyBooks {
                    most: 10_000,
                })),
                Input::Pick(PickInput::Action(PickAction::Enter)),
                Input::Handed(Box::new([file()])),
                Input::NotAdded(AddBooksError::ReaderConnected),
            ])
            .collect::<Vec<_>>(),
    );
}

#[test]
fn every_output_reads_back() {
    use calibre_files_core::{AddBooks, MarkBooks, SendChosen};
    use calibre_files_frontend::{Begin, HandOver, Place};

    let cancel = Cancel {
        session: SessionId(7),
    };
    round_trips(
        &events()
            .into_iter()
            .map(Output::Observed)
            .chain(notices().into_iter().map(Output::Notice))
            .chain([
                Output::Ask(question()),
                Output::Ask(Question::Replace {
                    books: Box::new([file()]),
                }),
                Output::Ask(Question::SendAnyway {
                    fault: ListFault::Late,
                }),
                Output::Request(CoreRequest::Confirm(ConfirmDevice {
                    session: SessionId(7),
                    accept: true,
                })),
                Output::Request(CoreRequest::Replace(AnswerReplacement {
                    session: SessionId(7),
                    question: ReplacementQuestion::Replace,
                    accept: false,
                })),
                Output::Request(CoreRequest::Cancel(cancel)),
                Output::Request(CoreRequest::Abort(cancel)),
                Output::Request(CoreRequest::Send(SendChosen {
                    session: SessionId(7),
                    books: Box::new([file()]),
                })),
                Output::Request(CoreRequest::Add(AddBooks {
                    session: SessionId(7),
                    books: Box::new([file()]),
                })),
                Output::Request(CoreRequest::Mark(MarkBooks {
                    session: SessionId(7),
                    books: Box::new([]),
                })),
                Output::Start(Timer::FirewallHint),
                Output::Read(Place::Drives),
                Output::Check(Box::new([file()])),
                Output::Begin(Begin::Listening),
                Output::Begin(Begin::Sending(Box::new([file()]))),
                Output::SendOver(Ending::Report(report())),
                Output::HandedOver(HandOver::Taken),
                Output::HandedOver(HandOver::Refused),
                Output::Ended(Ending::Report(report())),
                Output::Ended(Ending::Refused(StartSendError::SessionBusy)),
                Output::Ended(Ending::Invalid(invalid())),
                Output::Ended(Ending::Stopped { books: 1 }),
            ])
            .collect::<Vec<_>>(),
    );
}

fn session_errors() -> Vec<SessionError> {
    let fault = |category| JsonFault {
        category,
        line: 1,
        column: 2,
    };
    [
        DecodeError::NotAMessage(fault(JsonCategory::Io)),
        DecodeError::UnexpectedOpcode { found: 99 },
        DecodeError::Payload(fault(JsonCategory::Syntax)),
        DecodeError::Payload(fault(JsonCategory::Data)),
        DecodeError::Payload(fault(JsonCategory::Eof)),
    ]
    .map(|error| SessionError::Decode {
        awaiting: Some(Opcode::Noop),
        error,
    })
    .into_iter()
    .chain(
        [
            InputKind::Confirm,
            InputKind::ExtendConfirmation,
            InputKind::BookStreamed,
            InputKind::StreamFailed,
            InputKind::Books,
        ]
        .map(|input| SessionError::OutOfOrderInput { input }),
    )
    .chain([
        SessionError::Frame(FrameError::EmptyPrefix),
        SessionError::ReplyTimeout {
            awaiting: Opcode::Noop,
        },
        SessionError::PeerClosed { awaiting: None },
        SessionError::UnexpectedFrame { opcode: 99 },
        SessionError::Refused {
            awaiting: Opcode::Noop,
            message: text("Busy"),
        },
        SessionError::StreamFailed,
        SessionError::Encoding {
            opcode: Opcode::Noop,
        },
        SessionError::RepeatedStaleReply,
    ])
    .collect()
}

/// Each case of the sums it nests, at least once.
#[test]
fn every_ending_reads_back() {
    let reasons = [
        ReportReason::Completed,
        ReportReason::NoDevice,
        ReportReason::AttemptsExhausted,
        ReportReason::Declined(DeclineReason::User),
        ReportReason::Declined(DeclineReason::Timeout),
        ReportReason::Cancelled,
        ReportReason::Aborted,
        ReportReason::WriteTimedOut,
        ReportReason::Listener(IoKind::ConnectionReset),
        ReportReason::NothingToSend,
        ReportReason::NotStarted(StartFailure::Entropy),
    ]
    .into_iter()
    .chain(session_errors().into_iter().map(ReportReason::Failed))
    .map(|reason| Output::Ended(Ending::Report(SessionReport { reason, ..report() })));
    let refusals = [
        StartSendError::SessionBusy,
        StartSendError::NoBooks,
        StartSendError::TooManyBooks { most: 10_000 },
    ]
    .into_iter()
    .chain(
        [
            StartFailure::Entropy,
            StartFailure::Helper {
                kind: IoKind::BrokenPipe,
            },
            StartFailure::PortInUse { port: 9090 },
            StartFailure::Bind {
                port: 9090,
                kind: IoKind::AddrNotAvailable,
            },
        ]
        .map(StartSendError::NotStarted),
    )
    .map(|error| Output::Ended(Ending::Refused(error)));
    round_trips(&reasons.chain(refusals).collect::<Vec<_>>());
}

#[test]
fn every_nested_notice_case_reads_back() {
    let outcomes = [
        Fate::Delivered,
        Fate::Refused {
            message: text("no"),
        },
        Fate::SkippedUnacceptedExtension,
        Fate::LeftOut {
            why: LeftOut::DifferentOnReader,
        },
        Fate::LeftOut {
            why: LeftOut::ListUnread(ListFault::Late),
        },
        Fate::PossiblyPartial,
        Fate::NotSent,
    ]
    .map(BookOutcome::Sent)
    .into_iter()
    .chain([
        BookOutcome::Unreadable(IoKind::NotFound),
        BookOutcome::NoExtension,
        BookOutcome::TooLarge,
        BookOutcome::Unnameable,
        BookOutcome::SameNameAs(BookIndex(0)),
    ])
    .map(|outcome| Notice::Finished {
        book: numbered(),
        outcome,
    });
    let handshakes = [
        HandshakeFailure::PasswordMismatch,
        HandshakeFailure::Refused {
            message: text("no"),
        },
        HandshakeFailure::Protocol(SessionError::StreamFailed),
    ]
    .map(|failure| Notice::AttemptEnded {
        from: READER,
        reason: AttemptFailure::Handshake(failure),
    });
    let problems = [
        ProblemKind::NotFound,
        ProblemKind::NotAFile,
        ProblemKind::Unreadable(IoKind::UnexpectedEof),
        ProblemKind::NoExtension,
    ]
    .map(|kind| Notice::Problem(InputProblem { book: file(), kind }));
    let discoveries = [
        DiscoveryStatus::Answering { port: 54982 },
        DiscoveryStatus::Unavailable,
        DiscoveryStatus::Off,
    ]
    .map(|status| Notice::Discovery { port: 9090, status });
    let io = [
        IoKind::NotFound,
        IoKind::PermissionDenied,
        IoKind::AddrInUse,
        IoKind::AddrNotAvailable,
        IoKind::ConnectionReset,
        IoKind::ConnectionAborted,
        IoKind::BrokenPipe,
        IoKind::UnexpectedEof,
        IoKind::TimedOut,
        IoKind::Other,
    ]
    .map(|kind| Notice::Ended(EndReason::ListenerFailed(kind)));
    let failures = session_errors()
        .into_iter()
        .map(|error| Notice::Ended(EndReason::Failed(error)));
    round_trips(
        &outcomes
            .chain(handshakes)
            .chain(problems)
            .chain(discoveries)
            .chain(io)
            .chain(failures)
            .collect::<Vec<_>>(),
    );
}

#[test]
fn the_view_reads_back() {
    use calibre_files_frontend::{Choosing, Halted, Picker, Place, ReadersList, Run};

    let view = |reader, books: Box<[Book]>, confirmation| View {
        run: Run::Underway,
        choosing: None,
        listening: Some(Listening {
            port: 9090,
            addresses: addresses(),
            discovery: DiscoveryStatus::Off,
        }),
        reader,
        books,
        confirmation,
        replacement: Confirming::Unanswered,
    };
    let book = |state| Book {
        file: file(),
        state,
        on_reader: Some(OnReader::Different),
    };
    round_trips(&[
        View {
            listening: None,
            ..view(Reader::Unheard, Box::new([]), Confirming::NotAsked)
        },
        view(
            Reader::Heard { from: READER },
            Box::new([
                book(BookState::Waiting),
                book(BookState::Sending {
                    sent: 3,
                    length: length(),
                }),
            ]),
            Confirming::Asking(question()),
        ),
        view(
            Reader::Connected {
                from: READER,
                identity: identity(),
            },
            Box::new([
                book(BookState::Finished {
                    outcome: BookOutcome::TooLarge,
                    length: None,
                }),
                book(BookState::Finished {
                    outcome: BookOutcome::Sent(Fate::Delivered),
                    length: Some(length()),
                }),
            ]),
            Confirming::Answered(Answer::Yes),
        ),
        View {
            run: Run::Ended,
            ..view(Reader::Unheard, Box::new([]), Confirming::Unanswered)
        },
        View {
            run: Run::Stopped,
            ..view(Reader::Unheard, Box::new([]), Confirming::NotAsked)
        },
    ]);
    round_trips(&[
        Halted::NotStarted(StartFailure::Entropy),
        Halted::GaveUp { attempts: 10 },
        Halted::ListenerFailed(IoKind::Other),
    ]);
    round_trips(&[ReadersList::NotRead, ReadersList::Read]);
    let gone = Reader::Gone {
        from: READER,
        identity: identity(),
        why: Departure::TurnedAway,
    };
    let failed = Reader::Failed {
        from: READER,
        reason: AttemptFailure::ReaderLeft,
    };
    round_trips(&[gone, failed].map(|reader| View {
        choosing: Some(Choosing {
            picking: Picker::open(Place::Drives).0.view().clone(),
            marks: Box::new([]),
            list: ReadersList::Unread(ListFault::Late),
            halted: None,
        }),
        ..view(reader, Box::new([]), Confirming::NotAsked)
    }));
}

#[test]
fn everything_about_picking_reads_back() {
    use calibre_files_frontend::{
        Date, Days, Entry, Listing, Modified, Month, PickAction, PickInput, PickOutput, PickStatus,
        Picker, Picking, Place,
    };

    let novels = || Place::Folder("/books/Novels".into());
    let date = |day| Date {
        year: 2026,
        month: Month::December,
        day,
    };
    let book = |modified| Entry::Book {
        file: file(),
        bytes: 1000,
        modified,
    };
    let read = |place, result| PickInput::Read { place, result };
    let listed = read(
        Place::Drives,
        Ok(Listing {
            left_out: 1,
            entries: Box::new([
                Entry::Folder("/books/Novels".into()),
                book(None),
                book(Some(Modified { at: -1, date: None })),
                book(Some(Modified {
                    at: 1,
                    date: Some(date(1)),
                })),
            ]),
            days: Some(Days {
                today: date(2),
                yesterday: date(1),
            }),
        }),
    );
    let failed = read(novels(), Err(IoKind::NotFound));
    round_trips(&[listed.clone(), failed]);
    round_trips(
        &[
            PickAction::Back(1),
            PickAction::Forward(usize::MAX),
            PickAction::Tick,
            PickAction::Open,
            PickAction::Up,
            PickAction::Enter,
            PickAction::Quit,
        ]
        .map(PickInput::Action),
    );
    round_trips(&[
        PickOutput::Read(Place::Drives),
        PickOutput::Chosen(Box::new([file()])),
        PickOutput::Quit,
    ]);
    let shown = Picker::open(Place::Drives).0.step(listed).0;
    let statuses = [
        PickStatus::Ready,
        PickStatus::Reading(novels()),
        PickStatus::Unreadable {
            place: novels(),
            kind: IoKind::Other,
        },
    ];
    round_trips(&statuses.map(|status| Picking {
        status,
        ticked: Box::new([file()]),
        ..shown.view().clone()
    }));
}
