// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::Serialize;

use crate::{BookIndex, BookLength, FieldName, Opcode, SessionError};

/// What the session observed, for the executor to forward to `tracing`. Frames appear as opcode
/// and length only: never book bytes, the password, the challenge or the hash.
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
    ClientNoop,
    /// The reader's reply owed to an earlier connection, set aside.
    StaleReplyDiscarded,
    /// A cancel that arrived once every book was through; the session closes as it would have.
    CancelAfterBooks,
    /// An error after the user stopped the session, or the reader closing after the eject; the
    /// session still ends for its planned reason.
    ErrorWhileClosing {
        error: SessionError,
    },
}

/// The session's phases, as traces name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Phase {
    AwaitingInitializationInfo,
    AwaitingDeviceInformation,
    Confirming,
    Draining,
    AwaitingSendOk,
    Streaming,
    AwaitingFreeSpace,
    AwaitingEjectReply,
    Closing,
    Ended,
}
