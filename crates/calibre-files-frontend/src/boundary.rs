// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::fmt;
use core::net::Ipv4Addr;

use calibre_files_core::{
    AddBooks, AddBooksError, AnswerReplacement, BookFile, Cancel, ConfirmDevice, DeviceText, Event,
    InvalidInputs, ListFault, MarkBooks, Milliseconds, SendChosen, SendChosenError, SessionReport,
    StartSendError,
};
use serde::{Deserialize, Serialize};

use crate::notice::Notice;
use crate::pick::{PickInput, Place};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Input {
    /// Every book passed `ValidateInputs`; until then none is sent.
    Checked,
    Pick(PickInput),
    Event(Event),
    Action(Action),
    Due(Timer),
    Unstarted(Unstarted),
    /// Books from outside, in the order to send them and as the list would show them. Answered with
    /// [`Output::HandedOver`], and until then no others are taken.
    Handed(Box<[BookFile]>),
    /// The error of [`CoreRequest::Add`].
    NotAdded(AddBooksError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// Once stops gracefully; again stops at once.
    Stop,
    /// From the result of a send to the list of books.
    Back,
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
    NotTaken(SendChosenError),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Output {
    /// Every core event, ahead of what it causes; only stops asked for before the session was
    /// known, and books checked by then, come first.
    Observed(Event),
    Notice(Notice),
    Ask(Question),
    Request(CoreRequest),
    Start(Timer),
    /// A folder, answered with [`PickInput::Read`].
    Read(Place),
    /// With `ValidateInputs`.
    Check(Box<[BookFile]>),
    Begin(Begin),
    /// As [`Output::Ended`], but its result leads back to the list of books.
    SendOver(Ending),
    HandedOver(HandOver),
    /// Nothing follows the batch that holds it.
    Ended(Ending),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HandOver {
    /// They are sent next, or joined a send that no reader has connected to.
    Taken,
    /// A reader has connected to the send that is on, they are too many for it, they couldn't be
    /// looked up, or the run is ending.
    Refused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Begin {
    /// With `Listen`. Its error isn't an input: `SessionEnded` says it too, except `SessionBusy`.
    Listening,
    /// With `StartSend`.
    Sending(Box<[BookFile]>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreRequest {
    Confirm(ConfirmDevice),
    Replace(AnswerReplacement),
    /// Its error is an input, [`Unstarted::NotTaken`].
    Send(SendChosen),
    /// The core tells of its success with `BooksAdded`; its error is an input, [`Input::NotAdded`].
    Add(AddBooks),
    Mark(MarkBooks),
    Cancel(Cancel),
    /// The core takes a second `Cancel` as stop at once.
    Abort(Cancel),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ending {
    Report(SessionReport),
    Refused(StartSendError),
    Invalid(InvalidInputs),
    /// Before a session had the books, or before any were chosen.
    Stopped {
        books: usize,
    },
}

/// ```
/// # use calibre_files_core::{BookFile, DeviceText, ListFault};
/// # use calibre_files_frontend::Question;
/// # use calibre_files_protocol::PeerText;
/// let send = |books| {
///     let device = DeviceText::from(&PeerText::from("Kobo Libra"));
///     Question::Send { books, device, from: "192.0.2.42".parse().unwrap() }.to_string()
/// };
/// assert_eq!(send(Some(2)), "Send 2 book(s) to \"Kobo Libra\" at 192.0.2.42?");
/// assert_eq!(send(None), "Send to \"Kobo Libra\" at 192.0.2.42?");
/// let replace = |names: &[&str]| {
///     let books = names.iter().map(|name| BookFile(format!("/b/{name}").into())).collect();
///     Question::Replace { books }.to_string()
/// };
/// assert_eq!(
///     replace(&["Dune.epub"]),
///     "The reader has a different version of 1 book(s): Dune.epub. Replace them?"
/// );
/// assert_eq!(
///     replace(&["A.epub", "B.epub", "C.epub"]),
///     "The reader has a different version of 3 book(s): A.epub, B.epub, C.epub. Replace them?"
/// );
/// assert_eq!(
///     replace(&["A.epub", "B.epub", "C.epub", "D.epub", "E.epub"]),
///     "The reader has a different version of 5 book(s): A.epub, B.epub, C.epub and 2 more. \
///      Replace them?"
/// );
/// let anyway = |fault| Question::SendAnyway { fault }.to_string();
/// let because = |fault: &str| {
///     format!(
///         "The reader's list of books was {fault}, so calibre-files can't tell which ones it would \
///          replace. Send anyway?"
///     )
/// };
/// assert_eq!(anyway(ListFault::TooLong), because("too long"));
/// assert_eq!(anyway(ListFault::Broken), because("broken"));
/// assert_eq!(anyway(ListFault::Late), because("late"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Question {
    Send {
        /// `None` while they are being chosen.
        books: Option<usize>,
        device: DeviceText,
        from: Ipv4Addr,
    },
    /// The books that the reader has in another version, by its own list.
    Replace {
        books: Box<[BookFile]>,
    },
    SendAnyway {
        fault: ListFault,
    },
}

impl Question {
    pub(crate) const MOST_NAMED: usize = 3;
}

impl fmt::Display for Question {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use crate::notice::file_name;

        match self {
            Self::Send {
                books,
                device,
                from,
            } => write!(
                formatter,
                "Send {books}to \"{device}\" at {from}?",
                books = books.map_or_else(String::new, |books| format!("{books} book(s) ")),
                device = device.as_str()
            ),
            Self::Replace { books } => write!(
                formatter,
                "The reader has a different version of {count} book(s): {named}{more}. Replace \
                 them?",
                count = books.len(),
                named = books
                    .iter()
                    .take(Self::MOST_NAMED)
                    .map(file_name)
                    .collect::<Vec<_>>()
                    .join(", "),
                more = match books.len().saturating_sub(Self::MOST_NAMED) {
                    0 => String::new(),
                    unnamed => format!(" and {unnamed} more"),
                }
            ),
            Self::SendAnyway { fault } => write!(
                formatter,
                "The reader's list of books was {fault}, so calibre-files can't tell which ones \
                 it would replace. Send anyway?",
                fault = match fault {
                    ListFault::TooLong => "too long",
                    ListFault::Broken => "broken",
                    ListFault::Late => "late",
                }
            ),
        }
    }
}
