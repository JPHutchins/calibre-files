// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! One thread runs the executor, and everything the session needs to hear (events, Ctrl+C, the
//! answer, a key, a timer) arrives on one channel.

use core::fmt::Display;
use core::time::Duration;
use std::time::Instant;

use async_executor::LocalExecutor;
use async_signal::{Signal, Signals};
use calibre_files_core::{BookFile, Core, Event, Hooks, Observer, SendOptions};
use calibre_files_frontend::{Action, Frontend, Input, Model, Output, Timer, View};
use futures_lite::{StreamExt, future, stream};

use super::Plan;
use super::confirm::{Asker, Press};
use super::early::EarlyPresses;
use super::perform::Session;
use crate::console::Console;
use crate::console::sink::Sink;
use crate::exit::Exit;
use crate::folders::Read;

pub(super) enum Heard {
    Input(Input),
    Press(Press),
}

struct Underway {
    model: Model,
    early: EarlyPresses,
    worst: Option<Exit>,
}

impl Underway {
    fn ignores(&self, heard: &Heard) -> bool {
        match heard {
            Heard::Press(press) => {
                self.early.ignore(*press, Instant::now()) && {
                    tracing::debug!(?press, "too soon after what was on the screen before");
                    true
                }
            }
            Heard::Input(_) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed<E> {
    /// Nothing listened.
    Starting(E),
    /// The session was dropped with it.
    Showing(E),
}

pub fn run(plan: Plan, asker: &impl Asker, sink: &impl Sink) -> Exit {
    let Plan {
        books,
        options,
        settings,
    } = plan;
    let Ok(exit) = run_with(
        &Core::new(),
        books,
        options,
        asker,
        &mut Console::new(settings, sink),
        after(Timer::FirewallHint),
    );
    exit
}

/// # Errors
///
/// The frontend's, from `setup` or `present`, which ends the run; `teardown` is still tried after
/// `present`. Between sends, and once the last has ended, a frontend that fails changes nothing about
/// how they went.
pub fn run_with<H: Hooks, F: Frontend<Error: Display>>(
    core: &Core<H>,
    books: Box<[BookFile]>,
    options: SendOptions,
    asker: &impl Asker,
    frontend: &mut F,
    hint_after: Duration,
) -> Result<Exit, Failed<F::Error>> {
    use crate::folders;

    let check = Output::Check(books.clone());
    run_from(
        core,
        (Model::new(books), vec![check]),
        options,
        folders::read,
        asker,
        frontend,
        hint_after,
    )
    .map(|exit| exit.unwrap_or(Exit::Aborted))
}

/// The worst of the sends; `None` when no press can come any more and no book was chosen.
///
/// # Errors
///
/// As for [`run_with`].
pub fn run_from<H: Hooks, F: Frontend<Error: Display>>(
    core: &Core<H>,
    (model, first): (Model, Vec<Output>),
    options: SendOptions,
    read: Read,
    asker: &impl Asker,
    frontend: &mut F,
    hint_after: Duration,
) -> Result<Option<Exit>, Failed<F::Error>> {
    let interrupts = Signals::new([Signal::Int])
        .inspect_err(|error| tracing::warn!(%error, "Ctrl+C can't be caught; it will end the process at once"))
        .ok();
    frontend
        .setup()
        .inspect_err(
            |error| tracing::error!(%error, "the frontend couldn't start; nothing listens"),
        )
        .map_err(Failed::Starting)?;
    let observer = core.observe();
    let executor = LocalExecutor::new();
    let ended = frontend
        .present(&[], model.view())
        .inspect_err(|error| tracing::error!(%error, "the frontend failed; nothing listens"))
        .map_err(Failed::Starting)
        .and_then(|()| {
            let session = Session {
                executor: &executor,
                core,
                asker,
                options,
                read,
                hint_after,
            };
            async_io::block_on(executor.run(session.run(
                (model, first),
                &observer,
                interrupts.as_ref(),
                frontend,
            )))
            .map_err(Failed::Showing)
        });
    drop(
        frontend
            .teardown()
            .inspect_err(|error| tracing::error!(%error, "the frontend couldn't tear down")),
    );
    ended
}

pub(crate) fn after(timer: Timer) -> Duration {
    Duration::from_millis(timer.after().0)
}

/// A press can't be meant for one that has only just taken the place of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shown {
    Send,
    Result,
    List,
    QuestionOverTheList,
}

impl Shown {
    fn by(view: &View) -> Self {
        use calibre_files_frontend::Run;

        match (&view.choosing, view.run) {
            (Some(_), _) if view.asking().is_some() => Self::QuestionOverTheList,
            (Some(_), _) => Self::List,
            (None, Run::Ended) => Self::Result,
            (None, Run::Underway | Run::Stopped) => Self::Send,
        }
    }
}

impl<'executor, H: Hooks, A: Asker> Session<'_, 'executor, H, A> {
    async fn run<F: Frontend<Error: Display>>(
        &self,
        (model, first): (Model, Vec<Output>),
        observer: &'executor Observer<Event>,
        interrupts: Option<&'executor Signals>,
        frontend: &mut F,
    ) -> Result<Option<Exit>, F::Error> {
        let (inputs, received) = async_channel::unbounded::<Heard>();
        if let Some(signals) = interrupts {
            self.forward(
                signals.map(|_| Heard::Press(Press::Action(Action::Stop))),
                &inputs,
            );
        }
        self.forward(self.asker.presses().map(Heard::Press), &inputs);
        self.forward(
            self.asker
                .handed()
                .map(|books| Heard::Input(Input::Handed(books))),
            &inputs,
        );
        self.forward(
            stream::unfold(observer, |observer| async move {
                observer
                    .next()
                    .await
                    .map(|event| (Heard::Input(Input::Event(event)), observer))
            }),
            &inputs,
        );
        for output in &first {
            self.perform(output, &inputs);
        }
        let halted = core::pin::pin!(received)
            .map(Ok)
            .try_fold(
                Underway {
                    model,
                    early: EarlyPresses::default(),
                    worst: None,
                },
                |underway, heard| {
                    let too_soon = underway.ignores(&heard);
                    let Underway {
                        model,
                        early,
                        worst,
                    } = underway;
                    if matches!(heard, Heard::Press(Press::Gone)) && model.view().choosing.is_some()
                    {
                        return Err(Ok(worst));
                    }
                    let before = Shown::by(model.view());
                    let (model, outputs) = if too_soon {
                        (model, Vec::new())
                    } else {
                        stepped(model, heard)
                    };
                    let presented = frontend
                        .present(&outputs, model.view())
                        .inspect_err(|error| tracing::error!(%error, "the frontend failed"));
                    let early = early.after(
                        &outputs,
                        too_soon || before != Shown::by(model.view()),
                        Instant::now(),
                    );
                    let worst = outputs.iter().fold(worst, worse);
                    let over = outputs
                        .iter()
                        .any(|output| matches!(output, Output::Ended(_)));
                    match presented {
                        Err(error)
                            if !over
                                && (worst.is_none() || Shown::by(model.view()) == Shown::Send) =>
                        {
                            Err(Err(error))
                        }
                        presented => {
                            for output in &outputs {
                                self.perform(output, &inputs);
                            }
                            if over || presented.is_err() {
                                Err(Ok(worst))
                            } else {
                                Ok(Underway {
                                    model,
                                    early,
                                    worst,
                                })
                            }
                        }
                    }
                },
            )
            .await;
        match halted {
            Err(ended) => ended,
            Ok(_) => future::pending().await,
        }
    }
}

/// Leaving the list of books adds nothing to a send.
fn worse(worst: Option<Exit>, output: &Output) -> Option<Exit> {
    use calibre_files_frontend::Ending;

    match output {
        Output::Ended(Ending::Stopped { books: 0 }) => worst.or(Some(Exit::Stopped)),
        Output::SendOver(ending) | Output::Ended(ending) => {
            if let Ending::Stopped { books } = ending {
                tracing::info!(books, "stopped before a session had the books");
            }
            let exit = Exit::of_ending(ending);
            tracing::debug!(?exit, "a send is over");
            worst.max(Some(exit))
        }
        Output::Observed(_)
        | Output::Notice(_)
        | Output::Ask(_)
        | Output::Request(_)
        | Output::Start(_)
        | Output::Read(_)
        | Output::Check(_)
        | Output::Begin(_)
        | Output::HandedOver(_) => worst,
    }
}

fn stepped(model: Model, heard: Heard) -> (Model, Vec<Output>) {
    let input = match heard {
        Heard::Press(press) => meant(press, model.view()),
        Heard::Input(input) => Some(input),
    };
    match input {
        Some(input) => model.step(input),
        None => (model, Vec::new()),
    }
}

/// By what is on the screen.
fn meant(press: Press, view: &View) -> Option<Input> {
    use calibre_files_frontend::{Answer, PickAction, PickInput};

    match press {
        Press::Action(action) => Some(Input::Action(action)),
        Press::Enter if Shown::by(view) == Shown::List => {
            Some(Input::Pick(PickInput::Action(PickAction::Enter)))
        }
        Press::Enter | Press::Dismiss if Shown::by(view) == Shown::Result => {
            Some(Input::Action(Action::Back))
        }
        Press::Enter | Press::Dismiss => Some(Input::Action(Action::Answer(Answer::No))),
        Press::Pick(action) => {
            tracing::debug!(?action, "a key for the list of books");
            Some(Input::Pick(PickInput::Action(action)))
        }
        Press::Gone => Some(Input::Action(Action::Stop)),
        Press::Redraw => None,
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use core::net::Ipv4Addr;
    use std::net::TcpStream;
    use std::sync::mpsc;

    use async_channel::{Receiver, Sender};
    use async_io::Async;
    use calibre_files_core::{
        Admission, AfterSend, BookFile, Core, Discovery, Event, EventKind, Milliseconds, Replace,
        SendOptions, SourcePolicy,
    };
    use calibre_files_frontend::{Action, Answer, Frontend, Output, Timer, View};
    use calibre_files_test_support::{ReaderScript, Received, session};

    use core::time::Duration;

    use futures_lite::{Stream, stream};
    use rstest::rstest;

    use super::{Failed, Plan, after, run_from, run_with};
    use crate::cli::Format;
    use crate::console::sink::Sink;
    use crate::console::{Console, Settings, Verbosity};
    use crate::exit::Exit;
    use crate::send::confirm::{Asker, Press};

    struct Scripted(Answer);

    impl Asker for Scripted {
        fn answer(&self) -> impl Future<Output = Answer> {
            core::future::ready(self.0)
        }
    }

    /// Presses once the session listens.
    struct Pressing {
        presses: &'static [Press],
        listens: Receiver<()>,
    }

    impl Asker for Pressing {
        fn answer(&self) -> impl Future<Output = Answer> {
            core::future::pending()
        }

        fn presses(&self) -> impl Stream<Item = Press> {
            use futures_lite::StreamExt;

            stream::once_future(self.listens.recv())
                .flat_map(|_| stream::iter(self.presses.iter().copied()))
        }
    }

    fn sent(plan: Plan, answer: Answer, sink: &Recording, hint_after: Duration) -> Exit {
        let Plan {
            books,
            options,
            settings,
        } = plan;
        let Ok(exit) = run_with(
            &Core::new(),
            books,
            options,
            &Scripted(answer),
            &mut Console::new(settings, sink),
            hint_after,
        );
        exit
    }

    struct Recording {
        lines: RefCell<Vec<String>>,
        port: mpsc::Sender<u16>,
    }

    impl Sink for Recording {
        fn out(&self, line: &str) {
            if let Some(port) = line
                .strip_prefix("Listening on port ")
                .and_then(|rest| rest.split([' ', '.']).next())
                .and_then(|port| port.parse().ok())
            {
                self.port.send(port).unwrap();
            }
            self.lines.borrow_mut().push(line.to_owned());
        }

        fn err(&self, line: &str) {
            self.lines.borrow_mut().push(format!("stderr: {line}"));
        }

        fn ask(&self, question: &str) {
            self.lines.borrow_mut().push(question.to_owned());
        }
    }

    fn confirmed(answer: Answer) -> (Exit, Vec<String>, Received) {
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Hobbit - Tolkien.txt");
        std::fs::write(&book, b"A small book.\n").unwrap();
        let (port, listening) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            let port = listening.recv().unwrap();
            async_io::block_on(async {
                let link = Async::<TcpStream>::connect((Ipv4Addr::LOCALHOST, port))
                    .await
                    .unwrap();
                session(link, &ReaderScript::default()).await.unwrap()
            })
        });
        let sink = Recording {
            lines: RefCell::default(),
            port,
        };
        let exit = sent(
            Plan {
                books: Box::new([BookFile(book.to_str().unwrap().into())]),
                options: SendOptions {
                    port: 0,
                    connect_timeout: Milliseconds(10_000),
                    admission: Admission::Confirm {
                        timeout: Milliseconds(10_000),
                    },
                    sources: SourcePolicy::default(),
                    discovery: Discovery::Off,
                    replace: Replace::Always,
                    after: AfterSend::End,
                },
                settings: Settings {
                    format: Format::Human,
                    verbosity: Verbosity::Milestones,
                    timestamps: false,
                },
            },
            answer,
            &sink,
            after(Timer::FirewallHint),
        );
        let lines = sink.lines.into_inner();
        (exit, lines, reader.join().unwrap())
    }

