// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::io;

/// A key pressed before a question is on the screen can't have been meant for it.
pub(super) fn discard() {
    match discarded() {
        Ok(()) => tracing::debug!("threw away what was typed before the question"),
        Err(error) => tracing::warn!(%error, "what was typed before the question may answer it"),
    }
}

#[cfg(unix)]
fn discarded() -> io::Result<()> {
    use rustix::termios::{QueueSelector, tcflush};

    Ok(tcflush(io::stdin(), QueueSelector::IFlush)?)
}

#[cfg(windows)]
fn discarded() -> io::Result<()> {
    use crossterm_winapi::{Console, Handle, HandleType};

    Console::from(Handle::new(HandleType::InputHandle)?)
        .read_console_input()
        .map(drop)
}
