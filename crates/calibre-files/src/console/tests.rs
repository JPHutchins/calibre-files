// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::Ipv4Addr;
use core::time::Duration;

use calibre_files_book::Text;
use calibre_files_core::{
    Address, AttemptFailure, BookFile, BookOutcome, BookReport, DiscoveryStatus, Event, EventKind,
    LeftOut, Milliseconds, ReplacementAnswer, ReplacementQuestion, ReportReason, SessionId,
    SessionReport, StartFailure, StartSendError,
};
use calibre_files_protocol::{
    BookIndex, BookLength, DeviceIdentity, DeviceText, Fate, HandshakeFailure, Opcode, PeerText,
    SessionError,
};

use calibre_files_frontend::{Action, Answer, Input, Model, Timer, Unstarted};

use super::{Line, Moment, Renderer, Settings, Verbosity};
use crate::cli::Format;

const SESSION: SessionId = SessionId(7);
const READER: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 42);

fn settings(format: Format, verbosity: Verbosity) -> Settings {
    Settings {
        format,
        verbosity,
        timestamps: false,
    }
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

fn listening(discovery: DiscoveryStatus) -> Input {
    event(EventKind::Listening {
        port: 9090,
        addresses: Box::new([
            Address {
                address: Ipv4Addr::new(172, 20, 0, 1),
                interface: Text::from("eth0".to_owned()),
                primary: false,
            },
            Address {
                address: Ipv4Addr::new(192, 168, 1, 20),
                interface: Text::from("wlan0".to_owned()),
                primary: true,
            },
        ]),
        discovery,
    })
}

fn connected() -> Input {
    event(EventKind::DeviceConnected {
        from: READER,
        identity: DeviceIdentity {
            name: text("Kobo Libra"),
            app_version: text("v2026.07.1"),
            device_version: text("v2026.07.1"),
        },
    })
}

fn progress(book: u32, sent: u64) -> Input {
    event(EventKind::Progress {
        index: BookIndex(book),
        sent,
        length: BookLength::new(1000).unwrap(),
    })
}

fn ended(reason: ReportReason, outcomes: [BookOutcome; 2]) -> (Input, SessionReport) {
    let report = SessionReport {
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
    };
    (
        event(EventKind::SessionEnded {
            report: report.clone(),
        }),
        report,
    )
}

/// The inputs come one second apart.
fn run(settings: Settings, inputs: impl IntoIterator<Item = Input>) -> Vec<Line> {
    let start = Moment::now();
    let books = Box::new([
        BookFile("/books/Hobbit - Tolkien.epub".into()),
        BookFile("/books/Dune - Herbert.epub".into()),
    ]);
    inputs
        .into_iter()
        .zip(0_u64..)
        .fold(
            (
                Model::new(books).step(Input::Checked).0,
                Renderer::new(settings),
                Vec::new(),
            ),
            |(model, renderer, lines), (input, second)| {
                let at = Moment {
                    instant: start
                        .instant
                        .checked_add(Duration::from_secs(second))
                        .unwrap(),
                    stamp: start.stamp.clone(),
                };
                let (model, outputs) = model.step(input);
                let (renderer, more) = renderer.render(&outputs, &at);
                (model, renderer, lines.into_iter().chain(more).collect())
            },
        )
        .2
}

fn out(line: &str) -> Line {
    Line::Out(line.to_owned())
}

#[test]
fn listening_names_the_primary_address_first() {
    assert_eq!(
        run(
            settings(Format::Human, Verbosity::Milestones),
            [listening(DiscoveryStatus::Answering { port: 54982 })]
        ),
        [
            out("Listening on port 9090 at 192.168.1.20 (wlan0), 172.20.0.1 (eth0)."),
            out("Waiting for a reader: choose \"Connect to calibre\" in KOReader."),
        ]
    );
}

#[test]
fn without_discovery_it_says_to_set_the_address() {
    let effects = run(
        settings(Format::Human, Verbosity::Milestones),
        [listening(DiscoveryStatus::Unavailable)],
    );
    assert!(matches!(
        effects.get(1),
        Some(Line::Out(line)) if line.starts_with("Discovery is unavailable")
    ));
}

#[test]
fn the_firewall_hint_names_the_ports_unless_a_reader_was_heard() {
    let quiet_network = run(
        settings(Format::Human, Verbosity::Quiet),
        [
            listening(DiscoveryStatus::Answering { port: 54982 }),
            Input::Due(Timer::FirewallHint),
        ],
    );
    assert!(matches!(
        quiet_network.last(),
        Some(Line::Err(hint)) if hint.contains("TCP port 9090 and UDP port 54982")
    ));
    let heard = run(
        settings(Format::Human, Verbosity::Quiet),
        [
            listening(DiscoveryStatus::Answering { port: 54982 }),
            event(EventKind::DeviceDiscovered {
                from: READER,
                answered: true,
            }),
            Input::Due(Timer::FirewallHint),
        ],
    );
    assert_eq!(heard, []);
}

#[test]
fn ctrl_c_is_said_once_on_stderr_however_often_it_is_pressed() {
    assert_eq!(
        run(
            settings(Format::Human, Verbosity::Quiet),
            [
                Input::Action(Action::Stop),
                Input::Action(Action::Stop),
                listening(DiscoveryStatus::Off),
                Input::Action(Action::Stop),
            ]
        ),
        [Line::Err(
            "stopping; press Ctrl+C again to stop at once".to_owned()
        )]
    );
}

#[test]
fn the_question_is_put_once_with_its_prompt() {
    let requested = || {
        event(EventKind::ConfirmationRequested {
            remaining: Some(Milliseconds(120_000)),
        })
    };
    assert_eq!(
        run(
            settings(Format::Human, Verbosity::Quiet),
            [
                connected(),
                requested(),
                requested(),
                Input::Action(Action::Answer(Answer::Yes))
            ]
        ),
        [Line::Ask(
            "Send 2 book(s) to \"Kobo Libra\" at 192.168.1.42? [y/N] ".to_owned()
        )]
    );
}

#[test]
fn quiet_shows_errors_and_the_summary_only() {
    let (end, _) = ended(
        ReportReason::Completed,
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::Sent(Fate::Refused {
                message: text("Disk full"),
            }),
        ],
    );
    assert_eq!(
        run(
            settings(Format::Human, Verbosity::Quiet),
            [
                connected(),
                event(EventKind::AttemptEnded {
                    from: READER,
                    reason: AttemptFailure::ReaderLeft,
                }),
                event(EventKind::AttemptEnded {
                    from: READER,
                    reason: AttemptFailure::Handshake(HandshakeFailure::PasswordMismatch),
                }),
                event(EventKind::BookFinished {
                    index: BookIndex(0),
                    outcome: BookOutcome::Sent(Fate::Delivered),
                }),
                event(EventKind::BookFinished {
                    index: BookIndex(1),
                    outcome: BookOutcome::Sent(Fate::Refused {
                        message: text("Disk full"),
                    }),
                }),
                end,
            ]
        ),
        [
            out("A reader at 192.168.1.42 sent the wrong password."),
            out("The reader refused 2/2, Dune - Herbert.epub: Disk full"),
            out("Delivered 1 of 2 book(s)."),
        ]
    );
}

