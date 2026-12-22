// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! On Unix, crossterm never returns from reading a terminal that is gone, so the thread that reads
//! the keys can't tell.

#[cfg(unix)]
use std::os::fd::AsFd;

/// Never resolves where a hang-up can't be told.
#[cfg(unix)]
pub(super) async fn hung_up() {
    use core::time::Duration;

    use async_io::Timer;
    use futures_lite::{StreamExt, future};

    const EVERY: Duration = Duration::from_millis(100);

    match read_by_crossterm() {
        Ok(terminal) => {
            Timer::interval(EVERY).find(|_| gone(&terminal)).await;
            tracing::error!("the terminal hung up");
        }
        Err(error) => {
            tracing::warn!(%error, "a terminal that hangs up won't be noticed");
            future::pending::<()>().await;
        }
    }
}

#[cfg(not(unix))]
pub(super) fn hung_up() -> impl Future<Output = ()> {
    core::future::pending()
}

#[cfg(unix)]
fn read_by_crossterm() -> std::io::Result<std::os::fd::OwnedFd> {
    use std::fs::File;
    use std::io::{IsTerminal, stdin};

    if stdin().is_terminal() {
        stdin().as_fd().try_clone_to_owned()
    } else {
        File::open("/dev/tty").map(Into::into)
    }
}

#[cfg(unix)]
fn gone(terminal: &impl AsFd) -> bool {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    let mut watched = [PollFd::new(terminal, PollFlags::IN | PollFlags::HUP)];
    poll(&mut watched, Some(&Timespec::default())).is_ok()
        && watched
            .iter()
            .any(|terminal| terminal.revents().contains(PollFlags::HUP))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::gone;

    #[test]
    fn a_terminal_is_gone_once_it_hung_up_whatever_was_typed() {
        use std::io::Write;

        use pty_process::blocking::open;

        let (typist, terminal) = open().unwrap();
        assert!(!gone(&terminal));
        (&typist).write_all(b"y\n").unwrap();
        assert!(!gone(&terminal));
        drop(typist);
        assert!(gone(&terminal));
    }

    #[test]
    fn what_cant_hang_up_is_never_gone() {
        assert!(!gone(&std::fs::File::open("/dev/null").unwrap()));
    }
}
