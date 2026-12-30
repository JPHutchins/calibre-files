// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod books;
mod dialog;
mod hangup;
pub mod keys;
mod notices;
pub mod pick;
pub mod screen;
pub mod terminal;
mod wrap;

use core::time::Duration;
use std::io;
use std::time::Instant;

use calibre_files_core::{Core, Event, EventKind};
use calibre_files_frontend::{Frontend, Notice, Output, Place, Timer, View};
use ratatui::Frame;

use crate::cli::Format;
use crate::console::sink::Sink;
use crate::console::{Line, Moment, Renderer, Settings, Verbosity};
use crate::exit::Exit;
use crate::send::Plan;
use crate::send::run::{Failed, after, run_with};
use keys::Keys;
use pick::{Picked, pick};
use screen::{Palette, Scene};
use terminal::{Device, Held, Tty};

/// How long a step that only reports progress waits after a draw. The thread that draws also
/// sends the book, and progress comes with every chunk of it.
const SPACING: Duration = Duration::from_millis(50);

pub fn run(plan: Plan, start: Option<Place>, palette: Palette, sink: &impl Sink) -> Exit {
    use crate::folders;

    let Plan { books, options, .. } = plan;
    let keys = Keys::default();
    let mut tui = Tui::new(Tty::default(), palette, sink);
    let failed = |failed, so| {
        let (why, exit) = failure(&failed, so);
        sink.err(&why);
        exit
    };
    match start.map_or(Ok(Picked::Books(books)), |start| {
        pick(&mut tui, || keys.struck(), start, folders::read)
    }) {
        Ok(Picked::Books(books)) => run_with(
            &Core::new(),
            books,
            options,
            &keys,
            &mut tui,
            after(Timer::FirewallHint),
        )
        .unwrap_or_else(|error| failed(error, "the send was stopped")),
        Ok(Picked::Nothing) => Exit::Stopped,
        Err(error) => failed(error, "nothing was sent"),
    }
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
    open: bool,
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
            open: false,
            sink,
        }
    }

    /// # Errors
    ///
    /// When the terminal can't be written to.
    pub fn show<T: Default>(
        &mut self,
        paint: impl FnOnce(&mut Frame<'_>, Palette) -> T,
    ) -> io::Result<T> {
        let palette = self.palette;
        let mut painted = T::default();
        self.device
            .draw(|frame| painted = paint(frame, palette))
            .map(|()| painted)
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

    /// A screen shown before the send may have done it already.
    fn setup(&mut self) -> io::Result<()> {
        if !self.open {
            self.held = Held::new();
            terminal::hold_panics(&self.held);
            terminal::open(&mut self.device).inspect_err(|_| self.print_held())?;
            self.open = true;
        }
        Ok(())
    }

    fn present(&mut self, outputs: &[Output], view: &View) -> io::Result<()> {
        let told: Vec<Notice> = outputs.iter().filter_map(told).collect();
        self.closing.hear(&told);
        self.notices.extend(told);
        if due(outputs, self.drawn, Instant::now()) {
            let scene = Scene {
                view,
                notices: &self.notices,
                palette: self.palette,
            };
            self.device.draw(|frame| screen::draw(frame, &scene))?;
            self.drawn = Some(Instant::now());
        }
        Ok(())
    }

    /// What must outlast the screen is printed once it is closed.
    fn teardown(&mut self) -> io::Result<()> {
        let closed = terminal::close(&mut self.device);
        self.open = false;
        for line in core::mem::take(&mut self.closing).lines {
            line.write(self.sink);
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