fn replacement_requested() -> Input {
    event(EventKind::ReplacementRequested {
        question: ReplacementQuestion::Replace,
        remaining: Milliseconds(120_000),
    })
}

fn different() -> Input {
    event(EventKind::BooksCompared {
        same: Box::new([]),
        different: Box::new([BookIndex(1)]),
    })
}

fn left_out() -> Input {
    event(EventKind::BookFinished {
        index: BookIndex(1),
        outcome: BookOutcome::Sent(Fate::LeftOut {
            why: LeftOut::DifferentOnReader,
        }),
    })
}

#[test]
fn quiet_asks_and_says_what_came_of_a_different_version() {
    let quiet = |inputs: Vec<Input>| run(settings(Format::Human, Verbosity::Quiet), inputs);
    assert_eq!(
        quiet(vec![
            different(),
            replacement_requested(),
            event(EventKind::ReplacementSettled {
                answer: ReplacementAnswer::Unanswered
            }),
            left_out(),
        ]),
        [
            Line::Ask(
                "The reader has a different version of 1 book(s): Dune - Herbert.epub. Replace \
                 them? [y/N] "
                    .to_owned()
            ),
            out("Nobody answered in time."),
            out("Skipped 2/2, Dune - Herbert.epub: the reader keeps its different version."),
        ]
    );
    assert_eq!(
        quiet(vec![different(), left_out()]),
        [out(
            "Skipped 2/2, Dune - Herbert.epub: the reader has a different version. --replace \
             sends it anyway."
        )]
    );
}

