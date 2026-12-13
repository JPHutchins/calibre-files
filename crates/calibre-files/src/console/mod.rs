// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The console: plain lines for what the session tells, with no terminal tricks. Every choice of
//! what to print is the [`Renderer`]'s, a fold over the model's outputs; the frontend only writes
//! its lines out.

pub mod human;
pub mod json;
pub mod progress;
pub mod sink;

use core::convert::Infallible;
use std::time::Instant;

use calibre_files_core::{AttemptFailure, BookIndex, BookOutcome, Event, Fate};
use calibre_files_frontend::{Frontend, Notice, Output, View};

use crate::cli::Format;
use crate::exit::Exit;
use progress::ProgressGate;
use sink::Sink;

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

/// When a step was presented: for spacing progress, and as printed by `--timestamps`.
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

/// The console on `sink`, reading the clock once for each step it presents.
pub struct Console<'sink, S> {
    renderer: Renderer,
    sink: &'sink S,
}

impl<'sink, S: Sink> Console<'sink, S> {
    #[must_use]
    pub fn new(settings: Settings, sink: &'sink S) -> Self {
        Self {
            renderer: Renderer::new(settings),
            sink,
        }
    }
}

/// A closed stdout isn't worth failing the send over, so presenting never fails.
impl<S: Sink> Frontend for Console<'_, S> {
    type Error = Infallible;

    fn setup(&mut self) -> Result<(), Infallible> {
        Ok(())
    }

    fn present(&mut self, outputs: &[Output], _: &View) -> Result<(), Infallible> {
        let (renderer, lines) = self.renderer.render(outputs, &Moment::now());
        self.renderer = renderer;
        for line in &lines {
            line.write(self.sink);
        }
        Ok(())
    }

    fn teardown(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Out(String),
    Err(String),
    Ask(String),
}

impl Line {
    fn write(&self, sink: &impl Sink) {
        match self {
            Self::Out(line) => sink.out(line),
            Self::Err(line) => sink.err(line),
            Self::Ask(question) => sink.ask(question),
        }
    }
}

/// How much a line matters, which decides whether it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    Milestone,
    Error,
    Summary,
    Progress {
        book: BookIndex,
        sent: u64,
        length: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Renderer {
    settings: Settings,
    gate: ProgressGate,
}

impl Renderer {
    #[must_use]
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            gate: ProgressGate::default(),
        }
    }

    /// The renderer after `outputs`, presented at `at`, and the lines they print, in order.
    #[must_use]
    pub fn render(self, outputs: &[Output], at: &Moment) -> (Self, Vec<Line>) {
        outputs
            .iter()
            .fold((self, Vec::new()), |(renderer, lines), output| {
                let (renderer, more) = renderer.rendered(output, at);
                (renderer, lines.into_iter().chain(more).collect())
            })
    }

    fn rendered(self, output: &Output, at: &Moment) -> (Self, Vec<Line>) {
        match (output, self.settings.format) {
            (Output::Observed(event), Format::Json) => self.observed(event, at),
            (Output::Notice(notice), format) => self.told(notice, format, at),
            (Output::Ask(question), _) => (self, vec![Line::Ask(human::asked(question))]),
            (Output::Ended(ending), Format::Json) => {
                let summary = json::summary(
                    Exit::of_ending(ending),
                    &json::Ending::from(ending),
                    self.stamp(at).as_deref(),
                );
                (self, vec![printed(summary)])
            }
            (Output::Observed(_) | Output::Ended(_), Format::Human)
            | (Output::Request(_) | Output::Start(_), _) => (self, Vec::new()),
        }
    }

    fn observed(self, event: &Event, at: &Moment) -> (Self, Vec<Line>) {
        let (renderer, shown) = self.admits(json::weight(&event.kind), at);
        let line = shown.then(|| printed(json::event(event, renderer.stamp(at).as_deref())));
        (renderer, line.into_iter().collect())
    }

    fn told(self, notice: &Notice, format: Format, at: &Moment) -> (Self, Vec<Line>) {
        match (channel(notice), format) {
            (Channel::Warned, _) | (Channel::Unstarted, Format::Human) => {
                (self, vec![Line::Err(notice.to_string())])
            }
            (Channel::Told(weight), Format::Human) => {
                let (renderer, shown) = self.admits(weight, at);
                let line = shown.then(|| Line::Out(renderer.stamped(&notice.to_string(), at)));
                (renderer, line.into_iter().collect())
            }
            (Channel::Unstarted | Channel::Told(_), Format::Json) => (self, Vec::new()),
        }
    }

    /// Whether a line of `weight` is shown; progress also passes through the gate.
    fn admits(self, weight: Weight, at: &Moment) -> (Self, bool) {
        match (self.settings.verbosity, weight) {
            (_, Weight::Error | Weight::Summary)
            | (Verbosity::Milestones | Verbosity::Progress, Weight::Milestone) => (self, true),
            (Verbosity::Progress, Weight::Progress { book, sent, length }) => {
                let (gate, due) = self.gate.admit(book, sent, length, at.instant);
                (Self { gate, ..self }, due)
            }
            (Verbosity::Quiet, Weight::Milestone | Weight::Progress { .. })
            | (Verbosity::Milestones, Weight::Progress { .. }) => (self, false),
        }
    }

    fn stamp(&self, at: &Moment) -> Option<String> {
        self.settings.timestamps.then(|| at.stamp.to_string())
    }

    fn stamped(&self, line: &str, at: &Moment) -> String {
        self.stamp(at)
            .map_or_else(|| line.to_owned(), |stamp| format!("{stamp} {line}"))
    }
}

/// Where a notice goes, and in which formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Channel {
    /// Stdout in human mode, as its weight allows.
    Told(Weight),
    /// Stderr in human mode; JSON says it in the summary instead.
    Unstarted,
    /// Stderr in every format.
    Warned,
}

#[must_use]
fn channel(notice: &Notice) -> Channel {
    match notice {
        Notice::Listening { .. }
        | Notice::Discovery { .. }
        | Notice::ReaderFound { .. }
        | Notice::ReaderIgnored { .. }
        | Notice::Connected { .. }
        | Notice::AttemptEnded {
            reason: AttemptFailure::ReaderLeft,
            ..
        }
        | Notice::Sending { .. }
        | Notice::Finished {
            outcome: BookOutcome::Sent(Fate::Delivered | Fate::NotSent),
            ..
        } => Channel::Told(Weight::Milestone),
        Notice::AttemptEnded {
            reason: AttemptFailure::Handshake(_),
            ..
        }
        | Notice::Finished { .. } => Channel::Told(Weight::Error),
        Notice::Progress { book, sent, length } => Channel::Told(Weight::Progress {
            book: book.index,
            sent: *sent,
            length: length.get(),
        }),
        Notice::Ended(_) | Notice::Tally { .. } => Channel::Told(Weight::Summary),
        Notice::NotStarted(_) | Notice::Problem(_) => Channel::Unstarted,
        Notice::Stopping
        | Notice::FirewallHint { .. }
        | Notice::StoppedRespondingAfterEvery
        | Notice::PartialBook { .. } => Channel::Warned,
    }
}

/// A JSON Line on stdout, or, should serde fail, why on stderr: never a silent empty line.
fn printed(line: Result<String, serde_json::Error>) -> Line {
    line.map_or_else(
        |error| Line::Err(format!("a line couldn't be printed as JSON: {error}")),
        Line::Out,
    )
}

#[cfg(test)]
mod tests;
