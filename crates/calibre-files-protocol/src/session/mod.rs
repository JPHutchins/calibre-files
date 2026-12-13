// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod books;
mod closing;
mod handshake;
mod machine;
mod phase;

use serde::{Deserialize, Serialize};

use crate::{
    BookLength, Challenge, DecodeError, DeviceText, Frame, FrameError, Opcode, OutgoingBook,
    ProtocolTrace,
};

pub use machine::Session;
pub(crate) use phase::NoBookBytes;

/// A monotonic instant or span in milliseconds, as the executor's clock reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Millis(pub u64);

/// How long the reader has to answer each request.
pub const REPLY_DEADLINE: Millis = Millis(10_000);
/// How long after a keepalive's reply the next keepalive goes out while the user confirms.
pub const KEEPALIVE_INTERVAL: Millis = Millis(5_000);
/// How long the user has to confirm the device, unless extended.
pub const CONFIRMATION_TIMEOUT: Millis = Millis(120_000);

/// One connection's job: the books, in the user's order, and how the device is admitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub books: Books,
    pub authentication: Authentication,
    pub confirmation: Confirmation,
}

/// One to [`Books::MAX`] books.
///
/// ```
/// # use calibre_files_protocol::Books;
/// assert!(Books::new(Box::new([])).is_none());
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Books(Box<[OutgoingBook]>);

/// A book's place in the plan, from 0.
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

/// The user's calibre wireless password: 1 to [`Password::MAX_BYTES`] bytes, no control
/// characters; never displayed, logged or serialized.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input<'bytes> {
    Received(&'bytes [u8]),
    /// The executor's clock reached a [`Output::Timer`] instant, or later.
    Tick,
    Confirm(Decision),
    ExtendConfirmation {
        by: Millis,
    },
    /// The executor has written all of the book's bytes that [`Output::Stream`] asked for.
    BookStreamed,
    /// The executor could not write all of them.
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
        until: Millis,
    },
    Outcome(BookOutcome),
    Trace(ProtocolTrace),
    End(SessionEnd),
}

/// The device, as it describes itself, sanitized for display.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub name: DeviceText,
    pub app_version: DeviceText,
    pub device_version: DeviceText,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BookOutcome {
    pub book: BookIndex,
    pub fate: Fate,
}

/// What became of a book; when the session ended early, [`SessionEnd::reason`] says why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fate {
    Delivered,
    Refused {
        message: DeviceText,
    },
    SkippedUnacceptedExtension,
    /// The reader may hold some of its bytes; re-sending replaces them.
    PossiblyPartial,
    NotSent,
}

/// How one connection ended; `outcomes` has exactly one entry per planned book, in order.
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

/// An [`Input`] without its data, to name one that arrived out of order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InputKind {
    Confirm,
    ExtendConfirmation,
    BookStreamed,
    StreamFailed,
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

    pub(crate) fn get(&self, index: usize) -> Option<&OutgoingBook> {
        self.0.get(index)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

impl BookIndex {
    pub(crate) fn of(index: usize) -> Self {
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