#[test]
fn quiet_says_which_book_has_the_same_name() {
    let same_name = || {
        event(EventKind::BookFinished {
            index: BookIndex(1),
            outcome: BookOutcome::SameNameAs(BookIndex(0)),
        })
    };
    assert_eq!(
        run(settings(Format::Human, Verbosity::Quiet), [same_name()]),
        [out(
            "Skipped 2/2, Dune - Herbert.epub: it would get the same name on the reader as 1/2."
        )]
    );
    assert_eq!(
        run(settings(Format::Json, Verbosity::Quiet), [same_name()]),
        [out(
            "{\"event\":{\"session\":7,\"kind\":{\"BookFinished\":{\"index\":1,\"outcome\":\
             {\"SameNameAs\":0}}}}}"
        )]
    );
}

#[test]
fn a_book_that_the_question_only_counts_is_a_warning_even_when_quiet() {
    use calibre_files_frontend::{Notice, Numbered, Output};

    let told = Output::Notice(Notice::DifferentVersion {
        book: Numbered {
            index: BookIndex(3),
            of: 9,
            file: Some(BookFile("/books/Dune - Herbert.epub".into())),
        },
    });
    assert_eq!(
        Renderer::new(settings(Format::Human, Verbosity::Quiet))
            .render(&[told], &Moment::now())
            .1,
        [Line::Err(
            "The reader has a different version of 4/9, Dune - Herbert.epub.".to_owned()
        )]
    );
}

#[test]
fn quiet_json_shows_a_left_out_book() {
    assert_eq!(
        run(
            settings(Format::Json, Verbosity::Quiet),
            [different(), left_out()]
        ),
        [out(
            "{\"event\":{\"session\":7,\"kind\":{\"BookFinished\":{\"index\":1,\"outcome\":\
             {\"Sent\":{\"LeftOut\":{\"why\":\"DifferentOnReader\"}}}}}}}"
        )]
    );
}

#[test]
fn milestones_show_the_reader_leaving_quietly() {
    assert_eq!(
        run(
            settings(Format::Human, Verbosity::Milestones),
            [event(EventKind::AttemptEnded {
                from: READER,
                reason: AttemptFailure::ReaderLeft,
            })]
        ),
        [out("The reader disconnected.")]
    );
}

#[test]
fn progress_is_shown_only_when_asked_for_and_through_the_gate() {
    let inputs = || [progress(0, 50), progress(0, 100), progress(0, 500)];
    assert_eq!(
        run(settings(Format::Human, Verbosity::Milestones), inputs()),
        []
    );
    assert_eq!(
        run(settings(Format::Human, Verbosity::Progress), inputs()),
        [out("10% of 1/2.")]
    );
}

#[test]
fn every_book_delivered_then_the_eject_unanswered_is_a_warning() {
    let (end, _) = ended(
        ReportReason::Failed(SessionError::ReplyTimeout {
            awaiting: Opcode::Noop,
        }),
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::Sent(Fate::Delivered),
        ],
    );
    let effects = run(settings(Format::Human, Verbosity::Quiet), [end]);
    assert_eq!(
        effects,
        [
            out("Delivered 2 of 2 book(s)."),
            Line::Err(
                "warning: the reader stopped responding after receiving every book; all of \
                 them are on the reader"
                    .to_owned()
            ),
        ]
    );
}

#[test]
fn a_write_timeout_mid_book_says_so_and_how_to_free_the_reader() {
    let (end, _) = ended(
        ReportReason::WriteTimedOut,
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::Sent(Fate::PossiblyPartial),
        ],
    );
    let effects = run(settings(Format::Human, Verbosity::Quiet), [end]);
    assert_eq!(effects.first(), Some(&out("The reader stopped receiving.")));
    assert_eq!(effects.get(2), Some(&Line::Err(PARTIAL_HINT.to_owned())));
}

