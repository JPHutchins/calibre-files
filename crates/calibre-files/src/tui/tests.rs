// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cell::RefCell;
use core::time::Duration;
use std::io;
use std::time::Instant;

use calibre_files_core::{
    BookFile, BookIndex, BookLength, BookOutcome, DeviceText, Event, EventKind, Fate, InputProblem,
    InvalidInputs, ProblemKind, ReportReason, SessionId, SessionReport,
};
use calibre_files_frontend::{Frontend, Model, Notice, Numbered, Output};
use calibre_files_protocol::PeerText;
use ratatui::backend::TestBackend;
use ratatui::{Frame, Terminal};

use super::screen::Palette;
use super::terminal::{Device, Step};
use super::{SPACING, Tui, due, failure};
use crate::console::sink::Sink;
use crate::exit::Exit;
use crate::send::run::Failed;

const HOSTILE: &str = "/books/Dune\u{1b}[2J\u{9b}31m\u{202e}\u{7}.epub";
const UNFINISHED: &str = "/books/Dune.epub\u{1b}]0;";
const UNFINISHED_FOLDER: &str = "/books\u{1b}]0;/Dune.epub";

#[derive(Default)]
pub(super) struct Recording(pub(super) RefCell<Vec<String>>);

impl Sink for Recording {
    fn out(&self, line: &str) {
        self.0.borrow_mut().push(line.to_owned());
    }

    fn err(&self, line: &str) {
        self.0.borrow_mut().push(format!("stderr: {line}"));
    }

    fn ask(&self, question: &str) {
        self.0.borrow_mut().push(question.to_owned());
    }
}

struct Memory {
    screen: Terminal<TestBackend>,
    entered: Vec<Step>,
    draws: usize,
    stuck: bool,
}

impl Memory {
    fn new(stuck: bool) -> Self {
        Self {
            screen: Terminal::new(TestBackend::new(80, 24)).unwrap(),
            entered: Vec::new(),
            draws: 0,
            stuck,
        }
    }

    fn text(&self) -> String {
        self.screen
            .backend()
            .buffer()
            .content
            .iter()
            .map(ratatui::buffer::Cell::symbol)
            .collect()
    }
}

impl Device for Memory {
    fn enter(&mut self, step: Step) -> io::Result<()> {
        self.entered.push(step);
        Ok(())
    }

    fn leave(&mut self, _: Step) -> io::Result<()> {
        if self.stuck {
            Err(io::Error::other("stuck"))
        } else {
            Ok(())
        }
    }

