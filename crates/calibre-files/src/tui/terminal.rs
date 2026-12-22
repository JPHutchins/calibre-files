// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Taking the terminal over, and giving it back however the run ends.

use std::io::{self, Stdout, Write};
use std::panic::{self, PanicHookInfo};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{LeaveAlternateScreen, disable_raw_mode};

use super::screen::{Scene, draw};

/// What is changed about the terminal, in order; it is put back in the reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    RawMode,
    AlternateScreen,
    /// Changes nothing: keys that can't be read must be found out before anything listens.
    Keys,
}

impl Step {
    pub const ALL: [Self; 3] = [Self::RawMode, Self::AlternateScreen, Self::Keys];
}

pub trait Device {
    /// # Errors
    ///
    /// When the terminal refuses.
    fn enter(&mut self, step: Step) -> io::Result<()>;

    /// # Errors
    ///
    /// When the terminal refuses.
    fn leave(&mut self, step: Step) -> io::Result<()>;

    /// # Errors
    ///
    /// When the terminal can't be written to.
    fn draw(&mut self, scene: &Scene<'_>) -> io::Result<()>;
}

/// Every step, or, when one fails, none.
pub(super) fn open(device: &mut impl Device) -> io::Result<()> {
    Step::ALL.iter().enumerate().try_for_each(|(done, step)| {
        device.enter(*step).map_err(|error| {
            tracing::error!(%error, ?step, "the terminal can't be taken over");
            match undo(device, Step::ALL.iter().take(done)) {
                Ok(()) => error,
                Err(left) => {
                    tracing::error!(error = %left, "nor can it be put back");
                    io::Error::other(format!("{error}; {stuck}", stuck = stuck(&left)))
                }
            }
        })
    })
}

/// Try to put everything back, whatever fails; the error is the first.
pub(super) fn close(device: &mut impl Device) -> io::Result<()> {
    undo(device, Step::ALL.iter())
}

/// What to tell the user when the terminal wasn't put back.
pub(super) fn stuck(error: &io::Error) -> String {
    format!("the terminal couldn't be put back as it was ({error}): if it misbehaves, run reset")
}

fn undo<'a>(
    device: &mut impl Device,
    steps: impl DoubleEndedIterator<Item = &'a Step>,
) -> io::Result<()> {
    steps
        .rev()
        .map(|step| device.leave(*step))
        .fold(Ok(()), Result::and)
}

/// This process's terminal.
#[derive(Default)]
pub struct Tty {
    screen: Option<Terminal<CrosstermBackend<Stdout>>>,
}

impl Device for Tty {
    fn enter(&mut self, step: Step) -> io::Result<()> {
        use ratatui::crossterm::event;
        use ratatui::crossterm::terminal::{EnterAlternateScreen, enable_raw_mode};

        match step {
            Step::RawMode => enable_raw_mode(),
            Step::AlternateScreen => {
                let screen = Terminal::new(CrosstermBackend::new(io::stdout()))?;
                execute!(io::stdout(), EnterAlternateScreen)?;
                self.screen = Some(screen);
                Ok(())
            }
            Step::Keys => event::poll(core::time::Duration::ZERO).map(drop),
        }
    }

    fn leave(&mut self, step: Step) -> io::Result<()> {
        match step {
            Step::RawMode => disable_raw_mode(),
            Step::AlternateScreen => {
                // Dropped with its cursor hidden, it would print, and so could panic.
                if let Some(mut screen) = self.screen.take()
                    && screen.show_cursor().is_err()
                {
                    core::mem::forget(screen);
                }
                leave_screen()
            }
            Step::Keys => Ok(()),
        }
    }

    fn draw(&mut self, scene: &Scene<'_>) -> io::Result<()> {
        self.screen.as_mut().map_or(Ok(()), |screen| {
            screen.draw(|frame| draw(frame, scene)).map(drop)
        })
    }
}

fn leave_screen() -> io::Result<()> {
    use ratatui::crossterm::cursor::Show;

    execute!(io::stdout(), Show, LeaveAlternateScreen)
}

/// What other threads' panics had to say, held while the screen would swallow it.
#[derive(Clone)]
pub(super) struct Held(Arc<Mutex<Holding>>);

enum Holding {
    Yes(Vec<String>),
    /// The terminal has been given back.
    No,
}

impl Held {
    pub(super) fn new() -> Self {
        Self(Arc::new(Mutex::new(Holding::Yes(Vec::new()))))
    }

    /// Whether `said` is held; it isn't once the terminal is back.
    pub(super) fn hold(&self, said: String) -> bool {
        match &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            Holding::Yes(held) => {
                held.push(said);
                true
            }
            Holding::No => false,
        }
    }

    /// Everything held, and nothing is from now on; `None` if that was so already.
    pub(super) fn release(&self) -> Option<Vec<String>> {
        match core::mem::replace(
            &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner),
            Holding::No,
        ) {
            Holding::Yes(held) => Some(held),
            Holding::No => None,
        }
    }
}

