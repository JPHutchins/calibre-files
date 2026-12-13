// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The console: plain lines on stdout for what the core observed, with no terminal tricks. It is
//! a fold: each input and the moment it arrived give the next console and what to do.

pub mod hint;
pub mod human;
pub mod json;
pub mod progress;

use core::net::Ipv4Addr;
use std::time::Instant;

use calibre_files_core::{
    AttemptFailure, BookFile, BookOutcome, DiscoveryStatus, Event, EventKind, InvalidInputs,
    ReportReason, SessionId, SessionReport, StartSendError,
};
use calibre_files_frontend::Answer;
use calibre_files_protocol::{DeviceText, Fate, PeerText};

use crate::cli::Format;
use crate::exit::Exit;
use crate::send::confirm::question;
use progress::ProgressGate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verbosity {
    /// Errors and the summary.
    Quiet,
    Milestones,
    /// Milestones, and each book's progress.
    Progress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub format: Format,
    pub verbosity: Verbosity,
    pub timestamps: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Event(Event),
    /// Ctrl+C.
    Interrupt,
    Answered(Answer),
    /// The firewall hint's wait is over.
    HintDue,
    NotStarted(StartSendError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Out(String),
    Err(String),
    /// Put the question, without a newline, and read the answer.
    Ask(String),
    StartHintTimer,
    Cancel(SessionId),
    Confirm {
        session: SessionId,
        accept: bool,
    },
    Finish(Result<SessionReport, StartSendError>),
}

/// When an input arrived: for spacing progress, and as printed by `--timestamps`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moment {
    pub instant: Instant,
    /// The wall-clock time in RFC 3339 UTC, as the diagnostic log prints it.
    pub stamp: Box<str>,
}

