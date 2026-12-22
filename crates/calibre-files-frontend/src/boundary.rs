// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::fmt;
use core::net::Ipv4Addr;

use calibre_files_core::{
    Cancel, ConfirmDevice, DeviceText, Event, InvalidInputs, Milliseconds, SessionReport,
    StartSendError,
};
use serde::{Deserialize, Serialize};

use crate::notice::Notice;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Input {
    /// Every book passed `ValidateInputs`; until then no session starts.
    Checked,
    Event(Event),
    Action(Action),
    Due(Timer),
    Unstarted(Unstarted),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// Once stops gracefully; again stops at once.
    Stop,
    Answer(Answer),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Answer {
    Yes,
    No,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Timer {
    /// Due once listening has gone on this long; the hint shows if no reader was heard by then.
    FirewallHint,
}

impl Timer {
    /// ```
    /// # use calibre_files_core::Milliseconds;
    /// # use calibre_files_frontend::Timer;
    /// assert_eq!(Timer::FirewallHint.after(), Milliseconds(30_000));
    /// ```
    #[must_use]
    pub const fn after(self) -> Milliseconds {
        match self {
            Self::FirewallHint => Milliseconds(30_000),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unstarted {
    Refused(StartSendError),
    Invalid(InvalidInputs),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Output {
    /// Every core event, ahead of what it causes; only stops asked for before the session was
    /// known come first.
    Observed(Event),
    Notice(Notice),
    Ask(Question),
    Request(CoreRequest),
    Start(Timer),
    /// Nothing follows the batch that holds it.
    Ended(Ending),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreRequest {
    Confirm(ConfirmDevice),
    Cancel(Cancel),
    /// The core takes a second `Cancel` as stop at once.
    Abort(Cancel),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ending {
    Report(SessionReport),
    Refused(StartSendError),
    Invalid(InvalidInputs),
    /// Before there was a session.
    Stopped {
        books: usize,
    },
}

/// ```
/// # use calibre_files_core::DeviceText;
/// # use calibre_files_frontend::Question;
/// # use calibre_files_protocol::PeerText;
/// let question = Question {
///     books: 2,
///     device: DeviceText::from(&PeerText::from("Kobo Libra")),
///     from: "192.168.1.42".parse().unwrap(),
/// };
/// assert_eq!(question.to_string(), "Send 2 book(s) to \"Kobo Libra\" at 192.168.1.42?");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub books: usize,
    pub device: DeviceText,
    pub from: Ipv4Addr,
}

impl fmt::Display for Question {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "Send {books} book(s) to \"{device}\" at {from}?",
            books = self.books,
            device = self.device.as_str(),
            from = self.from
        )
    }
}
