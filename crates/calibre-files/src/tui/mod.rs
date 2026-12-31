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
use calibre_files_frontend::{Frontend, Notice, Output, Timer, View};

use crate::cli::Format;
use crate::console::sink::Sink;
use crate::console::{Line, Moment, Renderer, Settings, Verbosity};
use crate::exit::Exit;
use crate::hand_over::Door;
use crate::send::run::{Failed, after};
use crate::send::{Plan, Start};
use keys::Keys;
use screen::{Palette, Scene};
use terminal::{Device, Held, Tty};

/// How long a step that only reports progress waits after a draw. The thread that draws also
/// sends the book, and progress comes with every chunk of it.
const SPACING: Duration = Duration::from_millis(50);

/// `None` when it couldn't start, after saying why.
pub fn run(
    plan: Plan,
    start: Start,
    door: Option<Door>,
    palette: Palette,
    sink: &impl Sink,
) -> Option<Exit> {
    use calibre_files_core::{AfterSend, SendOptions};
    use calibre_files_frontend::Model;

    use crate::folders;
    use crate::send::run::run_from;

    let Plan { books, options, .. } = plan;
    let mut tui = Tui::new(Tty::default(), palette, sink);
    let ended = run_from(
        &Core::new(),
        match start {
            Start::Folder(place) => Model::choosing(place),
            Start::Books(named) => Model::going_on(books, named),
        },
        SendOptions {
            after: AfterSend::GoOn,
            ..options
        },
        folders::read,
        &Keys::new(Rc::clone(&tui.room), door),
        &mut tui,
        after(Timer::FirewallHint),
    );
    exit(ended, tui.choosing, sink)
}

fn exit(
    ended: Result<Option<Exit>, Failed<io::Error>>,
    choosing: bool,
    sink: &impl Sink,
) -> Option<Exit> {
    let failed = match ended {
        Ok(Some(exit)) => return Some(exit),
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

fn failure(failed: &Failed<io::Error>, so: &str) -> (String, Option<Exit>) {
    match failed {
        Failed::Starting(error) => (
            format!("the TUI couldn't start ({error}); --ui console needs no screen"),
            None,
        ),
        Failed::Showing(error) => (
            format!("the TUI failed ({error}), so {so}"),
            Some(Exit::Aborted),
        ),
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

    /// How many of the outputs still belong to the send before, when the next one came without the
    /// list between them.
    fn of_the_send_before(&self, outputs: &[Output], view: &View) -> Option<usize> {
        use calibre_files_frontend::Run;

        matches!((&view.choosing, view.run), (None, Run::Underway))
            .then(|| {
                outputs
                    .iter()
                    .rposition(|output| matches!(output, Output::SendOver(_)))
                    .or_else(|| {
                        (!self.choosing && self.closing.of_the_ended.is_some()).then_some(0)
                    })
            })
            .flatten()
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
        self.held = Held::new();
        terminal::hold_panics(&self.held);
        terminal::open(&mut self.device).inspect_err(|_| self.print_held())
    }

    fn present(&mut self, outputs: &[Output], view: &View) -> io::Result<()> {
        use calibre_files_frontend::HandOver;

        let told: Vec<Notice> = outputs.iter().filter_map(told).collect();
        let choosing = view.choosing.is_some();
        let before = self.of_the_send_before(outputs, view);
        if (choosing && !self.choosing) || before.is_some() {
            self.notices.clear();
        }
        self.choosing = choosing;
        self.closing.hear(&told, view);
        self.notices.extend(
            outputs
                .iter()
                .skip(before.unwrap_or(0))
                .filter_map(self::told),
        );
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
        if outputs.contains(&Output::HandedOver(HandOver::Taken)) {
            self.device.ring()?;
        }
        Ok(())
    }

    /// What must outlast the screen is printed once it is closed: what was told of each send.
    fn teardown(&mut self) -> io::Result<()> {
        let closed = terminal::close(&mut self.device);
        for line in core::mem::take(&mut self.closing).of_the_sends() {
            line.write(self.sink);
        }
        self.print_held();
        closed.inspect_err(|error| self.sink.err(&terminal::stuck(error)))
    }
}

struct Closing {
    renderer: Renderer,
    lines: Vec<Line>,
    /// How many of the lines were there when the last send ended; `None` during one.
    of_the_ended: Option<usize>,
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
            of_the_ended: Some(0),
        }
    }
}

impl Closing {
    /// Advice for a session that is still going isn't worth keeping, nor what a question was about.
    fn hear(&mut self, told: &[Notice], view: &View) {
        use calibre_files_frontend::Run;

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
        self.of_the_ended = match (&view.choosing, view.run) {
            (None, Run::Underway) => None,
            (None, Run::Ended) => self.of_the_ended.or(Some(self.lines.len())),
            (Some(_), _) | (None, Run::Stopped) => self.of_the_ended,
        };
    }

    fn of_the_sends(self) -> impl Iterator<Item = Line> {
        let kept = self.of_the_ended.unwrap_or(self.lines.len());
        self.lines.into_iter().take(kept)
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
        | Output::HandedOver(_)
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
