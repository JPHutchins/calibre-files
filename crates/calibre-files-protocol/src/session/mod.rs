// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod books;
mod choosing;
mod closing;
mod comparison;
mod handshake;
mod list;
mod machine;
mod phase;
mod question;
mod quiet;
mod transition;

use serde::{Deserialize, Serialize};

use crate::{
    BookLength, Challenge, DecodeError, DeviceText, Frame, FrameError, Opcode, OutgoingBook,
    ProtocolTrace,
};

pub use comparison::{Listed, Version};
pub use machine::Session;
pub(crate) use quiet::Quiet;

/// A monotonic instant, or a span, by the executor's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Millis(pub u64);

pub const REPLY_DEADLINE: Millis = Millis(10_000);
/// For the first reply after a book's last byte: the reader saves the book before it answers.
pub const BOOK_DEADLINE: Millis = Millis(120_000);
/// From a keepalive's reply to the next keepalive, while the user is asked.
pub const KEEPALIVE_INTERVAL: Millis = Millis(5_000);
pub const CONFIRMATION_TIMEOUT: Millis = Millis(120_000);
/// For reading the reader's whole list of books, and again for what is left of a given-up one once
/// the user says to send anyway; each message also has [`REPLY_DEADLINE`].
pub const LIST_DEADLINE: Millis = Millis(120_000);
pub const MAX_LISTED: u32 = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Without them, the session accepts the reader, reads its list and then waits for
    /// [`Input::Books`].
    pub books: Option<Books>,
    pub authentication: Authentication,
    pub confirmation: Confirmation,
    pub replacement: Replacement,
    pub after: AfterBooks,
}

/// ```
/// # use calibre_files_protocol::Books;
/// assert!(Books::new(Box::new([])).is_none());
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Books(Box<[OutgoingBook]>);

/// From 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BookIndex(pub u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Authentication {
    Open,
    Password {
        password: Password,
        challenge: Challenge,
    },
}

/// Never displayed, logged or serialized.
///
/// ```
/// use calibre_files_protocol::Password;
///
/// assert!(Password::new("oracle-password").is_some());
/// assert!(Password::new("").is_none());
/// assert!(Password::new("a\nb").is_none());
/// assert!(Password::new(&"p".repeat(Password::MAX_BYTES)).is_some());
/// assert!(Password::new(&"p".repeat(Password::MAX_BYTES + 1)).is_none());
/// assert_eq!(format!("{:?}", Password::new("secret").unwrap()), "Password(..)");
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Password(Box<str>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    Skip,
    Ask { timeout: Millis },
}

/// Of a book on the reader's own list, under the same name with other contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Replacement {
    /// Without a question, also when the reader's list can't be read.
    Always,
    /// Without an answer in time, as for `Never`.
    Ask { timeout: Millis },
    /// Such a book is left out, and so is every book when the reader's list can't be read.
    Never,
}

