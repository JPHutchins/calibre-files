// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A planned send on the core: one thread runs the executor, and everything the session needs
//! to hear (events, Ctrl+C, the answer, the hint's timer) arrives on one channel to the console.

use core::time::Duration;
use std::io::{self, Write};

use async_channel::Sender;
use async_executor::LocalExecutor;
use async_signal::{Signal, Signals};
use calibre_files_core::{
    Cancel, ConfirmDevice, Core, Event, Hooks, Observer, SessionReport, StartSend, StartSendError,
    ValidateInputs,
};
use futures_lite::{Stream, StreamExt, future, stream};

use super::Plan;
use super::confirm::Asker;
use crate::console::{self, Console, Effect, Input, Moment, hint};
use crate::exit::Exit;

/// Where the console's lines go.
pub trait Sink {
    fn out(&self, line: &str);
    fn err(&self, line: &str);
    /// The question, left open on its line for the answer.
    fn ask(&self, question: &str);
}

/// This process's stdout and stderr. A closed stdout isn't worth failing the send over. The
/// question goes to stderr, beside the warnings, so it reaches the terminal when stdout doesn't.
pub struct Std;

impl Sink for Std {
    fn out(&self, line: &str) {
        drop(writeln!(io::stdout().lock(), "{line}"));
    }

    fn err(&self, line: &str) {
        drop(writeln!(io::stderr().lock(), "calibre-files: {line}"));
    }

    fn ask(&self, question: &str) {
        let mut stderr = io::stderr().lock();
        drop(write!(stderr, "{question}").and_then(|()| stderr.flush()));
    }
}

/// Validate the books, then send them, on a fresh core; the exit status says how it ended.
pub fn run(plan: Plan, asker: &impl Asker, sink: &impl Sink) -> Exit {
    run_with(&Core::new(), plan, asker, sink, hint::AFTER)
}

/// [`run`] on a core with hooks, and the firewall hint after `hint_after`, as tests drive it.
pub fn run_with<H: Hooks>(
    core: &Core<H>,
    plan: Plan,
    asker: &impl Asker,
    sink: &impl Sink,
    hint_after: Duration,
) -> Exit {
    let interrupts = Signals::new([Signal::Int])
        .inspect_err(|error| tracing::warn!(%error, "Ctrl+C can't be caught; it will end the process at once"))
        .ok();
    let observer = core.observe();
    let executor = LocalExecutor::new();
    async_io::block_on(executor.run(async {
        let validated = core
            .request(ValidateInputs {
                books: plan.books.clone(),
            })
            .await;
        if let Err(invalid) = validated {
            for effect in console::invalid(plan.settings, &invalid, &Moment::now()) {
                print(&effect, sink);
            }
            Exit::Usage
        } else {
            let session = Session {
                executor: &executor,
                core,
                asker,
                sink,
                hint_after,
            };
            Exit::of_send(&session.send(plan, &observer, interrupts.as_ref()).await)
        }
    }))
}

/// How the session ended, which ends the console's fold.
type Finished = Result<SessionReport, StartSendError>;

struct Session<'a, 'executor, H, A, S> {
    executor: &'a LocalExecutor<'executor>,
    core: &'executor Core<H>,
    asker: &'executor A,
    sink: &'a S,
    hint_after: Duration,
}

