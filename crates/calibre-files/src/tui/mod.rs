// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The TUI: the session drawn whole on the terminal, from the view and the notices so far.

mod books;
mod dialog;
pub mod keys;
mod notices;
pub mod screen;
pub mod terminal;
mod wrap;

use core::time::Duration;
use std::io;
use std::time::Instant;

use calibre_files_core::{BookFile, Core, Event, EventKind, InputProblem};
use calibre_files_frontend::{Frontend, Notice, Numbered, Output, Timer, View, file_name};

use crate::cli::Format;
use crate::console::sink::Sink;
use crate::console::{Line, Moment, Renderer, Settings, Verbosity};
use crate::exit::Exit;
use crate::send::Plan;
use crate::send::run::{Failed, after, run_with};
use keys::Keys;
use screen::{Palette, Scene};
use terminal::{Device, Held, Tty};

/// How long a step that only reports progress waits after a draw. The thread that draws also
/// sends the book, and progress comes with every chunk of it.
const SPACING: Duration = Duration::from_millis(50);

/// Send what `plan` says on a fresh core and this process's terminal.
pub fn run(plan: Plan, palette: Palette, sink: &impl Sink) -> Exit {
    let Plan { books, options, .. } = plan;
    run_with(
        &Core::new(),
        books,
        options,
        &Keys,
        &mut Tui::new(Tty::default(), palette, sink),
        after(Timer::FirewallHint),
    )
    .unwrap_or_else(|failed| {
        let (why, exit) = failure(&failed);
        sink.err(&why);
        exit
    })
}

fn failure(failed: &Failed<io::Error>) -> (String, Exit) {
    match failed {
        Failed::Starting(error) => (
            format!("the TUI couldn't start ({error}); --ui console needs no screen"),
            Exit::Usage,
        ),
        Failed::Showing(error) => (
            format!("the TUI failed ({error}), so the send was stopped"),
            Exit::Aborted,
        ),
    }
}

/// The TUI on `device`, and on `sink` once the terminal is given back.
pub struct Tui<'sink, D, S> {
    device: D,
    palette: Palette,
    notices: Vec<Notice>,
    drawn: Option<Instant>,
    closing: Closing,
    held: Held,
    sink: &'sink S,
}

impl<'sink, D: Device, S: Sink> Tui<'sink, D, S> {
    #[must_use]
    pub fn new(device: D, palette: Palette, sink: &'sink S) -> Self {
        Self {
            device,
            palette,
            notices: Vec::new(),
            drawn: None,
            closing: Closing::default(),
            held: Held::new(),
            sink,
        }
    }

    fn print_held(&self) {
        for said in self.held.release().into_iter().flatten() {
            self.sink.err(&said);
        }
    }
}

impl<D: Device, S: Sink> Frontend for Tui<'_, D, S> {
    type Error = io::Error;

    fn setup(&mut self) -> io::Result<()> {
        terminal::hold_panics(&self.held);
        terminal::open(&mut self.device).inspect_err(|_| self.print_held())
    }

    fn present(&mut self, outputs: &[Output], view: &View) -> io::Result<()> {
        let told: Vec<Notice> = outputs.iter().filter_map(told).collect();
        self.closing.hear(&told);
        self.notices.extend(told);
        if due(outputs, self.drawn, Instant::now()) {
            self.device.draw(&Scene {
                view,
                notices: &self.notices,
                palette: self.palette,
            })?;
            self.drawn = Some(Instant::now());
        }
        Ok(())
    }

    /// Then print what must outlast the screen.
    fn teardown(&mut self) -> io::Result<()> {
        let closed = terminal::close(&mut self.device);
        for line in &self.closing.lines {
            match line {
                Line::Out(line) => self.sink.out(line),
                Line::Err(line) => self.sink.err(line),
                Line::Ask(question) => self.sink.ask(question),
            }
        }
        self.print_held();
        closed.inspect_err(|error| self.sink.err(&terminal::stuck(error)))
    }
}

/// What the quiet console prints of the notices: errors, the summary and the warnings.
struct Closing {
    renderer: Renderer,
    lines: Vec<Line>,
}

impl Default for Closing {
    fn default() -> Self {
        Self {
            renderer: Renderer::new(Settings {
                format: Format::Human,
                verbosity: Verbosity::Quiet,
                timestamps: false,
            }),
            lines: Vec::new(),
        }
    }
}

impl Closing {
    /// Advice for a session that is still going isn't worth keeping.
    fn hear(&mut self, told: &[Notice]) {
        let lasting: Vec<Output> = told
            .iter()
            .filter(|notice| !matches!(notice, Notice::Stopping | Notice::FirewallHint { .. }))
            .cloned()
            .map(Output::Notice)
            .collect();
        if !lasting.is_empty() {
            let (renderer, lines) = self.renderer.render(&lasting, &Moment::now());
            self.renderer = renderer;
            self.lines.extend(lines);
        }
    }
}

/// The notice in `output`, safe to show, unless it is progress, which the books show.
fn told(output: &Output) -> Option<Notice> {
    match output {
        Output::Notice(Notice::Progress { .. })
        | Output::Observed(_)
        | Output::Ask(_)
        | Output::Request(_)
        | Output::Start(_)
        | Output::Ended(_) => None,
        Output::Notice(notice) => Some(cleaned(notice.clone())),
    }
}

/// Whether what `outputs` changed must be drawn now; nothing at all is a request to draw again.
fn due(outputs: &[Output], drawn: Option<Instant>, now: Instant) -> bool {
    let only_progress = !outputs.is_empty()
        && outputs.iter().all(|output| {
            matches!(
                output,
                Output::Notice(Notice::Progress { .. })
                    | Output::Observed(Event {
                        kind: EventKind::Progress { .. },
                        ..
                    })
            )
        });
    !only_progress || drawn.is_none_or(|drawn| now.saturating_duration_since(drawn) >= SPACING)
}

/// `notice` with the names in it made safe. The names are cleaned before they are in a sentence,
/// so that one ending in an unfinished escape sequence can't swallow the rest of it.
fn cleaned(notice: Notice) -> Notice {
    let named = |file: &BookFile| BookFile(clean(file_name(file)).into());
    let numbered = |book: Numbered| Numbered {
        file: book.file.as_ref().map(named),
        ..book
    };
    match notice {
        Notice::Sending { book, length } => Notice::Sending {
            book: numbered(book),
            length,
        },
        Notice::Progress { book, sent, length } => Notice::Progress {
            book: numbered(book),
            sent,
            length,
        },
        Notice::Finished { book, outcome } => Notice::Finished {
            book: numbered(book),
            outcome,
        },
        Notice::PartialBook { file } => Notice::PartialBook { file: named(&file) },
        Notice::Problem(InputProblem { book, kind }) => Notice::Problem(InputProblem {
            book: BookFile(clean(&book.0).into()),
            kind,
        }),
        Notice::Listening { .. }
        | Notice::Discovery { .. }
        | Notice::ReaderFound { .. }
        | Notice::ReaderIgnored { .. }
        | Notice::Connected { .. }
        | Notice::AttemptEnded { .. }
        | Notice::Stopping
        | Notice::FirewallHint { .. }
        | Notice::Ended(_)
        | Notice::Tally { .. }
        | Notice::StoppedRespondingAfterEvery
        | Notice::NotStarted(_) => notice,
    }
}

/// Text from outside, such as a file name, made safe to show.
fn clean(text: &str) -> String {
    calibre_files_protocol::sanitized(text).collect()
}

#[cfg(test)]
mod tests;
