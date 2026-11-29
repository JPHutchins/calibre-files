// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Asking the user whether to send to the reader that connected.

use core::future::Future;
use core::net::Ipv4Addr;
use std::io::{self, BufRead};
use std::thread;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
}

impl Answer {
    /// `y` or `yes` in any case; anything else, an empty line or no line at all is No.
    ///
    /// ```
    /// # use calibre_files::send::confirm::Answer;
    /// assert_eq!(Answer::from_line(Some("y\n")), Answer::Yes);
    /// assert_eq!(Answer::from_line(Some("  YeS ")), Answer::Yes);
    /// assert_eq!(Answer::from_line(Some("yep")), Answer::No);
    /// assert_eq!(Answer::from_line(Some("\n")), Answer::No);
    /// assert_eq!(Answer::from_line(None), Answer::No);
    /// ```
    #[must_use]
    pub fn from_line(line: Option<&str>) -> Self {
        line.map(str::trim)
            .filter(|typed| typed.eq_ignore_ascii_case("y") || typed.eq_ignore_ascii_case("yes"))
            .map_or(Self::No, |_| Self::Yes)
    }
}

/// ```
/// # use calibre_files::send::confirm::question;
/// assert_eq!(
///     question(2, "Kobo Libra", "192.168.1.42".parse().unwrap()),
///     "Send 2 book(s) to \"Kobo Libra\" at 192.168.1.42? [y/N] "
/// );
/// ```
#[must_use]
pub fn question(books: usize, device: &str, from: Ipv4Addr) -> String {
    format!("Send {books} book(s) to \"{device}\" at {from}? [y/N] ")
}

/// Where the answer comes from: the terminal for the shipped binary, a script in tests.
pub trait Asker {
    fn answer(&self) -> impl Future<Output = Answer>;
}

/// One line from stdin, read on a thread of its own that exists only while the question is open.
/// A cancel drops the future and abandons the thread, still blocked in the read, to end with the
/// process: the read can't be interrupted, and the session mustn't wait for it.
pub struct Stdin;

impl Asker for Stdin {
    async fn answer(&self) -> Answer {
        let (sender, receiver) = async_channel::bounded(1);
        drop(
            thread::Builder::new()
                .name("stdin-prompt".to_owned())
                .spawn(move || {
                    let line = io::stdin().lock().lines().next().and_then(Result::ok);
                    sender
                        .send_blocking(Answer::from_line(line.as_deref()))
                        .ok();
                }),
        );
        receiver.recv().await.unwrap_or(Answer::No)
    }
}
