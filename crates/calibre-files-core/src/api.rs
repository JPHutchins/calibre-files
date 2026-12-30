// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Everything a frontend sends the core and gets back: frozen, serializable, with no handles.

use core::net::Ipv4Addr;
use std::io;

use calibre_files_protocol::{
    BookIndex, DeclineReason, DeviceIdentity, Fate, Lpath, Millis, Password, Replacement,
    ReplacementQuestion, SessionError,
};
use serde::{Deserialize, Serialize};

use crate::SourcePolicy;

/// A path must be valid UTF-8 to cross the boundary.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BookFile(pub Box<str>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Milliseconds(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidateInputs {
    pub books: Box<[BookFile]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Validated;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidInputs {
    pub problems: Box<[InputProblem]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputProblem {
    pub book: BookFile,
    pub kind: ProblemKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProblemKind {
    NotFound,
    NotAFile,
    Unreadable(IoKind),
    NoExtension,
}

/// Resolves once the session has ended.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartSend {
    pub books: Box<[BookFile]>,
    pub options: SendOptions,
}

/// As [`StartSend`], before the books are chosen: a reader can connect, and [`SendChosen`] then
/// gives the books. Until it does there is no deadline.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listen {
    pub options: SendOptions,
}

/// Resolves at once, before the books are read. The connect timeout runs from when they are, and
/// failed attempts are counted anew.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendChosen {
    pub session: SessionId,
    pub books: Box<[BookFile]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Chosen;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SendChosenError {
    /// Or it is being stopped.
    UnknownSession,
    AlreadyChosen,
    NoBooks,
    TooManyBooks {
        most: usize,
    },
}