const PARTIAL_HINT: &str = "The reader may still be waiting for the rest of Hobbit - \
                            Tolkien.epub: disconnect it in KOReader. Sending it again the \
                            same way replaces the partial file.";

#[test]
fn an_abort_mid_book_names_the_book_to_free_even_when_quiet() {
    let (end, _) = ended(
        ReportReason::Aborted,
        [
            BookOutcome::Sent(Fate::PossiblyPartial),
            BookOutcome::Sent(Fate::NotSent),
        ],
    );
    assert_eq!(
        run(settings(Format::Human, Verbosity::Quiet), [end]),
        [
            out("Stopped at once."),
            out("Delivered 0 of 2 book(s)."),
            Line::Err(PARTIAL_HINT.to_owned()),
        ]
    );
}

#[test]
fn json_is_the_typed_event_with_its_time_and_then_a_summary() {
    let stamped = Settings {
        timestamps: true,
        ..settings(Format::Json, Verbosity::Milestones)
    };
    let (end, _) = ended(
        ReportReason::Cancelled,
        [
            BookOutcome::Sent(Fate::NotSent),
            BookOutcome::Sent(Fate::NotSent),
        ],
    );
    let effects = run(stamped, [listening(DiscoveryStatus::Off), end]);
    let Some(Line::Out(first)) = effects.first() else {
        panic!("no line: {effects:?}")
    };
    assert!(
        first.starts_with("{\"at\":\"")
            && first.contains("\"event\":{\"session\":7,\"kind\":{\"Listening\":{\"port\":9090,")
    );
    assert!(matches!(
        effects.get(2),
        Some(Line::Out(summary)) if summary.contains("\"summary\":{\"exit\":4,\"report\":{")
    ));
}

#[test]
fn a_refusal_before_any_session_ends_the_run_at_once() {
    assert_eq!(
        run(
            settings(Format::Json, Verbosity::Milestones),
            [Input::Unstarted(Unstarted::Refused(
                StartSendError::NoBooks
            ))]
        ),
        [out("{\"summary\":{\"exit\":2,\"error\":\"NoBooks\"}}"),]
    );
}

/// The core ends a session that couldn't start twice: `SessionEnded` and `StartSend`'s error.
#[test]
fn a_start_failure_is_reported_once_whichever_end_arrives_first() {
    let failure = StartFailure::PortInUse { port: 9090 };
    let error = StartSendError::NotStarted(failure.clone());
    let (end, _) = ended(
        ReportReason::NotStarted(failure),
        [
            BookOutcome::Sent(Fate::NotSent),
            BookOutcome::Sent(Fate::NotSent),
        ],
    );
    let orders = || {
        [
            [
                end.clone(),
                Input::Unstarted(Unstarted::Refused(error.clone())),
            ],
            [
                Input::Unstarted(Unstarted::Refused(error.clone())),
                end.clone(),
            ],
        ]
    };
    for inputs in orders() {
        assert_eq!(
            run(settings(Format::Human, Verbosity::Milestones), inputs),
            [Line::Err(
                "port 9090 is in use, perhaps by calibre: close it, or choose another \
                     with --port"
                    .to_owned()
            ),]
        );
    }
    for inputs in orders() {
        let effects = run(settings(Format::Json, Verbosity::Quiet), inputs);
        assert!(
            matches!(
                effects.as_slice(),
                [Line::Out(ended), Line::Out(summary)]
                    if ended.starts_with("{\"event\":{\"session\":7,\"kind\":{\"SessionEnded\"")
                        && summary == "{\"summary\":{\"exit\":6,\"error\":{\"NotStarted\":{\"PortInUse\":{\"port\":9090}}}}}"
            ),
            "{effects:?}"
        );
    }
}

#[test]
fn in_json_the_summary_precedes_the_warnings_and_the_human_lines_are_left_out() {
    let (end, _) = ended(
        ReportReason::Aborted,
        [
            BookOutcome::Sent(Fate::PossiblyPartial),
            BookOutcome::Sent(Fate::NotSent),
        ],
    );
    let lines = run(settings(Format::Json, Verbosity::Quiet), [end]);
    assert!(
        matches!(
            lines.as_slice(),
            [Line::Out(ended), Line::Out(summary), Line::Err(partial)]
                if ended.starts_with("{\"event\":")
                    && summary.starts_with("{\"summary\":{\"exit\":5,")
                    && partial == PARTIAL_HINT
        ),
        "{lines:?}"
    );
}

