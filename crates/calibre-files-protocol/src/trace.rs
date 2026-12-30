// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::Serialize;

use crate::{BookIndex, BookLength, FieldName, IgnoredFields, ListFault, Opcode, SessionError};

/// Frames appear as opcode and length only: never book bytes, the password, the challenge or the
/// hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum ProtocolTrace {
    FrameSent {
        opcode: Opcode,
        length: usize,
    },
    FrameReceived {
        opcode: u8,
        length: usize,
    },
    UnknownFields {
        opcode: u8,
        names: Box<[FieldName]>,
        count: u32,
    },
    PhaseChanged {
        from: Phase,
        to: Phase,
    },
    BookBytesRequested {
        book: BookIndex,
        length: BookLength,
    },
    ExtensionNotAccepted {
        book: BookIndex,
    },
    PasswordVerified,
    /// Its messages aren't traced one by one.
    ListRead {
        listed: u32,
        /// Entries that name no file.
        unnamed: u32,
        same: usize,
        different: usize,
        /// Of the count and the entries, each name once.
        unknown: IgnoredFields,
    },
    ListGivenUp {
        fault: ListFault,
        /// Of what was read, each name once.
        unknown: IgnoredFields,
    },
    /// The end of what was left of a list, whose messages aren't traced either.
    ListDrained,
    /// The reader stays for the next ones.
    BooksDone {
        delivered: usize,
        of: usize,
    },
    ClientNoop,
    StaleReplyDiscarded,
    /// A cancel with no book left to send after the current one; the session closes, also when it
    /// would have gone on.
    CancelAfterBooks,
    /// An error that didn't change why the session ends.
    ErrorWhileClosing {
        error: SessionError,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Phase {
    AwaitingInitializationInfo,
    AwaitingDeviceInformation,
    Confirming,
    /// Until the session is given its books.
    Choosing,
    Draining,
    AwaitingBookCount,
    ReadingList,
    Asking,
    DrainingList,
    AwaitingSendOk,
    Streaming,
    AwaitingFreeSpace,
    AwaitingEjectReply,
    Closing,
    Ended,
}
