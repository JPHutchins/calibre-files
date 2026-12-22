// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Which frontend shows a send.

use core::fmt;

use clap::ValueEnum;

use crate::cli::Format;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Ui {
    Tui,
    Console,
}

/// What this process was started in. `term` and `ci` are the environment's, and `None` when empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surroundings<'a> {
    pub terminals: Terminals,
    pub term: Option<&'a str>,
    pub ci: Option<&'a str>,
}

/// Whether stdin and stdout are both terminals the TUI could take over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminals {
    Both,
    /// Both are, but of no known size, so nothing can be drawn until one is set.
    Unsized,
    /// Both are, but the system suspends this process if it changes their settings.
    InBackground,
    NotBoth,
}

/// Why the TUI that was asked for can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unusable {
    NoTerminal,
    InBackground,
    Json,
}

/// The TUI where a person is at a terminal, and the console everywhere else, unless `asked`.
///
/// # Errors
///
/// When the TUI was asked for and there's no terminal it can take over, or nobody to read it.
pub fn choose(
    asked: Option<Ui>,
    format: Format,
    around: &Surroundings<'_>,
) -> Result<Ui, Unusable> {
    match (asked, format, around.terminals) {
        (Some(Ui::Tui), Format::Json, _) => Err(Unusable::Json),
        (Some(Ui::Tui), Format::Human, Terminals::NotBoth) => Err(Unusable::NoTerminal),
        (Some(Ui::Tui), Format::Human, Terminals::InBackground) => Err(Unusable::InBackground),
        (Some(Ui::Tui), Format::Human, Terminals::Both | Terminals::Unsized) => Ok(Ui::Tui),
        (None, Format::Human, Terminals::Both)
            if around.term != Some("dumb") && around.ci.is_none() =>
        {
            Ok(Ui::Tui)
        }
        (Some(Ui::Console) | None, _, _) => Ok(Ui::Console),
    }
}

impl Terminals {
    #[must_use]
    pub fn of_this_process() -> Self {
        use ratatui::crossterm::terminal::size;

        if !both() {
            Self::NotBoth
        } else if in_background() {
            Self::InBackground
        } else if size().is_ok_and(|(columns, rows)| columns > 0 && rows > 0) {
            Self::Both
        } else {
            Self::Unsized
        }
    }
}

#[cfg(not(windows))]
fn both() -> bool {
    use std::io::{IsTerminal, stdin, stdout};

    stdin().is_terminal() && stdout().is_terminal()
}

/// Only a real console will do: `IsTerminal` also takes the pipes of an MSYS terminal, such as Git
/// Bash's, for one.
#[cfg(windows)]
fn both() -> bool {
    use crossterm_winapi::{ConsoleMode, Handle, HandleType};

    [HandleType::InputHandle, HandleType::OutputHandle]
        .into_iter()
        .all(|handle| {
            Handle::new(handle)
                .and_then(|handle| ConsoleMode::from(handle).mode())
                .is_ok()
        })
}

/// Not where the terminal can't say which process group is in its foreground.
#[cfg(unix)]
fn in_background() -> bool {
    use rustix::process::getpgrp;
    use rustix::termios::tcgetpgrp;

    tcgetpgrp(std::io::stdin()).is_ok_and(|foreground| foreground != getpgrp())
}

#[cfg(not(unix))]
fn in_background() -> bool {
    false
}

impl fmt::Display for Unusable {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoTerminal => "--ui tui needs a terminal for both its input and its output",
            Self::InBackground => "--ui tui needs to run in the terminal's foreground",
            Self::Json => "--ui tui can't print --format json",
        })
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{Surroundings, Terminals, Ui, Unusable, choose};
    use crate::cli::Format;

    const AT_A_TERMINAL: Surroundings<'_> = Surroundings {
        terminals: Terminals::Both,
        term: Some("xterm-256color"),
        ci: None,
    };
    const PIPED: Surroundings<'_> = Surroundings {
        terminals: Terminals::NotBoth,
        ..AT_A_TERMINAL
    };
    const UNSIZED: Surroundings<'_> = Surroundings {
        terminals: Terminals::Unsized,
        ..AT_A_TERMINAL
    };
    const IN_BACKGROUND: Surroundings<'_> = Surroundings {
        terminals: Terminals::InBackground,
        ..AT_A_TERMINAL
    };
    const DUMB: Surroundings<'_> = Surroundings {
        term: Some("dumb"),
        ..AT_A_TERMINAL
    };
    const NO_TERM: Surroundings<'_> = Surroundings {
        term: None,
        ..AT_A_TERMINAL
    };
    const CI: Surroundings<'_> = Surroundings {
        ci: Some("true"),
        ..AT_A_TERMINAL
    };

    #[rstest]
    #[case::at_a_terminal(None, Format::Human, AT_A_TERMINAL, Ok(Ui::Tui))]
    #[case::windows_sets_no_term(None, Format::Human, NO_TERM, Ok(Ui::Tui))]
    #[case::piped(None, Format::Human, PIPED, Ok(Ui::Console))]
    #[case::without_a_size(None, Format::Human, UNSIZED, Ok(Ui::Console))]
    #[case::in_the_background(None, Format::Human, IN_BACKGROUND, Ok(Ui::Console))]
    #[case::dumb(None, Format::Human, DUMB, Ok(Ui::Console))]
    #[case::ci(None, Format::Human, CI, Ok(Ui::Console))]
    #[case::json(None, Format::Json, AT_A_TERMINAL, Ok(Ui::Console))]
    #[case::console_asked(Some(Ui::Console), Format::Human, AT_A_TERMINAL, Ok(Ui::Console))]
    #[case::console_asked_json(Some(Ui::Console), Format::Json, PIPED, Ok(Ui::Console))]
    #[case::console_asked_in_the_background(
        Some(Ui::Console),
        Format::Human,
        IN_BACKGROUND,
        Ok(Ui::Console)
    )]
    #[case::tui_asked_when_dumb(Some(Ui::Tui), Format::Human, DUMB, Ok(Ui::Tui))]
    #[case::tui_asked_in_ci(Some(Ui::Tui), Format::Human, CI, Ok(Ui::Tui))]
    #[case::tui_asked_piped(Some(Ui::Tui), Format::Human, PIPED, Err(Unusable::NoTerminal))]
    #[case::tui_asked_without_a_size(Some(Ui::Tui), Format::Human, UNSIZED, Ok(Ui::Tui))]
    #[case::tui_asked_in_the_background(
        Some(Ui::Tui),
        Format::Human,
        IN_BACKGROUND,
        Err(Unusable::InBackground)
    )]
    #[case::tui_asked_json(Some(Ui::Tui), Format::Json, AT_A_TERMINAL, Err(Unusable::Json))]
    #[case::tui_asked_json_piped(Some(Ui::Tui), Format::Json, PIPED, Err(Unusable::Json))]
    fn the_tui_is_for_a_person_at_a_terminal(
        #[case] asked: Option<Ui>,
        #[case] format: Format,
        #[case] around: Surroundings<'_>,
        #[case] chosen: Result<Ui, Unusable>,
    ) {
        assert_eq!(choose(asked, format, &around), chosen);
    }
}