/// Until `held` is released, a panic on this thread gives the terminal back before it is reported,
/// and one on any other thread, which the session may survive, is held.
pub(super) fn hold_panics(held: &Held) {
    let drawing = thread::current().id();
    let held = held.clone();
    let report = panic::take_hook();
    panic::set_hook(Box::new(move |panicked| {
        if thread::current().id() == drawing {
            if let Some(others) = held.release() {
                drop(leave_screen());
                drop(disable_raw_mode());
                for said in others {
                    drop(writeln!(io::stderr().lock(), "{said}"));
                }
            }
            report(panicked);
        } else {
            let said = said(panicked);
            tracing::error!(panic = said, "another thread panicked");
            if !held.hold(said) {
                report(panicked);
            }
        }
    }));
}

fn said(panicked: &PanicHookInfo<'_>) -> String {
    format!(
        "thread '{name}' {panicked}",
        name = thread::current().name().unwrap_or("<unnamed>")
    )
}

#[cfg(test)]
mod tests {
    use std::io;

    use rstest::rstest;

    use super::{Device, Held, Step, close, open};
    use crate::tui::screen::Scene;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Did {
        Enter(Step),
        Leave(Step),
    }

    /// A terminal that refuses `refused`, and records everything asked of it.
    struct Refusing {
        refused: &'static [Did],
        asked: Vec<Did>,
    }

    impl Refusing {
        fn new(refused: &'static [Did]) -> Self {
            Self {
                refused,
                asked: Vec::new(),
            }
        }

        fn ask(&mut self, did: Did) -> io::Result<()> {
            self.asked.push(did);
            if self.refused.contains(&did) {
                Err(io::Error::other(format!("{did:?}")))
            } else {
                Ok(())
            }
        }
    }

    impl Device for Refusing {
        fn enter(&mut self, step: Step) -> io::Result<()> {
            self.ask(Did::Enter(step))
        }

        fn leave(&mut self, step: Step) -> io::Result<()> {
            self.ask(Did::Leave(step))
        }

        fn draw(&mut self, _: &Scene<'_>) -> io::Result<()> {
            Ok(())
        }
    }

    #[rstest]
    #[case::at_raw_mode(&[Did::Enter(Step::RawMode)], &[Did::Enter(Step::RawMode)])]
    #[case::at_the_screen(
        &[Did::Enter(Step::AlternateScreen)],
        &[
            Did::Enter(Step::RawMode),
            Did::Enter(Step::AlternateScreen),
            Did::Leave(Step::RawMode),
        ]
    )]
    #[case::at_the_keys(
        &[Did::Enter(Step::Keys)],
        &[
            Did::Enter(Step::RawMode),
            Did::Enter(Step::AlternateScreen),
            Did::Enter(Step::Keys),
            Did::Leave(Step::AlternateScreen),
            Did::Leave(Step::RawMode),
        ]
    )]
    fn a_step_that_fails_undoes_the_ones_before_it(
        #[case] refused: &'static [Did],
        #[case] asked: &[Did],
    ) {
        let mut device = Refusing::new(refused);
        assert!(open(&mut device).is_err());
        assert_eq!(device.asked, asked);
    }

    #[test]
    fn a_terminal_that_cant_be_undone_says_so_with_why_it_couldnt_start() {
        let mut device = Refusing::new(&[Did::Enter(Step::Keys), Did::Leave(Step::RawMode)]);
        assert_eq!(
            open(&mut device).unwrap_err().to_string(),
            "Enter(Keys); the terminal couldn't be put back as it was (Leave(RawMode)): if it \
             misbehaves, run reset"
        );
    }

    #[test]
    fn a_panic_is_held_until_the_terminal_is_back_and_no_longer() {
        let held = Held::new();
        assert!(held.hold("early".to_owned()));
        assert_eq!(held.release(), Some(vec!["early".to_owned()]));
        assert!(!held.hold("late".to_owned()));
        assert_eq!(held.release(), None);
    }

    #[test]
    fn closing_tries_everything_and_reports_the_first_failure() {
        let mut device =
            Refusing::new(&[Did::Leave(Step::AlternateScreen), Did::Leave(Step::RawMode)]);
        assert_eq!(
            close(&mut device).unwrap_err().to_string(),
            "Leave(AlternateScreen)"
        );
        assert_eq!(
            device.asked,
            [
                Did::Leave(Step::Keys),
                Did::Leave(Step::AlternateScreen),
                Did::Leave(Step::RawMode),
            ]
        );
    }
}