impl<'executor, H: Hooks, A: Asker, S: Sink> Session<'_, 'executor, H, A, S> {
    async fn send(
        &self,
        plan: Plan,
        observer: &'executor Observer<Event>,
        interrupts: Option<&'executor Signals>,
    ) -> Result<SessionReport, StartSendError> {
        let (inputs, received) = async_channel::unbounded::<Input>();
        self.forward(
            stream::unfold(observer, |observer| async move {
                observer
                    .next()
                    .await
                    .map(|event| (Input::Event(event), observer))
            }),
            &inputs,
        );
        if let Some(signals) = interrupts {
            self.forward(signals.map(|_| Input::Interrupt), &inputs);
        }
        let core = self.core;
        let start = StartSend {
            books: plan.books.clone(),
            options: plan.options,
        };
        let refusals = inputs.clone();
        self.executor
            .spawn(async move {
                if let Err(error) = core.request(start).await {
                    drop(refusals.send(Input::NotStarted(error)).await);
                }
            })
            .detach();
        let console = Console::new(plan.settings, plan.books);
        match core::pin::pin!(received.map(Ok))
            .try_fold(console, |console, input| {
                let (console, effects) = console.step(input, &Moment::now());
                effects
                    .into_iter()
                    .try_for_each(|effect| self.perform(effect, &inputs))
                    .map(|()| console)
            })
            .await
        {
            Err(finished) => *finished,
            Ok(_) => future::pending().await,
        }
    }

    /// Spawn a task that passes on everything `stream` yields.
    fn forward(&self, stream: impl Stream<Item = Input> + 'executor, inputs: &Sender<Input>) {
        let inputs = inputs.clone();
        self.executor
            .spawn(async move {
                stream.for_each(|input| drop(inputs.try_send(input))).await;
            })
            .detach();
    }

    /// Carry out one effect; the finish ends the session with its result.
    fn perform(&self, effect: Effect, inputs: &Sender<Input>) -> Result<(), Box<Finished>> {
        match effect {
            Effect::Finish(result) => return Err(Box::new(result)),
            Effect::Out(_) | Effect::Err(_) => print(&effect, self.sink),
            Effect::Ask(question) => {
                self.sink.ask(&question);
                let asker = self.asker;
                let answers = inputs.clone();
                self.executor
                    .spawn(async move {
                        drop(answers.send(Input::Answered(asker.answer().await)).await);
                    })
                    .detach();
            }
            Effect::StartHintTimer => {
                use async_io::Timer;

                let due = inputs.clone();
                let after = self.hint_after;
                self.executor
                    .spawn(async move {
                        Timer::after(after).await;
                        drop(due.send(Input::HintDue).await);
                    })
                    .detach();
            }
            Effect::Cancel(session) => drop(self.core.request(Cancel { session })),
            Effect::Confirm { session, accept } => {
                drop(self.core.request(ConfirmDevice { session, accept }));
            }
        }
        Ok(())
    }
}

fn print(effect: &Effect, sink: &impl Sink) {
    match effect {
        Effect::Out(line) => sink.out(line),
        Effect::Err(line) => sink.err(line),
        Effect::Ask(_)
        | Effect::StartHintTimer
        | Effect::Cancel(_)
        | Effect::Confirm { .. }
        | Effect::Finish(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;
    use core::net::Ipv4Addr;
    use std::net::TcpStream;
    use std::sync::mpsc;

    use async_io::Async;
    use calibre_files_core::{
        Admission, BookFile, Core, Discovery, Milliseconds, SendOptions, SourcePolicy,
    };
    use calibre_files_frontend::Answer;
    use calibre_files_test_support::{ReaderScript, Received, session};

    use core::time::Duration;

    use super::{Plan, Sink, run_with};
    use crate::cli::Format;
    use crate::console::hint;
    use crate::console::{Settings, Verbosity};
    use crate::exit::Exit;
    use crate::send::confirm::Asker;

    /// The user's answer, given at once.
    struct Scripted(Answer);

    impl Asker for Scripted {
        fn answer(&self) -> impl Future<Output = Answer> {
            core::future::ready(self.0)
        }
    }

    /// Every line, in order, with the port passed on as soon as it is printed.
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

    /// One book sent to a scripted reader that connects once the send listens, with `answer` to
    /// the confirmation.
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
        let exit = run_with(
            &Core::new(),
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
            &Scripted(answer),
            &sink,
            hint::AFTER,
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
        let exit = run_with(
            &Core::new(),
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
            &Scripted(Answer::No),
            &sink,
            hint::AFTER,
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

    /// Nobody connects within a 1 s connect timeout; the firewall hint is due after `hint_after`.
    fn unheard(hint_after: Duration) -> (Exit, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("Hobbit - Tolkien.txt");
        std::fs::write(&book, b"A small book.\n").unwrap();
        let (unused, _) = mpsc::channel();
        let sink = Recording {
            lines: RefCell::default(),
            port: unused,
        };
        let exit = run_with(
            &Core::new(),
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
            &Scripted(Answer::No),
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
}
