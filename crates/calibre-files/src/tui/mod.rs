// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod books;
mod dialog;
mod hangup;
pub mod keys;
mod notices;
mod pick;
pub mod screen;
pub mod terminal;
mod wrap;

use core::cell::Cell;
use core::time::Duration;
use std::io;
use std::rc::Rc;
use std::time::Instant;

use calibre_files_core::{Core, Event, EventKind};
use calibre_files_frontend::{Frontend, Notice, Output, Place, Timer, View};

use crate::cli::Format;
use crate::console::sink::Sink;
use crate::console::{Line, Moment, Renderer, Settings, Verbosity};
use crate::exit::Exit;
use crate::send::Plan;
use crate::send::run::{Failed, after};
use keys::Keys;
use screen::{Palette, Scene};
use terminal::{Device, Held, Tty};

/// How long a step that only reports progress waits after a draw. The thread that draws also
/// sends the book, and progress comes with every chunk of it.
const SPACING: Duration = Duration::from_millis(50);

pub fn run(plan: Plan, start: Option<Place>, palette: Palette, sink: &impl Sink) -> Exit {
    use crate::folders;
    use crate::send::run::{choose_with, run_with};

    let Plan { books, options, .. } = plan;
    let mut tui = Tui::new(Tty::default(), palette, sink);
    let keys = Keys::new(Rc::clone(&tui.room));
    let (core, hint_after) = (Core::new(), after(Timer::FirewallHint));
    let ended = match start {
        None => run_with(&core, books, options, &keys, &mut tui, hint_after).map(Some),
        Some(start) => choose_with(
            &core,
            (start, folders::read),
            options,
            &keys,
            &mut tui,
            hint_after,
        ),
    };
    exit(ended, tui.choosing, sink)
}

fn exit(ended: Result<Option<Exit>, Failed<io::Error>>, choosing: bool, sink: &impl Sink) -> Exit {
    let failed = match ended {
        Ok(Some(exit)) => return exit,
        Ok(None) => Failed::Showing(io::Error::other("the keys can't be read any more")),
        Err(failed) => failed,
    };
    let (why, exit) = failure(
        &failed,
        if choosing {
            "nothing was sent"
        } else {
            "the send was stopped"
        },
    );
    sink.err(&why);
    exit
}

fn failure(failed: &Failed<io::Error>, so: &str) -> (String, Exit) {
    match failed {
        Failed::Starting(error) => (
            format!("the TUI couldn't start ({error}); --ui console needs no screen"),
            Exit::Usage,
        ),
        Failed::Showing(error) => (format!("the TUI failed ({error}), so {so}"), Exit::Aborted),
    }
}

pub struct Tui<'sink, D, S> {
    device: D,
    palette: Palette,
    notices: Vec<Notice>,
    drawn: Option<Instant>,
    closing: Closing,
    held: Held,
    choosing: bool,
    room: Rc<Cell<usize>>,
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
            choosing: false,
            room: Rc::default(),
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

    const STAYS_OPEN: bool = true;

    fn setup(&mut self) -> io::Result<()> {
        self.held = Held::new();
        terminal::hold_panics(&self.held);
        terminal::open(&mut self.device).inspect_err(|_| self.print_held())
    }

    fn present(&mut self, outputs: &[Output], view: &View) -> io::Result<()> {
        let told: Vec<Notice> = outputs.iter().filter_map(told).collect();
        self.choosing = view.choosing.is_some();
        self.closing.hear(&told);
        self.notices.extend(told);
        if due(outputs, self.drawn, Instant::now()) {
            let scene = Scene {
                view,
                notices: &self.notices,
                palette: self.palette,
            };
            self.device.draw(|frame| match &view.choosing {
                Some(choosing) => self
                    .room
                    .set(pick::draw(frame, view, choosing, self.palette)),
                None => screen::draw(frame, &scene),
            })?;
            self.drawn = Some(Instant::now());
        }
        Ok(())
    }

    /// What must outlast the screen is printed once it is closed. Without a send, that is nothing.
    fn teardown(&mut self) -> io::Result<()> {
        let closed = terminal::close(&mut self.device);
        let Closing { lines, .. } = core::mem::take(&mut self.closing);
        if !self.choosing {
            for line in lines {
                line.write(self.sink);
            }
        }
        self.print_held();
        closed.inspect_err(|error| self.sink.err(&terminal::stuck(error)))
    }
}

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
    /// Advice for a session that is still going isn't worth keeping, nor what a question was about.
    fn hear(&mut self, told: &[Notice]) {
        let lasting: Vec<Output> = told
            .iter()
            .filter(|notice| {
                !matches!(
                    notice,
                    Notice::Stopping
                        | Notice::FirewallHint { .. }
                        | Notice::DifferentVersion { .. }
                )
            })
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

/// The books show the progress.
fn told(output: &Output) -> Option<Notice> {
    match output {
        Output::Notice(Notice::Progress { .. })
        | Output::Observed(_)
        | Output::Ask(_)
        | Output::Request(_)
        | Output::Start(_)
        | Output::Read(_)
        | Output::Check(_)
        | Output::Begin(_)
        | Output::SendOver(_)
        | Output::Ended(_) => None,
        Output::Notice(notice) => Some(notice.clone()),
    }
}

/// Nothing at all is a request to draw again.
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

#[cfg(test)]
mod tests;
