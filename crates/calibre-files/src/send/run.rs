// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! One thread runs the executor, and everything the session needs to hear (events, Ctrl+C, the
//! answer, a key, a timer) arrives on one channel.

use core::fmt::Display;
use core::time::Duration;

use async_channel::Sender;
use async_executor::LocalExecutor;
use async_signal::{Signal, Signals};
use calibre_files_core::{
    BookFile, Core, Event, Hooks, Observer, SendOptions, StartSend, ValidateInputs, Validated,
};
use calibre_files_frontend::{
    Action, CoreRequest, Ending, Frontend, Input, Model, Output, Timer, Unstarted,
};
use futures_lite::{Stream, StreamExt, future, stream};

use super::Plan;
use super::confirm::{Asker, Press};
use crate::console::Console;
use crate::console::sink::Sink;
use crate::exit::Exit;

enum Heard {
    Input(Input),
    Redraw,
}

impl From<Press> for Heard {
    fn from(press: Press) -> Self {
        match press {
            Press::Action(action) => Self::Input(Input::Action(action)),
            Press::Redraw => Self::Redraw,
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
/// `present`. Once the session has ended, a frontend that fails changes nothing about how.
pub fn run_with<H: Hooks, F: Frontend<Error: Display>>(
    core: &Core<H>,
    books: Box<[BookFile]>,
    options: SendOptions,
    asker: &impl Asker,
    frontend: &mut F,
    hint_after: Duration,
) -> Result<Exit, Failed<F::Error>> {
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
    let unchecked = Model::new(books.clone());
    let ended = frontend
        .present(&[], unchecked.view())
        .inspect_err(|error| tracing::error!(%error, "the frontend failed; nothing listens"))
        .map_err(Failed::Starting)
        .and_then(|()| {
            async_io::block_on(executor.run(async {
                let session = Session {
                    executor: &executor,
                    core,
                    asker,
                    hint_after,
                };
                session
                    .send(
                        unchecked,
                        books,
                        options,
                        &observer,
                        interrupts.as_ref(),
                        frontend,
                    )
                    .await
            }))
            .map_err(Failed::Showing)
        });
    drop(
        frontend
            .teardown()
            .inspect_err(|error| tracing::error!(%error, "the frontend couldn't tear down")),
    );
    ended.map(|ending| Exit::of_ending(&ending))
}

pub(crate) fn after(timer: Timer) -> Duration {
    Duration::from_millis(timer.after().0)
}

enum Halt<E> {
    Ended(Box<Ending>),
    Failed(E),
}

struct Session<'a, 'executor, H, A> {
    executor: &'a LocalExecutor<'executor>,
    core: &'executor Core<H>,
    asker: &'executor A,
    hint_after: Duration,
}

impl<'executor, H: Hooks, A: Asker> Session<'_, 'executor, H, A> {
    async fn send<F: Frontend<Error: Display>>(
        &self,
        unchecked: Model,
        books: Box<[BookFile]>,
        options: SendOptions,
        observer: &'executor Observer<Event>,
        interrupts: Option<&'executor Signals>,
        frontend: &mut F,
    ) -> Result<Ending, F::Error> {
        let (inputs, received) = async_channel::unbounded::<Heard>();
        if let Some(signals) = interrupts {
            self.forward(
                signals.map(|_| Heard::from(Press::Action(Action::Stop))),
                &inputs,
            );
        }
        self.forward(self.asker.presses().map(Heard::from), &inputs);
        self.check(books.clone(), &inputs);
        match core::pin::pin!(received.map(Ok))
            .try_fold(unchecked, |model, heard| {
                let checked = matches!(heard, Heard::Input(Input::Checked));
                let (model, outputs) = match heard {
                    Heard::Input(input) => model.step(input),
                    Heard::Redraw => (model, Vec::new()),
                };
                let presented = frontend
                    .present(&outputs, model.view())
                    .inspect_err(|error| tracing::error!(%error, "the frontend failed"));
                for output in &outputs {
                    self.perform(output, &inputs);
                }
                let ending = outputs.into_iter().find_map(|output| match output {
                    Output::Ended(ending) => Some(ending),
                    Output::Observed(_)
                    | Output::Notice(_)
                    | Output::Ask(_)
                    | Output::Request(_)
                    | Output::Start(_) => None,
                });
                match (ending, presented) {
                    (Some(ending), _) => Err(Halt::Ended(Box::new(ending))),
                    (None, Err(error)) => Err(Halt::Failed(error)),
                    (None, Ok(())) => {
                        if checked {
                            self.start(books.clone(), options.clone(), observer, &inputs);
                        }
                        Ok(model)
                    }
                }
            })
            .await
        {
            Err(Halt::Ended(ending)) => {
                if let Ending::Stopped { books } = *ending {
                    tracing::info!(books, "stopped while the files were still checked");
                }
                Ok(*ending)
            }
            Err(Halt::Failed(error)) => Err(error),
            Ok(_) => future::pending().await,
        }
    }

    /// Beside the stops, which can't wait for a file that never opens.
    fn check(&self, books: Box<[BookFile]>, inputs: &Sender<Heard>) {
        let core = self.core;
        let checked = inputs.clone();
        self.executor
            .spawn(async move {
                let input = match core.request(ValidateInputs { books }).await {
                    Ok(Validated) => Input::Checked,
                    Err(invalid) => Input::Unstarted(Unstarted::Invalid(invalid)),
                };
                drop(checked.send(Heard::Input(input)).await);
            })
            .detach();
    }

    /// A refusal to start arrives as an input too.
    fn start(
        &self,
        books: Box<[BookFile]>,
        options: SendOptions,
        observer: &'executor Observer<Event>,
        inputs: &Sender<Heard>,
    ) {
        self.forward(
            stream::unfold(observer, |observer| async move {
                observer
                    .next()
                    .await
                    .map(|event| (Heard::Input(Input::Event(event)), observer))
            }),
            inputs,
        );
        let core = self.core;
        let refusals = inputs.clone();
        self.executor
            .spawn(async move {
                if let Err(error) = core.request(StartSend { books, options }).await {
                    drop(
                        refusals
                            .send(Heard::Input(Input::Unstarted(Unstarted::Refused(error))))
                            .await,
                    );
                }
            })
            .detach();
    }

    fn forward(&self, stream: impl Stream<Item = Heard> + 'executor, inputs: &Sender<Heard>) {
        let inputs = inputs.clone();
        self.executor
            .spawn(async move {
                stream.for_each(|input| drop(inputs.try_send(input))).await;
            })
            .detach();
    }

    fn perform(&self, output: &Output, inputs: &Sender<Heard>) {
        match output {
            Output::Request(CoreRequest::Confirm(confirm)) => drop(self.core.request(*confirm)),
            Output::Request(CoreRequest::Cancel(cancel) | CoreRequest::Abort(cancel)) => {
                drop(self.core.request(*cancel));
            }
            Output::Start(timer @ Timer::FirewallHint) => {
                let due = inputs.clone();
                let (timer, after) = (*timer, self.hint_after);
                self.executor
                    .spawn(async move {
                        async_io::Timer::after(after).await;
                        drop(due.send(Heard::Input(Input::Due(timer))).await);
                    })
                    .detach();
            }
            Output::Ask(_) => {
                let asker = self.asker;
                let answers = inputs.clone();
                self.executor
                    .spawn(async move {
                        let answer = asker.answer().await;
                        drop(
                            answers
                                .send(Heard::Input(Input::Action(Action::Answer(answer))))
                                .await,
                        );
                    })
                    .detach();
            }
            Output::Observed(_) | Output::Notice(_) | Output::Ended(_) => {}
        }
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
        Admission, BookFile, Core, Discovery, Event, EventKind, Milliseconds, SendOptions,
        SourcePolicy,
    };
    use calibre_files_frontend::{Action, Answer, Frontend, Output, Timer, View};
    use calibre_files_test_support::{ReaderScript, Received, session};

    use core::time::Duration;

    use futures_lite::{Stream, StreamExt, stream};
    use rstest::rstest;

    use super::{Failed, Plan, after, run_with};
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
        /// Presenting that it listens.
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

    /// Dropping the session may wait for a read, and nothing may keep the terminal from its owner.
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
}