/// Compares books with the reader's list, as a send would, and tells `BooksMarked`. Resolves once
/// every book was looked at. A later one takes the place of the earlier; an empty one just ends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkBooks {
    pub session: SessionId,
    pub books: Box<[BookFile]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Marked {
    All,
    /// For a later request, for the books that were chosen, because the reader is gone, or because
    /// no thread could be started to read them.
    GivenUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum MarkError {
    UnknownSession,
    /// Not yet, not at all, or the books are chosen.
    ListNotRead,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendOptions {
    /// 0 asks the OS for a free port; `Listening` shows the one chosen.
    pub port: u16,
    pub connect_timeout: Milliseconds,
    pub admission: Admission,
    pub sources: SourcePolicy,
    pub discovery: Discovery,
    pub replace: Replace,
}

/// A password replaces the user's confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Admission {
    Confirm { timeout: Milliseconds },
    Password(#[serde(deserialize_with = "password")] Password),
    Open,
}

/// Whether a book on the reader's own list, under the same name with other contents, is replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Replace {
    /// Without a question, also when the reader's list can't be read.
    Always,
    /// Without an answer in time, as for `Never`.
    Ask { timeout: Milliseconds },
    /// Such a book is left out, and so is every book when the reader's list can't be read.
    Never,
}

/// When it's off, only a reader set to this computer's address connects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Discovery {
    Answer,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartSendError {
    SessionBusy,
    NoBooks,
    TooManyBooks {
        most: usize,
    },
    /// The session was made but couldn't start; it ends like any other, with `SessionEnded`.
    NotStarted(StartFailure),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartFailure {
    /// The OS couldn't supply randomness for the password challenge.
    Entropy,
    /// The book I/O thread couldn't be started.
    Helper {
        kind: IoKind,
    },
    PortInUse {
        port: u16,
    },
    Bind {
        port: u16,
        kind: IoKind,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmDevice {
    pub session: SessionId,
    pub accept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Confirmation {
    Confirmed,
    Rejected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ConfirmError {
    UnknownSession,
    NotAwaitingConfirmation,
}

/// Answered as [`ReplacementAnswer::Accepted`] or [`ReplacementAnswer::Declined`].
///
/// [`ReplacementAnswer::Accepted`]: calibre_files_protocol::ReplacementAnswer::Accepted
/// [`ReplacementAnswer::Declined`]: calibre_files_protocol::ReplacementAnswer::Declined
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerReplacement {
    pub session: SessionId,
    pub question: ReplacementQuestion,
    pub accept: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum AnswerError {
    UnknownSession,
    /// Or not any more.
    NotAsked,
}

/// The first stops gracefully; a second while the first is pending stops at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cancel {
    pub session: SessionId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Stopped {
    Cancelled,
    Aborted,
    /// It ended another way before the stop took effect, or the stop had nothing left to stop.
    Ended(ReportReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum UnknownSession {
    UnknownSession,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtendTimeout {
    pub session: SessionId,
    pub by: Milliseconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Deadline {
    pub which: DeadlineKind,
    pub remaining: Milliseconds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DeadlineKind {
    Connect,
    Confirmation,
    Replacement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ExtendError {
    UnknownSession,
    NothingToExtend,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReport {
    pub session: SessionId,
    pub reason: ReportReason,
    pub device: Option<ConnectedDevice>,
    pub books: Box<[BookReport]>,
    /// Connections that failed their handshake.
    pub attempts: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectedDevice {
    pub from: Ipv4Addr,
    pub identity: DeviceIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookReport {
    pub book: BookFile,
    pub lpath: Option<Lpath>,
    pub outcome: BookOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BookOutcome {
    Sent(Fate),
    Unreadable(IoKind),
    NoExtension,
    TooLarge,
    /// Neither calibre's path nor any metadata the wire can carry could be made for it.
    Unnameable,
    /// It would replace this one on the reader, so it is left out.
    SameNameAs(BookIndex),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportReason {
    Completed,
    /// No reader identified itself before the connect deadline.
    NoDevice,
    AttemptsExhausted,
    Declined(DeclineReason),
    Cancelled,
    Aborted,
    Failed(SessionError),
    /// The reader took no bytes for the write deadline, so the link was dropped.
    WriteTimedOut,
    Listener(IoKind),
    NothingToSend,
    NotStarted(StartFailure),
}

/// `io::ErrorKind`, which isn't serializable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IoKind {
    NotFound,
    PermissionDenied,
    AddrInUse,
    AddrNotAvailable,
    ConnectionReset,
    ConnectionAborted,
    BrokenPipe,
    UnexpectedEof,
    TimedOut,
    Other,
}

impl From<io::ErrorKind> for IoKind {
    fn from(kind: io::ErrorKind) -> Self {
        match kind {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            io::ErrorKind::AddrInUse => Self::AddrInUse,
            io::ErrorKind::AddrNotAvailable => Self::AddrNotAvailable,
            io::ErrorKind::ConnectionReset => Self::ConnectionReset,
            io::ErrorKind::ConnectionAborted => Self::ConnectionAborted,
            io::ErrorKind::BrokenPipe => Self::BrokenPipe,
            io::ErrorKind::UnexpectedEof => Self::UnexpectedEof,
            io::ErrorKind::TimedOut => Self::TimedOut,
            _ => Self::Other,
        }
    }
}

impl From<Replace> for Replacement {
    fn from(replace: Replace) -> Self {
        match replace {
            Replace::Always => Self::Always,
            Replace::Ask { timeout } => Self::Ask {
                timeout: timeout.into(),
            },
            Replace::Never => Self::Never,
        }
    }
}

impl From<Milliseconds> for Millis {
    fn from(span: Milliseconds) -> Self {
        Self(span.0)
    }
}

impl From<Millis> for Milliseconds {
    fn from(span: Millis) -> Self {
        Self(span.0)
    }
}

fn password<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Password, D::Error> {
    let candidate = Box::<str>::deserialize(deserializer)?;
    Password::new(&candidate).ok_or_else(|| serde::de::Error::custom("not a valid password"))
}