    fn ring(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn draw(&mut self, paint: impl FnOnce(&mut Frame<'_>)) -> io::Result<()> {
        self.draws = self.draws.saturating_add(1);
        self.screen.draw(paint).unwrap();
        Ok(())
    }
}

fn numbered(file: &str) -> Numbered {
    Numbered {
        index: BookIndex(0),
        of: 1,
        file: Some(BookFile(file.into())),
    }
}

fn finished(file: &str, outcome: BookOutcome) -> Output {
    Output::Notice(Notice::Finished {
        book: numbered(file),
        outcome,
    })
}

fn progress() -> [Output; 2] {
    let length = BookLength::new(100).unwrap();
    [
        Output::Observed(Event {
            session: SessionId(1),
            kind: EventKind::Progress {
                index: BookIndex(0),
                sent: 50,
                length,
            },
        }),
        Output::Notice(Notice::Progress {
            book: numbered(HOSTILE),
            sent: 50,
            length,
        }),
    ]
}

fn shown(outputs: &[Output], stuck: bool) -> (String, Vec<String>) {
    let printed = Recording::default();
    let model = Model::new(Box::new([BookFile(HOSTILE.into())]));
    let mut tui = Tui::new(Memory::new(stuck), Palette::Colour, &printed);
    tui.present(outputs, model.view()).unwrap();
    assert!(printed.0.borrow().is_empty());
    assert_eq!(tui.teardown().is_err(), stuck);
    let screen = tui.device.text();
    (screen, printed.0.into_inner())
}

#[test]
fn closing_prints_the_failures_the_summary_and_the_warnings() {
    let refused = BookOutcome::Sent(Fate::Refused {
        message: DeviceText::from(&PeerText::from("Disk full")),
    });
    let (_, printed) = shown(
        &[
            Output::Notice(Notice::ReaderFound {
                from: core::net::Ipv4Addr::LOCALHOST,
            }),
            finished("/b/Emma.epub", BookOutcome::Sent(Fate::Delivered)),
            finished("/b/Dune.epub", refused),
            Output::Notice(Notice::DifferentVersion {
                book: numbered("/b/Dune.epub"),
            }),
            Output::Notice(Notice::Stopping),
            Output::Notice(Notice::FirewallHint {
                tcp: 9090,
                discovery: None,
            }),
            Output::Notice(Notice::Tally {
                delivered: 1,
                of: 2,
            }),
            Output::Notice(Notice::StoppedRespondingAfterEvery),
        ],
        false,
    );
    assert_eq!(
        printed,
        [
            "The reader refused 1/1, Dune.epub: Disk full",
            "Delivered 1 of 2 book(s).",
            "stderr: warning: the reader stopped responding after receiving every book; all of \
             them are on the reader"
        ]
    );
}

#[test]
fn hostile_names_are_shown_and_printed_without_their_controls() {
    let (screen, printed) = shown(
        &[
            finished(HOSTILE, BookOutcome::TooLarge),
            finished(UNFINISHED, BookOutcome::TooLarge),
            Output::Notice(Notice::PartialBook {
                file: BookFile(HOSTILE.into()),
            }),
            Output::Notice(Notice::Problem(InputProblem {
                book: BookFile(UNFINISHED.into()),
                kind: ProblemKind::NotFound,
            })),
            Output::Notice(Notice::Problem(InputProblem {
                book: BookFile(UNFINISHED_FOLDER.into()),
                kind: ProblemKind::NotAFile,
            })),
        ],
        false,
    );
    assert_eq!(
        printed,
        [
            "1/1, Dune.epub is too large to send.",
            "1/1, Dune.epub is too large to send.",
            "stderr: The reader may still be waiting for the rest of Dune.epub: disconnect it in \
             KOReader. Sending it again the same way replaces the partial file.",
            "stderr: /books/Dune.epub: not found",
            "stderr: /books/Dune.epub: not a file",
        ]
    );
    assert!(screen.contains("1/1, Dune.epub is too large to send."));
    assert!(!screen.contains(|character: char| character.is_control() || character == '\u{202e}'));
}

#[test]
fn a_terminal_that_cant_be_put_back_says_so_after_the_summary() {
    let (_, printed) = shown(
        &[Output::Notice(Notice::Tally {
            delivered: 1,
            of: 1,
        })],
        true,
    );
    assert_eq!(
        printed,
        [
            "Delivered 1 of 1 book(s).",
            "stderr: the terminal couldn't be put back as it was (stuck): if it misbehaves, run \
             reset"
        ]
    );
}

#[test]
fn a_failed_attempt_is_not_printed_when_no_book_was_chosen() {
    use calibre_files_core::{AttemptFailure, HandshakeFailure};
    use calibre_files_frontend::Place;

    let printed = Recording::default();
    let mut tui = Tui::new(Memory::new(false), Palette::Colour, &printed);
    let failed = Output::Notice(Notice::AttemptEnded {
        from: core::net::Ipv4Addr::LOCALHOST,
        reason: AttemptFailure::Handshake(HandshakeFailure::PasswordMismatch),
    });
    tui.present(&[failed], Model::choosing(Place::Drives).0.view())
        .unwrap();
    tui.teardown().unwrap();
    assert!(printed.0.borrow().is_empty());
}

#[test]
fn each_send_is_printed_and_what_was_told_over_the_list_after_it_isnt() {
    use calibre_files_frontend::{Action, Input, Named, Place};

    let printed = Recording::default();
    let mut tui = Tui::new(Memory::new(false), Palette::Colour, &printed);
    let missing = Input::Unstarted(calibre_files_frontend::Unstarted::Invalid(InvalidInputs {
        problems: Box::new([InputProblem {
            book: BookFile("Dune.epub".into()),
            kind: ProblemKind::NotFound,
        }]),
    }));
    let (model, _) = Model::going_on(
        Box::new([BookFile("Dune.epub".into())]),
        Named {
            folder: Place::Drives,
            files: Box::new([]),
        },
    );
    tui.present(&[], model.view()).unwrap();
    let (result, outputs) = model.step(missing);
    tui.present(&outputs, result.view()).unwrap();
    let list = result.step(Input::Action(Action::Back)).0;
    tui.present(&[], list.view()).unwrap();
    assert_eq!(tui.notices, const { &[] as &[Notice] });
    let ignored = Notice::ReaderIgnored {
        from: core::net::Ipv4Addr::LOCALHOST,
    };
    let told = finished("/b/Emma.epub", BookOutcome::TooLarge);
    tui.present(&[Output::Notice(ignored), told], list.view())
        .unwrap();
    tui.teardown().unwrap();
    assert_eq!(printed.0.into_inner(), ["stderr: Dune.epub: not found"]);
}

#[test]
fn a_terminal_can_be_opened_again() {
    let printed = Recording::default();
    let mut tui = Tui::new(Memory::new(false), Palette::Colour, &printed);
    tui.setup().unwrap();
    assert_eq!(tui.device.entered, Step::ALL);
    tui.teardown().unwrap();
    assert!(!tui.held.hold("while it is closed".to_owned()));
    tui.setup().unwrap();
    assert!(tui.held.hold("while it is open".to_owned()));
    assert_eq!(tui.device.entered, [Step::ALL, Step::ALL].concat());
}

#[test]
fn a_panic_elsewhere_is_printed_once_the_terminal_is_back() {
    let printed = Recording::default();
    let mut tui = Tui::new(Memory::new(false), Palette::Colour, &printed);
    assert!(
        tui.held
            .hold("thread 'calibre-book-io' panicked".to_owned())
    );
    tui.teardown().unwrap();
    assert_eq!(
        printed.0.into_inner(),
        ["stderr: thread 'calibre-book-io' panicked"]
    );
}

#[test]
fn a_tui_that_never_started_has_no_exit_and_one_that_failed_later_an_abort() {
    let gone = || io::Error::other("gone");
    assert_eq!(
        failure(&Failed::Starting(gone()), "the send was stopped"),
        (
            "the TUI couldn't start (gone); --ui console needs no screen".to_owned(),
            None
        )
    );
    assert_eq!(
        failure(&Failed::Showing(gone()), "the send was stopped"),
        (
            "the TUI failed (gone), so the send was stopped".to_owned(),
            Some(Exit::Aborted)
        )
    );
    assert_eq!(
        failure(&Failed::Showing(gone()), "nothing was sent").0,
        "the TUI failed (gone), so nothing was sent"
    );
}

#[test]
fn progress_is_never_a_notice() {
    let (screen, printed) = shown(&progress(), false);
    assert!(!screen.contains("50% of 1/1."));
    assert_eq!(printed, Vec::<String>::new());
}

#[test]
fn only_progress_waits_for_the_next_draw() {
    let start = Instant::now();
    let after = |wait: Duration| start.checked_add(wait).unwrap();
    let soon = after(Duration::from_millis(1));
    assert!(due(&progress(), None, start));
    assert!(!due(&progress(), Some(start), soon));
    assert!(due(&progress(), Some(start), after(SPACING)));
    assert!(due(&[], Some(start), soon));
    assert!(due(
        &[finished(HOSTILE, BookOutcome::Sent(Fate::Delivered))],
        Some(start),
        soon
    ));
}

#[test]
fn a_burst_of_progress_is_drawn_once() {
    let printed = Recording::default();
    let model = Model::new(Box::new([BookFile(HOSTILE.into())]));
    let mut tui = Tui::new(Memory::new(false), Palette::Colour, &printed);
    tui.drawn = Instant::now().checked_add(Duration::from_secs(60));
    for _ in 0..100 {
        tui.present(&progress(), model.view()).unwrap();
    }
    assert_eq!(tui.device.draws, 0);
    tui.present(&[], model.view()).unwrap();
    assert_eq!(tui.device.draws, 1);
}

#[test]
fn invalid_books_are_all_named_after_the_screen() {
    use calibre_files_frontend::{Input, Unstarted};

    let problem = |name: &str| InputProblem {
        book: BookFile(name.into()),
        kind: ProblemKind::NotFound,
    };
    let (_, outputs) =
        Model::new(Box::new([])).step(Input::Unstarted(Unstarted::Invalid(InvalidInputs {
            problems: Box::new([problem("pasword"), problem("set")]),
        })));
    let (_, printed) = shown(&outputs, false);
    assert_eq!(
        printed,
        ["stderr: pasword: not found", "stderr: set: not found"]
    );
}

#[test]
fn a_cancelled_session_says_so_after_the_screen() {
    use calibre_files_frontend::{Action, Input};

    let ended = Event {
        session: SessionId(1),
        kind: EventKind::SessionEnded {
            report: SessionReport {
                session: SessionId(1),
                reason: ReportReason::Cancelled,
                device: None,
                books: Box::new([]),
                attempts: 0,
            },
        },
    };
    let (model, _) = Model::new(Box::new([])).step(Input::Checked);
    let (model, _) = model.step(Input::Action(Action::Stop));
    let (_, outputs) = model.step(Input::Event(ended));
    let (_, printed) = shown(&outputs, false);
    assert_eq!(printed, ["Cancelled.", "Delivered 0 of 0 book(s)."]);
}

#[rstest::rstest]
#[case::beside_its_result(false)]
#[case::waiting_until_it_ended(true)]
fn a_send_that_follows_another_without_the_list_shows_none_of_its_notices(#[case] waiting: bool) {
    use calibre_files_core::StartSendError;
    use calibre_files_frontend::{Input, Named, Place, Unstarted};

    let dune = BookFile("/books/Dune.epub".into());
    let named = Named {
        folder: Place::Folder("/books".into()),
        files: Box::new([dune.clone()]),
    };
    let refused = Input::Unstarted(Unstarted::Refused(StartSendError::NoBooks));
    let handed = Input::Handed(Box::new([BookFile("/books/Emma.epub".into())]));
    let printed = Recording::default();
    let mut tui = Tui::new(Memory::new(false), Palette::Colour, &printed);
    let (model, outputs) = Model::going_on(Box::new([dune]), named);
    tui.present(&outputs, model.view()).unwrap();
    let steps = if waiting {
        [Input::Checked, handed, refused]
    } else {
        [Input::Checked, refused, handed]
    };
    steps.into_iter().fold(model, |model, input| {
        let (model, outputs) = model.step(input);
        tui.present(&outputs, model.view()).unwrap();
        model
    });
    let screen = tui.device.text();
    assert!(
        screen.contains("Emma") && !screen.contains("no books to send"),
        "{screen}"
    );
    tui.teardown().unwrap();
    assert_eq!(printed.0.into_inner(), ["stderr: no books to send"]);
}
