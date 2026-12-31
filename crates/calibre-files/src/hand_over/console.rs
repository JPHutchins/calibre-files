// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::io;
use std::path::Path;
use std::process::Command;

/// # Errors
///
/// When it can't be started.
pub fn open_a_window() -> io::Result<()> {
    use std::env::{consts::EXE_SUFFIX, current_exe};

    use crate::cli::RIGHT_CLICKED;

    in_a_terminal(&current_exe()?.with_file_name(format!("calibre-files{EXE_SUFFIX}")))
        .arg(RIGHT_CLICKED)
        .spawn()
        .map(drop)
}

/// Windows opens the user's default terminal for a new console.
#[cfg(windows)]
fn in_a_terminal(program: &Path) -> Command {
    use std::os::windows::process::CommandExt;

    const CREATE_NEW_CONSOLE: u32 = 0x10;

    let mut command = Command::new(program);
    command.creation_flags(CREATE_NEW_CONSOLE);
    command
}

#[cfg(not(windows))]
fn in_a_terminal(program: &Path) -> Command {
    let mut command = Command::new("xdg-terminal-exec");
    command.arg(program);
    command
}