/// Also when none of the books was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterBooks {
    Eject,
    /// The reader stays, and the session waits for the next [`Input::Books`]. A cancel still ends it.
    GoOn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input<'bytes> {
    Received(&'bytes [u8]),
    /// The books of a session that has none, as it started without them or is through with the last.
    Books(&'bytes Books),
    /// The executor's clock reached a [`Output::Timer`] instant, or later.
    Tick,
    Confirm(Decision),
    /// Extends whichever question is open.
    ExtendConfirmation {
        by: Millis,
    },
    AnswerReplacement {
        question: ReplacementQuestion,
        decision: Decision,
    },
    /// The executor has written all of the book's bytes that [`Output::Stream`] asked for.
    BookStreamed,
    StreamFailed,
    PeerClosed,
    /// Stop gracefully: finish the book in flight, then close with an eject.
    Cancel,
    /// Stop now, without an eject: the book in flight may be partial.
    Abort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Decision {
    Accept,
    Decline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    Send(Frame),
    /// Write the book's raw bytes now, then report [`Input::BookStreamed`].
    Stream {
        book: BookIndex,
        length: BookLength,
    },
    /// Tick the session at this instant; replaces any earlier timer.
    Timer(Millis),
    Device(DeviceIdentity),
    AwaitingConfirmation {
        /// None while the books are chosen: the question stays open.
        until: Option<Millis>,
    },
    /// Without books to compare it with. [`Session::listed`] says what is on it.
    ListRead,
    /// Without books that this would leave out.
    ListUnread(ListFault),
    OnReader(OnReader),
    AwaitingReplacement {
        question: ReplacementQuestion,
        until: Millis,
    },
    ReplacementSettled(ReplacementAnswer),
    Outcome(BookOutcome),
    /// With [`AfterBooks::GoOn`], in place of the end. As in [`SessionEnd::outcomes`].
    BooksDone {
        outcomes: Box<[BookOutcome]>,
    },
    Trace(ProtocolTrace),
    End(SessionEnd),
}

/// An answer names its question, so that it can't settle another one of the same send.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReplacementQuestion {
    /// Every book in [`OnReader::different`].
    Replace,
    /// It isn't known which books that would replace.
    SendAnyway { fault: ListFault },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReplacementAnswer {
    Accepted,
    Declined,
    Unanswered,
}

/// As the device describes itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub name: DeviceText,
    pub app_version: DeviceText,
    pub device_version: DeviceText,
}

/// The books to be sent that the reader has, by what it was sent on this connection or else by its
/// own list, in order. A book of a format that it
/// doesn't accept isn't compared.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OnReader {
    pub same: Box<[BookIndex]>,
    pub different: Box<[BookIndex]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BookOutcome {
    pub book: BookIndex,
    pub fate: Fate,
}

/// When the session ended early, [`SessionEnd::reason`] says why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fate {
    Delivered,
    Refused {
        message: DeviceText,
    },
    SkippedUnacceptedExtension,
    LeftOut {
        why: LeftOut,
    },
    /// The reader may hold some of its bytes; re-sending replaces them.
    PossiblyPartial,
    NotSent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LeftOut {
    DifferentOnReader,
    /// It isn't known which books the reader has.
    ListUnread(ListFault),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ListFault {
    TooLong,
    /// A message that can't be read as part of a list, or an error in its place.
    Broken,
    Late,
}

/// `outcomes` has exactly one entry per planned book, in order; none when the session ended without
/// books, or after [`Output::BooksDone`] had told theirs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SessionEnd {
    pub reason: EndReason,
    pub outcomes: Box<[BookOutcome]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum EndReason {
    Completed,
    /// The device never got as far as identifying itself; the listener may keep waiting.
    HandshakeFailed(HandshakeFailure),
    Declined(DeclineReason),
    Cancelled,
    Aborted,
    Failed(SessionError),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HandshakeFailure {
    PasswordMismatch,
    Refused { message: DeviceText },
    Protocol(SessionError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeclineReason {
    User,
    Timeout,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionError {
    Frame(FrameError),
    Decode {
        awaiting: Option<Opcode>,
        error: DecodeError,
    },
    ReplyTimeout {
        awaiting: Opcode,
    },
    PeerClosed {
        awaiting: Option<Opcode>,
    },
    UnexpectedFrame {
        opcode: u8,
    },
    Refused {
        awaiting: Opcode,
        message: DeviceText,
    },
    OutOfOrderInput {
        input: InputKind,
    },
    StreamFailed,
    Encoding {
        opcode: Opcode,
    },
    /// A second reply owed to an earlier connection arrived on this one.
    RepeatedStaleReply,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InputKind {
    Books,
    Confirm,
    ExtendConfirmation,
    AnswerReplacement,
    BookStreamed,
    StreamFailed,
}

impl From<Decision> for ReplacementAnswer {
    fn from(decision: Decision) -> Self {
        match decision {
            Decision::Accept => Self::Accepted,
            Decision::Decline => Self::Declined,
        }
    }
}

impl Books {
    pub const MAX: usize = 10_000;

    /// ```
    /// # use calibre_files_protocol::Books;
    /// assert_eq!(Books::MAX, 10_000);
    /// ```
    #[must_use]
    pub fn new(books: Box<[OutgoingBook]>) -> Option<Self> {
        (1..=Self::MAX)
            .contains(&books.len())
            .then_some(Self(books))
    }

    pub(crate) fn as_slice(&self) -> &[OutgoingBook] {
        &self.0
    }
}

impl BookIndex {
    /// An index past `u32` becomes the last one.
    #[must_use]
    pub fn of(index: usize) -> Self {
        Self(u32::try_from(index).unwrap_or(u32::MAX))
    }
}

impl Password {
    pub const MAX_BYTES: usize = 256;

    #[must_use]
    pub fn new(password: &str) -> Option<Self> {
        ((1..=Self::MAX_BYTES).contains(&password.len()) && !password.chars().any(char::is_control))
            .then(|| Self(password.into()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Debug for Password {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Password(..)")
    }
}

impl Millis {
    pub(crate) fn after(self, span: Self) -> Self {
        Self(self.0.saturating_add(span.0))
    }
}