    #[test]
    fn a_declined_confirmation_sends_nothing_and_exits_4() {
        let (exit, lines, received) = confirmed(Answer::No);
        assert_eq!(exit, Exit::Stopped);
        assert_eq!(exit.code(), 4);
        assert_eq!(
            lines.get(2..),
            Some(
                [
                    "Connected to \"KOReader (Linux)\" at 127.0.0.1 (v2026.07.1).",
                    "Send 1 book(s) to \"KOReader (Linux)\" at 127.0.0.1? [y/N] ",
                    "1/1, Hobbit - Tolkien.txt wasn't sent.",
                    "Declined.",
                    "Delivered 0 of 1 book(s)."
                ]
                .map(str::to_owned)
                .as_slice()
            ),
            "{lines:?}"
        );
        assert!(received.books.is_empty());
    }

    #[test]
    fn an_accepted_confirmation_sends_the_book() {
        let (exit, lines, received) = confirmed(Answer::Yes);
        assert_eq!(exit, Exit::Success);
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Delivered 1 of 1 book(s).")
        );
        assert_eq!(received.books.len(), 1);
    }

    #[test]
    fn a_held_port_is_one_line_naming_it_and_exit_6() {
        use std::net::TcpListener;

        let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Hobbit - Tolkien.txt");
        std::fs::write(&book, b"A small book.\n").unwrap();
        let (unused, _) = mpsc::channel();
        let sink = Recording {
            lines: RefCell::default(),
            port: unused,
        };
        let exit = sent(
            Plan {
                books: Box::new([BookFile(book.to_str().unwrap().into())]),
                options: SendOptions {
                    port,
                    connect_timeout: Milliseconds(10_000),
                    admission: Admission::Open,
                    sources: SourcePolicy::default(),
                    discovery: Discovery::Off,
                    replace: Replace::Always,
                    after: AfterSend::End,
                },
                settings: Settings {
                    format: Format::Human,
                    verbosity: Verbosity::Milestones,
                    timestamps: false,
                },
            },
            Answer::No,
            &sink,
            after(Timer::FirewallHint),
        );
        assert_eq!(exit.code(), 6);
        assert_eq!(
            sink.lines.into_inner(),
            [format!(
                "stderr: port {port} is in use, perhaps by calibre: close it, or choose another \
                 with --port"
            )]
        );
    }

    fn unheard(hint_after: Duration) -> (Exit, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Hobbit - Tolkien.txt");
        std::fs::write(&book, b"A small book.\n").unwrap();
        let (unused, _) = mpsc::channel();
        let sink = Recording {
            lines: RefCell::default(),
            port: unused,
        };
        let exit = sent(
            Plan {
                books: Box::new([BookFile(book.to_str().unwrap().into())]),
                options: SendOptions {
                    port: 0,
                    connect_timeout: Milliseconds(1_000),
                    admission: Admission::Open,
                    sources: SourcePolicy::default(),
                    discovery: Discovery::Off,
                    replace: Replace::Always,
                    after: AfterSend::End,
                },
                settings: Settings {
                    format: Format::Human,
                    verbosity: Verbosity::Quiet,
                    timestamps: false,
                },
            },
            Answer::No,
            &sink,
            hint_after,
        );
        (exit, sink.lines.into_inner())
    }

    #[test]
    fn the_firewall_hint_waits_for_its_delay_and_no_longer() {
        let hinted = |lines: &[String]| {
            lines
                .iter()
                .any(|line| line.starts_with("stderr: Nothing has reached calibre-files yet."))
        };
        let (exit, before) = unheard(Duration::from_secs(5));
        assert_eq!(exit, Exit::NoDevice);
        assert!(!hinted(&before), "{before:?}");
        let (exit, after) = unheard(Duration::from_millis(200));
        assert_eq!(exit, Exit::NoDevice);
        assert!(hinted(&after), "{after:?}");
    }

    #[cfg(target_os = "linux")]
    struct StopsAtOnce;

    #[cfg(target_os = "linux")]
    impl Asker for StopsAtOnce {
        fn answer(&self) -> impl Future<Output = Answer> {
            core::future::pending()
        }

        fn presses(&self) -> impl Stream<Item = Press> {
            stream::once(Press::Action(Action::Stop))
        }
    }

    /// The check waits its turn behind a read that takes hours. On a thread of its own, so that a
    /// run that waits for the check fails instead.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_stop_ends_the_run_while_its_files_are_still_checked() {
        use calibre_files_core::StartSend;
        use futures_lite::future;

        const TERABYTE: u64 = 1 << 40;

        let (sent, ended) = mpsc::channel();
        let running = std::thread::spawn(move || {
            let dir = tempfile::tempdir().unwrap();
            let long = dir.path().join("Long - Ann.txt");
            std::fs::File::create(&long)
                .unwrap()
                .set_len(TERABYTE)
                .unwrap();
            let books: Box<[BookFile]> = Box::new([BookFile(long.to_str().unwrap().into())]);
            let options = SendOptions {
                port: 0,
                connect_timeout: Milliseconds(10_000),
                admission: Admission::Open,
                sources: SourcePolicy::default(),
                discovery: Discovery::Off,
                replace: Replace::Always,
                after: AfterSend::End,
            };
            let core = Core::new();
            let mut reading = core.request(StartSend {
                books: books.clone(),
                options: options.clone(),
            });
            assert!(async_io::block_on(future::poll_once(&mut reading)).is_none());
            let (unused, _) = mpsc::channel();
            let sink = Recording {
                lines: RefCell::default(),
                port: unused,
            };
            let returned = run_with(
                &core,
                books,
                options,
                &StopsAtOnce,
                &mut Console::new(
                    Settings {
                        format: Format::Json,
                        verbosity: Verbosity::Milestones,
                        timestamps: false,
                    },
                    &sink,
                ),
                after(Timer::FirewallHint),
            );
            sent.send((returned.ok(), sink.lines.into_inner())).unwrap();
        });
        assert_eq!(
            ended.recv_timeout(Duration::from_secs(20)),
            Ok((
                Some(Exit::Stopped),
                vec!["{\"summary\":{\"exit\":4,\"stopped\":{\"books\":1}}}".to_owned()]
            ))
        );
        running.join().unwrap();
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Stage {
        Setup,
        Present,
        Listen,
        /// Presenting the end.
        End,
        Teardown,
    }

    impl core::fmt::Display for Stage {
        fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            core::fmt::Debug::fmt(self, formatter)
        }
    }

    struct Faulty {
        failing: &'static [Stage],
        asked: Vec<Stage>,
        redraws: usize,
        listens: Sender<()>,
    }

    impl Faulty {
        fn at(&mut self, stage: Stage) -> Result<(), Stage> {
            self.asked.push(stage);
            if stage == Stage::Listen {
                self.listens.try_send(()).unwrap();
            }
            if self.failing.contains(&stage) {
                Err(stage)
            } else {
                Ok(())
            }
        }
    }

    impl Frontend for Faulty {
        type Error = Stage;

        fn setup(&mut self) -> Result<(), Stage> {
            self.at(Stage::Setup)
        }

        fn present(&mut self, outputs: &[Output], _: &View) -> Result<(), Stage> {
            self.redraws = self.redraws.saturating_add(usize::from(outputs.is_empty()));
            self.at(
                if outputs
                    .iter()
                    .any(|output| matches!(output, Output::Ended(_)))
                {
                    Stage::End
                } else if outputs.iter().any(|output| {
                    matches!(
                        output,
                        Output::Observed(Event {
                            kind: EventKind::Listening { .. },
                            ..
                        })
                    )
                }) {
                    Stage::Listen
                } else {
                    Stage::Present
                },
            )
        }

        fn teardown(&mut self) -> Result<(), Stage> {
            self.at(Stage::Teardown)
        }
    }

    fn to_nobody(
        presses: &'static [Press],
        failing: &'static [Stage],
    ) -> (Result<Exit, Failed<Stage>>, Faulty, Vec<EventKind>) {
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Hobbit - Tolkien.txt");
        std::fs::write(&book, b"A small book.\n").unwrap();
        let core = Core::new();
        let observer = core.observe();
        let (listens, once_it_listens) = async_channel::bounded(1);
        let mut frontend = Faulty {
            failing,
            asked: Vec::new(),
            redraws: 0,
            listens,
        };
        let returned = run_with(
            &core,
            Box::new([BookFile(book.to_str().unwrap().into())]),
            SendOptions {
                port: 0,
                connect_timeout: Milliseconds(10_000),
                admission: Admission::Open,
                sources: SourcePolicy::default(),
                discovery: Discovery::Off,
                replace: Replace::Always,
                after: AfterSend::End,
            },
            &Pressing {
                presses,
                listens: once_it_listens,
            },
            &mut frontend,
            after(Timer::FirewallHint),
        );
        drop(core);
        let events = core::iter::from_fn(|| async_io::block_on(observer.next()))
            .map(|event| event.kind)
            .collect();
        (returned, frontend, events)
    }

    fn failed(
        failing: &'static [Stage],
    ) -> (Result<Exit, Failed<Stage>>, Vec<Stage>, Vec<EventKind>) {
        let (returned, frontend, events) = to_nobody(&[], failing);
        (returned, frontend.asked, events)
    }

    /// No event at all means the session never started, so no port was bound.
    #[test]
    fn a_frontend_that_cant_start_ends_the_run_before_anything_listens() {
        assert_eq!(
            failed(&[Stage::Setup]),
            (
                Err(Failed::Starting(Stage::Setup)),
                vec![Stage::Setup],
                vec![]
            )
        );
    }

    #[test]
    fn the_first_view_is_shown_before_anything_else_happens() {
        assert_eq!(
            failed(&[Stage::Present]),
            (
                Err(Failed::Starting(Stage::Present)),
                vec![Stage::Setup, Stage::Present, Stage::Teardown],
                vec![]
            )
        );
    }

    fn listened(events: &[EventKind]) -> bool {
        events
            .iter()
            .any(|kind| matches!(kind, EventKind::Listening { .. }))
    }

    #[test]
    fn a_frontend_that_fails_to_present_is_torn_down_and_its_error_returned() {
        let (returned, asked, events) = failed(&[Stage::Listen]);
        assert_eq!(
            (returned, listened(&events)),
            (Err(Failed::Showing(Stage::Listen)), true)
        );
        assert!(
            asked.ends_with(&[Stage::Listen, Stage::Teardown]),
            "{asked:?}"
        );
    }

    /// Dropping the session may join a thread; nothing may keep the terminal from its owner.
    #[test]
    fn teardown_comes_before_the_session_is_dropped() {
        use calibre_files_core::{Cancel, SessionId};
        use futures_lite::future;

        struct Leaving<'core> {
            core: &'core Core,
            running_at_teardown: Option<bool>,
        }

        impl Frontend for Leaving<'_> {
            type Error = Stage;

            fn setup(&mut self) -> Result<(), Stage> {
                Ok(())
            }

            fn present(&mut self, _: &[Output], view: &View) -> Result<(), Stage> {
                view.listening
                    .as_ref()
                    .map_or(Ok(()), |_| Err(Stage::Listen))
            }

            fn teardown(&mut self) -> Result<(), Stage> {
                self.running_at_teardown = Some(
                    async_io::block_on(future::poll_once(self.core.request(Cancel {
                        session: SessionId(1),
                    })))
                    .is_none(),
                );
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Hobbit - Tolkien.txt");
        std::fs::write(&book, b"A small book.\n").unwrap();
        let core = Core::new();
        let mut frontend = Leaving {
            core: &core,
            running_at_teardown: None,
        };
        let (_listens, once_it_listens) = async_channel::bounded(1);
        let returned = run_with(
            &core,
            Box::new([BookFile(book.to_str().unwrap().into())]),
            SendOptions {
                port: 0,
                connect_timeout: Milliseconds(10_000),
                admission: Admission::Open,
                sources: SourcePolicy::default(),
                discovery: Discovery::Off,
                replace: Replace::Always,
                after: AfterSend::End,
            },
            &Pressing {
                presses: &[],
                listens: once_it_listens,
            },
            &mut frontend,
            after(Timer::FirewallHint),
        );
        assert_eq!(
            (returned, frontend.running_at_teardown),
            (Err(Failed::Showing(Stage::Listen)), Some(true))
        );
    }

    #[test]
    fn when_teardown_fails_too_the_present_error_is_the_one_returned() {
        let (returned, asked, events) = failed(&[Stage::Listen, Stage::Teardown]);
        assert_eq!(
            (returned, listened(&events)),
            (Err(Failed::Showing(Stage::Listen)), true)
        );
        assert!(
            asked.ends_with(&[Stage::Listen, Stage::Teardown]),
            "{asked:?}"
        );
    }

    #[rstest]
    #[case::to_tear_down(&[Stage::Teardown])]
    #[case::to_present_the_end(&[Stage::End])]
    #[case::to_do_either(&[Stage::End, Stage::Teardown])]
    fn failing_after_the_end_keeps_how_the_send_ended(#[case] failing: &'static [Stage]) {
        let (returned, frontend, _) = to_nobody(&[Press::Action(Action::Stop)], failing);
        assert_eq!(returned, Ok(Exit::Stopped));
        assert!(frontend.asked.ends_with(&[Stage::End, Stage::Teardown]));
    }

    #[test]
    fn a_redraw_presents_the_session_with_nothing_new() {
        let redraws = |presses| to_nobody(presses, &[]).1.redraws;
        let unasked = redraws(&[Press::Action(Action::Stop)]);
        assert_eq!(
            redraws(&[Press::Redraw, Press::Redraw, Press::Action(Action::Stop)]),
            unasked.saturating_add(2)
        );
    }

    /// Presses each once the time before it has passed since the moment, or since the last one.
    struct Afterwards {
        presses: &'static [(Duration, Press)],
        moment: Receiver<()>,
    }

    impl Asker for Afterwards {
        fn answer(&self) -> impl Future<Output = Answer> {
            core::future::pending()
        }

        fn presses(&self) -> impl Stream<Item = Press> {
            use futures_lite::StreamExt;

            stream::once_future(self.moment.recv())
                .flat_map(|_| stream::iter(self.presses.iter().copied()))
                .then(|(after, press)| async move {
                    async_io::Timer::after(after).await;
                    press
                })
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Drawing {
        Works,
        FailsOverTheResult,
        FailsOverTheList,
    }

    /// Tells of the first result, and whether the list was shown.
    struct GoingOn {
        over: Sender<()>,
        drawing: Drawing,
        listed: bool,
    }

    impl Frontend for GoingOn {
        type Error = Stage;

        fn setup(&mut self) -> Result<(), Stage> {
            Ok(())
        }

        fn present(&mut self, outputs: &[Output], view: &View) -> Result<(), Stage> {
            let over = outputs
                .iter()
                .any(|output| matches!(output, Output::SendOver(_)));
            if over {
                self.over.try_send(()).unwrap();
            }
            self.listed |= view.choosing.is_some();
            if over && self.drawing == Drawing::FailsOverTheResult
                || view.choosing.is_some() && self.drawing == Drawing::FailsOverTheList
            {
                Err(Stage::End)
            } else {
                Ok(())
            }
        }

        fn teardown(&mut self) -> Result<(), Stage> {
            Ok(())
        }
    }

    /// Of a send that no reader comes for. On a thread of its own, so that a run that nothing ends
    /// fails instead.
    fn went_on(
        presses: &'static [(Duration, Press)],
        drawing: Drawing,
    ) -> (Result<Option<Exit>, Failed<Stage>>, bool) {
        use calibre_files_frontend::{Listing, Model, Named, Place};

        let (sent, closed) = mpsc::channel();
        std::thread::spawn(move || {
            let dir = tempfile::tempdir().unwrap();
            let book = dir.path().join("Hobbit - Tolkien.txt");
            std::fs::write(&book, b"A small book.\n").unwrap();
            let books: Box<[BookFile]> = Box::new([BookFile(book.to_str().unwrap().into())]);
            let (over, once_it_is_over) = async_channel::bounded(1);
            let mut frontend = GoingOn {
                over,
                drawing,
                listed: false,
            };
            let returned = run_from(
                &Core::new(),
                Model::going_on(
                    books.clone(),
                    Named {
                        folder: Place::Drives,
                        files: books,
                    },
                ),
                SendOptions {
                    port: 0,
                    connect_timeout: Milliseconds(100),
                    admission: Admission::Open,
                    sources: SourcePolicy::default(),
                    discovery: Discovery::Off,
                    replace: Replace::Always,
                    after: AfterSend::GoOn,
                },
                |_| {
                    Ok(Listing {
                        entries: Box::new([]),
                        left_out: 0,
                        days: None,
                    })
                },
                &Afterwards {
                    presses,
                    moment: once_it_is_over,
                },
                &mut frontend,
                after(Timer::FirewallHint),
            );
            sent.send((returned, frontend.listed)).unwrap();
        });
        closed.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    const AT_ONCE: Duration = Duration::ZERO;
    const STOP: Press = Press::Action(Action::Stop);

    #[rstest]
    fn a_result_leads_to_the_list_only_once_it_was_there_to_be_read(
        #[values(Press::Enter, Press::Dismiss)] press: Press,
    ) {
        let early: &'static [_] = Box::leak(Box::new([(AT_ONCE, press), (AT_ONCE, STOP)]));
        assert_eq!(
            went_on(early, Drawing::Works),
            (Ok(Some(Exit::NoDevice)), false)
        );
        let read: &'static [_] = Box::leak(Box::new([(READ, press), (READ, STOP)]));
        assert_eq!(
            went_on(read, Drawing::Works),
            (Ok(Some(Exit::NoDevice)), true)
        );
    }

    #[rstest]
    #[case::over_the_result(Drawing::FailsOverTheResult)]
    #[case::over_the_list(Drawing::FailsOverTheList)]
    fn what_cant_be_shown_after_a_send_changes_nothing_about_how_it_went(#[case] drawing: Drawing) {
        assert_eq!(
            went_on(&[(READ, Press::Enter)], drawing).0,
            Ok(Some(Exit::NoDevice))
        );
    }

    #[test]
    fn keys_that_cant_be_read_any_more_end_the_list_with_what_went_before() {
        let gone: &[(Duration, Press)] = const { &[(READ, Press::Enter), (READ, Press::Gone)] };
        assert_eq!(went_on(gone, Drawing::Works).0, Ok(Some(Exit::NoDevice)));
    }

    #[test]
    fn the_worst_send_gives_the_exit_code_and_leaving_the_list_none() {
        use calibre_files_core::StartSendError;
        use calibre_files_frontend::Ending;

        use super::worse;

        let quit = Output::Ended(Ending::Stopped { books: 0 });
        let nothing_sent = Output::SendOver(Ending::Refused(StartSendError::NoBooks));
        let stopped = Output::Ended(Ending::Stopped { books: 1 });
        let exit = |outputs: &[&Output]| {
            outputs
                .iter()
                .fold(None, |worst, output| worse(worst, output))
        };
        assert_eq!(exit(&[]), None);
        assert_eq!(exit(&[&quit]), Some(Exit::Stopped));
        assert_eq!(exit(&[&nothing_sent, &quit]), Some(Exit::Usage));
        assert_eq!(exit(&[&nothing_sent, &stopped]), Some(Exit::Stopped));
        assert_eq!(exit(&[&stopped, &nothing_sent]), Some(Exit::Stopped));
    }

    /// Starts the reader once the session listens.
    struct Asking {
        script: Option<ReaderScript>,
        asked: Sender<()>,
        reader: Option<std::thread::JoinHandle<Received>>,
    }

    impl Frontend for Asking {
        type Error = Stage;

        fn setup(&mut self) -> Result<(), Stage> {
            Ok(())
        }

        fn present(&mut self, outputs: &[Output], view: &View) -> Result<(), Stage> {
            if let Some(port) = view.listening.as_ref().map(|listening| listening.port)
                && let Some(script) = self.script.take()
            {
                self.reader = Some(std::thread::spawn(move || {
                    async_io::block_on(async {
                        let link = Async::<TcpStream>::connect((Ipv4Addr::LOCALHOST, port))
                            .await
                            .unwrap();
                        session(link, &script).await.unwrap()
                    })
                }));
            }
            if outputs
                .iter()
                .any(|output| matches!(output, Output::Ask(_)))
            {
                self.asked.try_send(()).unwrap();
            }
            Ok(())
        }

        fn teardown(&mut self) -> Result<(), Stage> {
            Ok(())
        }
    }

    /// How a send of one book ends, and how many books reached the reader.
    fn pressed(
        presses: &'static [(Duration, Press)],
        admission: Admission,
        script: ReaderScript,
    ) -> (Exit, usize) {
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Hobbit - Tolkien.txt");
        std::fs::write(&book, b"A small book.\n").unwrap();
        let (asked, once_asked) = async_channel::bounded(1);
        let mut frontend = Asking {
            script: Some(script),
            asked,
            reader: None,
        };
        let exit = run_with(
            &Core::new(),
            Box::new([BookFile(book.to_str().unwrap().into())]),
            SendOptions {
                port: 0,
                connect_timeout: Milliseconds(10_000),
                admission,
                sources: SourcePolicy::default(),
                discovery: Discovery::Off,
                replace: Replace::Ask {
                    timeout: Milliseconds(10_000),
                },
                after: AfterSend::End,
            },
            &Afterwards {
                presses,
                moment: once_asked,
            },
            &mut frontend,
            after(Timer::FirewallHint),
        );
        let received = frontend.reader.unwrap().join().unwrap();
        (exit.unwrap(), received.books.len())
    }

    fn another_version() -> ReaderScript {
        use calibre_files_test_support::Listed;

        ReaderScript {
            listed: Box::new([Listed {
                uuid: "00000000-0000-0000-0000-000000000001".into(),
                lpath: "Hobbit - Tolkien.txt".into(),
            }]),
            ..ReaderScript::default()
        }
    }

    fn unread_list() -> ReaderScript {
        use calibre_files_test_support::ListFault;

        ReaderScript {
            list_fault: Some(ListFault::OpensWithError),
            ..another_version()
        }
    }

    const YES: Press = Press::Action(Action::Answer(Answer::Yes));
    const NO: Press = Press::Action(Action::Answer(Answer::No));
    /// With time to spare, as a press may be sent before the one ahead of it is handled.
    const READ: Duration = Duration::from_millis(1_500);
    const HELD_YES: (Duration, Press) = (Duration::from_millis(200), YES);
    const HELD_PAST_THE_FIRST_SECOND: &[(Duration, Press)] = &[
        HELD_YES,
        HELD_YES,
        HELD_YES,
        HELD_YES,
        HELD_YES,
        HELD_YES,
        HELD_YES,
        (READ, NO),
    ];

    #[rstest]
    #[case::a_yes(&[(AT_ONCE, YES), (READ, NO)], (Exit::Partial, 0))]
    #[case::a_no(&[(AT_ONCE, NO), (READ, YES)], (Exit::Success, 1))]
    #[case::a_dismissal(&[(AT_ONCE, Press::Dismiss), (READ, YES)], (Exit::Success, 1))]
    #[case::only_a_dismissal_afterwards(&[(READ, Press::Dismiss)], (Exit::Partial, 0))]
    #[case::a_held_key(HELD_PAST_THE_FIRST_SECOND, (Exit::Partial, 0))]
    #[case::but_a_stop_counts(&[(AT_ONCE, STOP)], (Exit::Stopped, 0))]
    fn a_question_about_the_readers_books_takes_no_answer_before_it_can_be_read(
        #[case] presses: &'static [(Duration, Press)],
        #[case] ends: (Exit, usize),
        #[values(another_version(), unread_list())] script: ReaderScript,
    ) {
        assert_eq!(pressed(presses, Admission::Open, script), ends);
    }

    #[test]
    fn the_confirmation_takes_an_answer_at_once() {
        let admission = Admission::Confirm {
            timeout: Milliseconds(10_000),
        };
        assert_eq!(
            pressed(&[(AT_ONCE, YES)], admission, ReaderScript::default()),
            (Exit::Success, 1)
        );
    }
}
