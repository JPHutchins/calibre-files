// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Asking the user whether to send to the reader that connected.

use core::future::Future;
use std::io::{self, BufRead};
use std::thread;

use calibre_files_frontend::{Action, Answer};
use futures_lite::{Stream, stream};

/// `y` or `yes` in any case; anything else, an empty line or no line at all is No.
///
/// ```
/// # use calibre_files::send::confirm::answer_from;
/// # use calibre_files_frontend::Answer;
/// assert_eq!(answer_from(Some("y\n")), Answer::Yes);
/// assert_eq!(answer_from(Some("  YeS ")), Answer::Yes);
/// assert_eq!(answer_from(Some("yep")), Answer::No);
/// assert_eq!(answer_from(Some("\n")), Answer::No);
/// assert_eq!(answer_from(None), Answer::No);
/// ```
#[must_use]
pub fn answer_from(line: Option<&str>) -> Answer {
    line.map(str::trim)
        .filter(|typed| typed.eq_ignore_ascii_case("y") || typed.eq_ignore_ascii_case("yes"))
        .map_or(Answer::No, |_| Answer::Yes)
}

/// What a person did, as it happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Action(Action),
    /// What is on the screen no longer fits it; nothing happened to the session.
    Redraw,
}

/// Where the answer comes from: the terminal for the shipped binary, a script in tests.
pub trait Asker {
    fn answer(&self) -> impl Future<Output = Answer>;

    /// None, unless this hears more than answers.
    fn presses(&self) -> impl Stream<Item = Press> {
        stream::empty()
    }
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
                    sender.send_blocking(answer_from(line.as_deref())).ok();
                }),
        );
        receiver.recv().await.unwrap_or(Answer::No)
    }
}