impl Moment {
    #[must_use]
    pub fn now() -> Self {
        use tracing_subscriber::fmt::format::Writer;
        use tracing_subscriber::fmt::time::{FormatTime, SystemTime};

        let mut stamp = String::new();
        SystemTime.format_time(&mut Writer::new(&mut stamp)).ok();
        Self {
            instant: Instant::now(),
            stamp: stamp.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Console {
    settings: Settings,
    books: Box<[BookFile]>,
    session: Option<SessionId>,
    /// Ctrl+C presses so far.
    interrupts: u8,
    listening: Option<(u16, Option<u16>)>,
    heard_from_a_reader: bool,
    device: Option<(Ipv4Addr, DeviceText)>,
    asked: bool,
    gate: ProgressGate,
    /// A session that couldn't start ends twice, with `SessionEnded` and with `StartSend`'s
    /// error, in either order here; the end is reported once both have arrived.
    unstarted: Unstarted,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Unstarted {
    ended: bool,
    refused: Option<StartSendError>,
}

/// How much an event matters, which decides whether it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Weight {
    Milestone,
    Error,
    Progress,
}

impl Console {
    #[must_use]
    pub fn new(settings: Settings, books: Box<[BookFile]>) -> Self {
        Self {
            settings,
            books,
            session: None,
            interrupts: 0,
            listening: None,
            heard_from_a_reader: false,
            device: None,
            asked: false,
            gate: ProgressGate::default(),
            unstarted: Unstarted::default(),
        }
    }

    /// The console after `input`, and what to do about it, in order.
    #[must_use]
    pub fn step(self, input: Input, at: &Moment) -> (Self, Vec<Effect>) {
        match input {
            Input::Event(event) => self.observed(event, at),
            Input::Interrupt => self.interrupted(),
            Input::Answered(answer) => {
                let confirm = self.session.map(|session| Effect::Confirm {
                    session,
                    accept: answer == Answer::Yes,
                });
                (self, confirm.into_iter().collect())
            }
            Input::HintDue => {
                let hint = self
                    .listening
                    .filter(|_| !self.heard_from_a_reader)
                    .map(|(tcp, udp)| Effect::Err(hint::firewall(tcp, udp)));
                (self, hint.into_iter().collect())
            }
            Input::NotStarted(error @ StartSendError::NotStarted(_)) if !self.unstarted.ended => (
                Self {
                    unstarted: Unstarted {
                        refused: Some(error),
                        ..self.unstarted
                    },
                    ..self
                },
                Vec::new(),
            ),
            Input::NotStarted(error) => {
                let effects = self.not_started(error, at);
                (self, effects)
            }
        }
    }

    fn interrupted(self) -> (Self, Vec<Effect>) {
        let first = (self.interrupts == 0)
            .then(|| Effect::Err("stopping; press Ctrl+C again to stop at once".to_owned()));
        let cancel = self.session.map(Effect::Cancel);
        (
            Self {
                interrupts: self.interrupts.saturating_add(1),
                ..self
            },
            first.into_iter().chain(cancel).collect(),
        )
    }

    fn observed(self, event: Event, at: &Moment) -> (Self, Vec<Effect>) {
        let queued_cancels: Vec<Effect> = match self.session {
            None => (0..self.interrupts)
                .map(|_| Effect::Cancel(event.session))
                .collect(),
            Some(_) => Vec::new(),
        };
        let (gate, percent) = match &event.kind {
            EventKind::Progress {
                index,
                sent,
                length,
            } if self.settings.verbosity == Verbosity::Progress => {
                self.gate.admit(*index, *sent, length.get(), at.instant)
            }
            _ => (self.gate, None),
        };
        let first_question = !self.asked;
        let console = Self {
            session: Some(event.session),
            gate,
            ..self
        }
        .noted(&event.kind);
        let shown = console.shows(&event.kind, percent);
        let printed: Vec<Effect> = match (shown, console.settings.format) {
            (false, _) => Vec::new(),
            (true, Format::Json) => {
                vec![printed(json::event(&event, console.stamp(at).as_deref()))]
            }
            (true, Format::Human) => human::event(
                &event.kind,
                &console.books,
                percent,
                console.settings.verbosity,
            )
            .into_iter()
            .map(|line| Effect::Out(console.stamped(&line, at)))
            .collect(),
        };
        let reacted = console.reaction(event.kind, first_question, at);
        let effects = queued_cancels
            .into_iter()
            .chain(printed)
            .chain(reacted)
            .collect();
        (console, effects)
    }

    /// The console once it has seen `kind`.
    fn noted(self, kind: &EventKind) -> Self {
        match kind {
            EventKind::Listening {
                port, discovery, ..
            } => Self {
                listening: Some((
                    *port,
                    match discovery {
                        DiscoveryStatus::Answering { port } => Some(*port),
                        DiscoveryStatus::Unavailable | DiscoveryStatus::Off => None,
                    },
                )),
                ..self
            },
            EventKind::DeviceDiscovered { .. } | EventKind::AttemptEnded { .. } => Self {
                heard_from_a_reader: true,
                ..self
            },
            EventKind::DeviceConnected { from, identity } => Self {
                heard_from_a_reader: true,
                device: Some((*from, identity.name.clone())),
                ..self
            },
            EventKind::ConfirmationRequested { .. } => Self {
                asked: true,
                ..self
            },
            EventKind::SessionEnded { report }
                if matches!(report.reason, ReportReason::NotStarted(_)) =>
            {
                Self {
                    unstarted: Unstarted {
                        ended: true,
                        ..self.unstarted
                    },
                    ..self
                }
            }
            EventKind::BookStarted { .. }
            | EventKind::Progress { .. }
            | EventKind::BookFinished { .. }
            | EventKind::SessionEnded { .. } => self,
        }
    }

    fn shows(&self, kind: &EventKind, percent: Option<u64>) -> bool {
        match (self.settings.verbosity, weight(kind)) {
            (_, Weight::Error)
            | (Verbosity::Milestones | Verbosity::Progress, Weight::Milestone) => true,
            (Verbosity::Progress, Weight::Progress) => percent.is_some(),
            (Verbosity::Quiet, Weight::Milestone | Weight::Progress)
            | (Verbosity::Milestones, Weight::Progress) => false,
        }
    }

    /// What `kind` asks of the host beyond printing it.
    /// The question is put once per run, however often a reader asks to be confirmed.
    fn reaction(&self, kind: EventKind, first_question: bool, at: &Moment) -> Vec<Effect> {
        match kind {
            EventKind::Listening { .. } => vec![Effect::StartHintTimer],
            EventKind::ConfirmationRequested { .. } if first_question => {
                let (from, device) = self
                    .device
                    .clone()
                    .unwrap_or((Ipv4Addr::UNSPECIFIED, DeviceText::from(&PeerText::from(""))));
                vec![Effect::Ask(question(
                    self.books.len(),
                    device.as_str(),
                    from,
                ))]
            }
            EventKind::SessionEnded { report } => self.ended(report, at),
            _ => Vec::new(),
        }
    }

    fn ended(&self, report: SessionReport, at: &Moment) -> Vec<Effect> {
        if let ReportReason::NotStarted(_) = report.reason {
            return self
                .unstarted
                .refused
                .clone()
                .map_or_else(Vec::new, |error| self.not_started(error, at));
        }
        let exit = Exit::of_report(&report);
        let summary: Vec<Effect> = match self.settings.format {
            Format::Json => vec![printed(json::summary(
                exit,
                &json::Ending::Report(&report),
                self.stamp(at).as_deref(),
            ))],
            Format::Human => human::summary(&report)
                .into_iter()
                .map(|line| Effect::Out(self.stamped(&line, at)))
                .collect(),
        };
        summary
            .into_iter()
            .chain(warnings(&report).into_iter().map(Effect::Err))
            .chain([Effect::Finish(Ok(report))])
            .collect()
    }

    fn not_started(&self, error: StartSendError, at: &Moment) -> Vec<Effect> {
        let printed = match self.settings.format {
            Format::Json => printed(json::summary(
                Exit::of_send(&Err(error.clone())),
                &json::Ending::Error(&error),
                self.stamp(at).as_deref(),
            )),
            Format::Human => Effect::Err(human::refused(&error)),
        };
        vec![printed, Effect::Finish(Err(error))]
    }

    fn stamp(&self, at: &Moment) -> Option<String> {
        self.settings.timestamps.then(|| at.stamp.to_string())
    }

    fn stamped(&self, line: &str, at: &Moment) -> String {
        self.stamp(at)
            .map_or_else(|| line.to_owned(), |stamp| format!("{stamp} {line}"))
    }
}

/// What to print when the books themselves can't be sent, before anything listens.
#[must_use]
pub fn invalid(settings: Settings, inputs: &InvalidInputs, at: &Moment) -> Vec<Effect> {
    match settings.format {
        Format::Json => vec![printed(json::summary(
            Exit::Usage,
            &json::Ending::Invalid(inputs),
            settings.timestamps.then(|| at.stamp.to_string()).as_deref(),
        ))],
        Format::Human => inputs
            .problems
            .iter()
            .map(|problem| Effect::Err(human::problem(problem)))
            .collect(),
    }
}

fn weight(kind: &EventKind) -> Weight {
    match kind {
        EventKind::Listening { .. }
        | EventKind::DeviceDiscovered { .. }
        | EventKind::DeviceConnected { .. }
        | EventKind::ConfirmationRequested { .. }
        | EventKind::BookStarted { .. }
        | EventKind::AttemptEnded {
            reason: AttemptFailure::ReaderLeft,
            ..
        }
        | EventKind::BookFinished {
            outcome: BookOutcome::Sent(Fate::Delivered | Fate::NotSent),
            ..
        } => Weight::Milestone,
        EventKind::Progress { .. } => Weight::Progress,
        EventKind::AttemptEnded {
            reason: AttemptFailure::Handshake(_),
            ..
        }
        | EventKind::BookFinished { .. }
        | EventKind::SessionEnded { .. } => Weight::Error,
    }
}

/// A JSON Line on stdout, or, should serde fail, why on stderr: never a silent empty line.
fn printed(line: Result<String, serde_json::Error>) -> Effect {
    line.map_or_else(
        |error| Effect::Err(format!("a line couldn't be printed as JSON: {error}")),
        Effect::Out,
    )
}

/// The stderr lines a report calls for, in every format.
#[must_use]
pub fn warnings(report: &SessionReport) -> Vec<String> {
    use calibre_files_frontend::Delivered;

    let stopped_responding = matches!(
        (&report.reason, Delivered::of(report)),
        (
            ReportReason::Failed(_) | ReportReason::WriteTimedOut,
            Delivered::Every
        )
    )
    .then(|| {
        "warning: the reader stopped responding after receiving every book; all of them are on \
         the reader"
            .to_owned()
    });
    let partial = report
        .books
        .iter()
        .filter(|book| book.outcome == BookOutcome::Sent(Fate::PossiblyPartial))
        .map(|book| {
            format!(
                "The reader may still be waiting for the rest of {name}: disconnect it in \
                 KOReader. Sending it again replaces the partial file.",
                name = human::file_name(&book.book)
            )
        });
    stopped_responding.into_iter().chain(partial).collect()
}

#[cfg(test)]
mod tests {
    use core::net::Ipv4Addr;
    use core::time::Duration;

    use calibre_files_book::Text;
    use calibre_files_core::{
        Address, AttemptFailure, BookFile, BookOutcome, BookReport, DiscoveryStatus, Event,
        EventKind, Milliseconds, ReportReason, SessionId, SessionReport, StartFailure,
        StartSendError,
    };
    use calibre_files_protocol::{
        BookIndex, BookLength, DeviceIdentity, DeviceText, Fate, HandshakeFailure, Opcode,
        PeerText, SessionError,
    };

    use super::{Console, Effect, Input, Moment, Settings, Verbosity};
    use crate::cli::Format;
    use calibre_files_frontend::Answer;

    const SESSION: SessionId = SessionId(7);
    const READER: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 42);

    fn settings(format: Format, verbosity: Verbosity) -> Settings {
        Settings {
            format,
            verbosity,
            timestamps: false,
        }
    }

    fn console(settings: Settings) -> Console {
        Console::new(
            settings,
            Box::new([
                BookFile("/books/Hobbit - Tolkien.epub".into()),
                BookFile("/books/Dune - Herbert.epub".into()),
            ]),
        )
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

    /// Feeds `inputs` one second apart and collects every effect, in order.
    fn run(console: Console, inputs: impl IntoIterator<Item = Input>) -> Vec<Effect> {
        let start = Moment::now();
        inputs
            .into_iter()
            .zip(0_u64..)
            .fold(
                (console, Vec::new()),
                |(console, effects), (input, second)| {
                    let at = Moment {
                        instant: start
                            .instant
                            .checked_add(Duration::from_secs(second))
                            .unwrap(),
                        stamp: start.stamp.clone(),
                    };
                    let (console, more) = console.step(input, &at);
                    (console, effects.into_iter().chain(more).collect())
                },
            )
            .1
    }

    fn out(line: &str) -> Effect {
        Effect::Out(line.to_owned())
    }

    #[test]
    fn listening_names_the_primary_address_first_and_starts_the_hint_timer() {
        assert_eq!(
            run(
                console(settings(Format::Human, Verbosity::Milestones)),
                [listening(DiscoveryStatus::Answering { port: 54982 })]
            ),
            [
                out("Listening on port 9090 at 192.168.1.20 (wlan0), 172.20.0.1 (eth0)."),
                out("Waiting for a reader: choose \"Connect to calibre\" in KOReader."),
                Effect::StartHintTimer,
            ]
        );
    }

    #[test]
    fn without_discovery_it_says_to_set_the_address() {
        let effects = run(
            console(settings(Format::Human, Verbosity::Milestones)),
            [listening(DiscoveryStatus::Unavailable)],
        );
        assert!(matches!(
            effects.get(1),
            Some(Effect::Out(line)) if line.starts_with("Discovery is unavailable")
        ));
    }

    #[test]
    fn the_firewall_hint_names_the_ports_unless_a_reader_was_heard() {
        let quiet_network = run(
            console(settings(Format::Human, Verbosity::Quiet)),
            [
                listening(DiscoveryStatus::Answering { port: 54982 }),
                Input::HintDue,
            ],
        );
        assert!(matches!(
            quiet_network.last(),
            Some(Effect::Err(hint)) if hint.contains("TCP port 9090 and UDP port 54982")
        ));
        let heard = run(
            console(settings(Format::Human, Verbosity::Quiet)),
            [
                listening(DiscoveryStatus::Answering { port: 54982 }),
                event(EventKind::DeviceDiscovered {
                    from: READER,
                    answered: true,
                }),
                Input::HintDue,
            ],
        );
        assert_eq!(heard, [Effect::StartHintTimer]);
    }

    #[test]
    fn a_ctrl_c_before_the_session_is_known_cancels_once_it_is() {
        assert_eq!(
            run(
                console(settings(Format::Human, Verbosity::Quiet)),
                [
                    Input::Interrupt,
                    Input::Interrupt,
                    listening(DiscoveryStatus::Off),
                    Input::Interrupt,
                ]
            ),
            [
                Effect::Err("stopping; press Ctrl+C again to stop at once".to_owned()),
                Effect::Cancel(SESSION),
                Effect::Cancel(SESSION),
                Effect::StartHintTimer,
                Effect::Cancel(SESSION),
            ]
        );
    }

    #[test]
    fn the_question_is_put_once_and_the_answer_confirms() {
        let requested = || {
            event(EventKind::ConfirmationRequested {
                remaining: Milliseconds(120_000),
            })
        };
        assert_eq!(
            run(
                console(settings(Format::Human, Verbosity::Quiet)),
                [
                    connected(),
                    requested(),
                    requested(),
                    Input::Answered(Answer::Yes)
                ]
            ),
            [
                Effect::Ask("Send 2 book(s) to \"Kobo Libra\" at 192.168.1.42? [y/N] ".to_owned()),
                Effect::Confirm {
                    session: SESSION,
                    accept: true
                },
            ]
        );
    }

    #[test]
    fn quiet_shows_errors_and_the_summary_only() {
        let (end, report) = ended(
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
                console(settings(Format::Human, Verbosity::Quiet)),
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
                Effect::Finish(Ok(report)),
            ]
        );
    }

    #[test]
    fn milestones_show_the_reader_leaving_quietly() {
        assert_eq!(
            run(
                console(settings(Format::Human, Verbosity::Milestones)),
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
            run(
                console(settings(Format::Human, Verbosity::Milestones)),
                inputs()
            ),
            []
        );
        assert_eq!(
            run(
                console(settings(Format::Human, Verbosity::Progress)),
                inputs()
            ),
            [out("10% of 1/2.")]
        );
    }

    #[test]
    fn every_book_delivered_then_the_eject_unanswered_is_a_warning() {
        let (end, report) = ended(
            ReportReason::Failed(SessionError::ReplyTimeout {
                awaiting: Opcode::Noop,
            }),
            [
                BookOutcome::Sent(Fate::Delivered),
                BookOutcome::Sent(Fate::Delivered),
            ],
        );
        let effects = run(console(settings(Format::Human, Verbosity::Quiet)), [end]);
        assert_eq!(
            effects,
            [
                out("Delivered 2 of 2 book(s)."),
                Effect::Err(
                    "warning: the reader stopped responding after receiving every book; all of \
                     them are on the reader"
                        .to_owned()
                ),
                Effect::Finish(Ok(report)),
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
        let effects = run(console(settings(Format::Human, Verbosity::Quiet)), [end]);
        assert_eq!(effects.first(), Some(&out("The reader stopped receiving.")));
        assert_eq!(effects.get(2), Some(&Effect::Err(PARTIAL_HINT.to_owned())));
    }

    const PARTIAL_HINT: &str = "The reader may still be waiting for the rest of Hobbit - \
                                Tolkien.epub: disconnect it in KOReader. Sending it again \
                                replaces the partial file.";

    #[test]
    fn an_abort_mid_book_names_the_book_to_free_even_when_quiet() {
        let (end, report) = ended(
            ReportReason::Aborted,
            [
                BookOutcome::Sent(Fate::PossiblyPartial),
                BookOutcome::Sent(Fate::NotSent),
            ],
        );
        assert_eq!(
            run(console(settings(Format::Human, Verbosity::Quiet)), [end]),
            [
                out("Stopped at once."),
                out("Delivered 0 of 2 book(s)."),
                Effect::Err(PARTIAL_HINT.to_owned()),
                Effect::Finish(Ok(report)),
            ]
        );
    }

    #[test]
    fn a_second_ctrl_c_once_the_session_is_known_is_a_second_cancel_said_once() {
        assert_eq!(
            run(
                console(settings(Format::Human, Verbosity::Quiet)),
                [
                    listening(DiscoveryStatus::Off),
                    Input::Interrupt,
                    Input::Interrupt
                ]
            ),
            [
                Effect::StartHintTimer,
                Effect::Err("stopping; press Ctrl+C again to stop at once".to_owned()),
                Effect::Cancel(SESSION),
                Effect::Cancel(SESSION),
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
        let effects = run(console(stamped), [listening(DiscoveryStatus::Off), end]);
        let Some(Effect::Out(first)) = effects.first() else {
            panic!("no line: {effects:?}")
        };
        assert!(
            first.starts_with("{\"at\":\"")
                && first
                    .contains("\"event\":{\"session\":7,\"kind\":{\"Listening\":{\"port\":9090,")
        );
        assert!(matches!(
            effects.get(3),
            Some(Effect::Out(summary)) if summary.contains("\"summary\":{\"exit\":4,\"report\":{")
        ));
    }

    #[test]
    fn a_refusal_before_any_session_ends_the_run_at_once() {
        assert_eq!(
            run(
                console(settings(Format::Json, Verbosity::Milestones)),
                [Input::NotStarted(StartSendError::NoBooks)]
            ),
            [
                out("{\"summary\":{\"exit\":2,\"error\":\"NoBooks\"}}"),
                Effect::Finish(Err(StartSendError::NoBooks)),
            ]
        );
    }

    /// The core ends a session that couldn't start twice: `SessionEnded` and `StartSend`'s error.
    /// Either may reach the console first; the end is reported once, from the error.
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
                [end.clone(), Input::NotStarted(error.clone())],
                [Input::NotStarted(error.clone()), end.clone()],
            ]
        };
        for inputs in orders() {
            assert_eq!(
                run(
                    console(settings(Format::Human, Verbosity::Milestones)),
                    inputs
                ),
                [
                    Effect::Err(
                        "port 9090 is in use, perhaps by calibre: close it, or choose another \
                         with --port"
                            .to_owned()
                    ),
                    Effect::Finish(Err(error.clone())),
                ]
            );
        }
        for inputs in orders() {
            let effects = run(console(settings(Format::Json, Verbosity::Quiet)), inputs);
            assert!(
                matches!(
                    effects.as_slice(),
                    [Effect::Out(ended), Effect::Out(summary), Effect::Finish(Err(_))]
                        if ended.starts_with("{\"event\":{\"session\":7,\"kind\":{\"SessionEnded\"")
                            && summary == "{\"summary\":{\"exit\":6,\"error\":{\"NotStarted\":{\"PortInUse\":{\"port\":9090}}}}}"
                ),
                "{effects:?}"
            );
        }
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
}