#[test]
fn invalid_books_are_each_named_on_stderr_or_summarized_in_json() {
    use calibre_files_core::{InputProblem, InvalidInputs, ProblemKind};

    let invalid = || {
        Input::Unstarted(Unstarted::Invalid(InvalidInputs {
            problems: Box::new([InputProblem {
                book: BookFile("/books/missing.epub".into()),
                kind: ProblemKind::NotFound,
            }]),
        }))
    };
    assert_eq!(
        run(settings(Format::Human, Verbosity::Milestones), [invalid()]),
        [Line::Err("/books/missing.epub: not found".to_owned())]
    );
    assert_eq!(
        run(settings(Format::Json, Verbosity::Milestones), [invalid()]),
        [out(
            "{\"summary\":{\"exit\":2,\"invalid\":{\"problems\":[{\"book\":\"/books/missing.epub\",\"kind\":\"NotFound\"}]}}}"
        )]
    );
}

#[test]
fn a_hostile_name_is_one_plain_line_and_never_hides_what_follows_it() {
    use calibre_files_core::{InputProblem, ProblemKind};
    use calibre_files_frontend::{Notice, Numbered, Output};

    let shown = |path: &str| {
        let file = || BookFile(path.into());
        let book = || Numbered {
            index: BookIndex(0),
            of: 1,
            file: Some(file()),
        };
        Renderer::new(settings(Format::Human, Verbosity::Milestones))
            .render(
                &[
                    Output::Notice(Notice::Sending {
                        book: book(),
                        length: BookLength::new(1000).unwrap(),
                        on_reader: None,
                    }),
                    Output::Notice(Notice::Finished {
                        book: book(),
                        outcome: BookOutcome::TooLarge,
                    }),
                    Output::Notice(Notice::PartialBook { file: file() }),
                    Output::Notice(Notice::Problem(InputProblem {
                        book: file(),
                        kind: ProblemKind::NotFound,
                    })),
                ],
                &Moment::now(),
            )
            .1
    };
    let plain = shown("/books/Dune .epub");
    assert_eq!(plain.len(), 4);
    assert_eq!(shown("/books/Du\u{1b}[31mne\n\u{202e}.epub"), plain);
    assert_eq!(shown("/books\u{1b}]0;/Dune .epub\u{9d}0;"), plain);
}

#[test]
fn json_escapes_every_unsafe_character_and_keeps_the_exact_name() {
    use calibre_files_core::{InputProblem, InvalidInputs, ProblemKind};
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct SummaryLine {
        summary: Summary,
    }
    #[derive(Deserialize)]
    struct Summary {
        invalid: InvalidInputs,
    }

    let problems = InvalidInputs {
        problems: Box::new([InputProblem {
            book: BookFile("/books/\\\u{1b}[31m\n\u{7f}\u{9b}\u{202e}\u{e0001}é.epub".into()),
            kind: ProblemKind::NotFound,
        }]),
    };
    let lines = run(
        settings(Format::Json, Verbosity::Milestones),
        [Input::Unstarted(Unstarted::Invalid(problems.clone()))],
    );
    let [Line::Out(line)] = lines.as_slice() else {
        panic!("{lines:?}")
    };
    assert!(
        line.contains(r"/books/\\\u001b[31m\n\u007f\u009b\u202e\udb40\udc01é.epub"),
        "{line}"
    );
    let read: SummaryLine = serde_json::from_str(line).unwrap();
    assert_eq!(read.summary.invalid, problems);
}

#[test]
fn the_timestamp_is_rfc3339_utc() {
    let stamp = Moment::now().stamp;
    let shape: String = stamp
        .chars()
        .map(|character| {
            if character.is_ascii_digit() {
                '0'
            } else {
                character
            }
        })
        .collect();
    assert_eq!(shape, "0000-00-00T00:00:00.000000Z", "{stamp}");
}
