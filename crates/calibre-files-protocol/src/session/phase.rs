// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::{BookIndex, DeclineReason, EndReason, Millis};
use crate::trace::Phase as PhaseName;
use crate::{BookLength, Opcode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    AwaitingInitializationInfo {
        deadline: Millis,
        stale_reply: StaleReply,
    },
    AwaitingDeviceInformation {
        deadline: Millis,
    },
    Confirming {
        until: Millis,
        keepalive: Keepalive,
    },
    /// Accepted while a keepalive's reply was still owed: the books start once it arrives.
    Draining {
        deadline: Millis,
    },
    AwaitingSendOk {
        deadline: Millis,
        book: BookIndex,
        length: BookLength,
    },
    Streaming,
    AwaitingFreeSpace {
        deadline: Millis,
    },
    AwaitingEjectReply {
        deadline: Millis,
    },
    /// Closing before any book bytes: the eject goes out once the reply owed now arrives.
    Closing {
        deadline: Millis,
        owed: Owed,
    },
    Ended,
}

/// How the session will end once it has closed cleanly with an eject.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ending {
    Completed,
    Declined(DeclineReason),
    Cancelled,
}

/// Proof that no book bytes have gone out on this connection, so an eject can't be read as one.
#[derive(Debug)]
pub(crate) struct NoBookBytes(());

/// A reconnecting reader first sends the reply it owed the last connection; one is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StaleReply {
    Allowed,
    Discarded,
}

/// The reply `Closing` waits for, decoded as the phase it closed from would have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Owed {
    InitializationInfo(StaleReply),
    DeviceInformation,
    Keepalive,
}

/// At most one keepalive is ever outstanding: the next is due only after the last one's reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keepalive {
    Due(Millis),
    Owed(Millis),
}

impl Phase {
    pub(super) fn deadline(self) -> Option<Millis> {
        match self {
            Self::AwaitingInitializationInfo { deadline, .. }
            | Self::AwaitingDeviceInformation { deadline }
            | Self::Draining { deadline }
            | Self::AwaitingSendOk { deadline, .. }
            | Self::AwaitingFreeSpace { deadline, .. }
            | Self::AwaitingEjectReply { deadline, .. }
            | Self::Closing { deadline, .. }
            | Self::Confirming {
                keepalive: Keepalive::Owed(deadline),
                ..
            } => Some(deadline),
            Self::Confirming {
                keepalive: Keepalive::Due(_),
                ..
            }
            | Self::Streaming
            | Self::Ended => None,
        }
    }

    /// The request whose reply this phase is waiting for.
    pub(super) fn awaiting(self) -> Option<Opcode> {
        match self {
            Self::AwaitingInitializationInfo { .. } => Some(Opcode::GetInitializationInfo),
            Self::AwaitingDeviceInformation { .. } => Some(Opcode::GetDeviceInformation),
            Self::Draining { .. }
            | Self::Confirming {
                keepalive: Keepalive::Owed(_),
                ..
            }
            | Self::AwaitingEjectReply { .. } => Some(Opcode::Noop),
            Self::AwaitingSendOk { .. } => Some(Opcode::SendBook),
            Self::AwaitingFreeSpace { .. } => Some(Opcode::FreeSpace),
            Self::Closing { owed, .. } => Some(owed.opcode()),
            Self::Confirming {
                keepalive: Keepalive::Due(_),
                ..
            }
            | Self::Streaming
            | Self::Ended => None,
        }
    }

    /// Whether the user's confirmation is settled: given, or overtaken by a close.
    pub(super) fn past_confirmation(self) -> bool {
        matches!(
            self,
            Self::Draining { .. }
                | Self::AwaitingSendOk { .. }
                | Self::Streaming
                | Self::AwaitingFreeSpace { .. }
                | Self::AwaitingEjectReply { .. }
                | Self::Closing { .. }
        )
    }

    /// Only phases before the first `SEND_BOOK` mint the proof; `Closing` is entered only from them.
    pub(super) fn no_book_bytes(self) -> Option<NoBookBytes> {
        match self {
            Self::AwaitingInitializationInfo { .. }
            | Self::AwaitingDeviceInformation { .. }
            | Self::Confirming { .. }
            | Self::Draining { .. }
            | Self::Closing { .. } => Some(NoBookBytes(())),
            Self::AwaitingSendOk { .. }
            | Self::Streaming
            | Self::AwaitingFreeSpace { .. }
            | Self::AwaitingEjectReply { .. }
            | Self::Ended => None,
        }
    }

    pub(super) fn name(self) -> PhaseName {
        match self {
            Self::AwaitingInitializationInfo { .. } => PhaseName::AwaitingInitializationInfo,
            Self::AwaitingDeviceInformation { .. } => PhaseName::AwaitingDeviceInformation,
            Self::Confirming { .. } => PhaseName::Confirming,
            Self::Draining { .. } => PhaseName::Draining,
            Self::AwaitingSendOk { .. } => PhaseName::AwaitingSendOk,
            Self::Streaming => PhaseName::Streaming,
            Self::AwaitingFreeSpace { .. } => PhaseName::AwaitingFreeSpace,
            Self::AwaitingEjectReply { .. } => PhaseName::AwaitingEjectReply,
            Self::Closing { .. } => PhaseName::Closing,
            Self::Ended => PhaseName::Ended,
        }
    }
}

impl Owed {
    pub(super) fn opcode(self) -> Opcode {
        match self {
            Self::InitializationInfo(_) => Opcode::GetInitializationInfo,
            Self::DeviceInformation => Opcode::GetDeviceInformation,
            Self::Keepalive => Opcode::Noop,
        }
    }
}

impl Ending {
    pub(super) fn reason(self) -> EndReason {
        match self {
            Self::Completed => EndReason::Completed,
            Self::Declined(reason) => EndReason::Declined(reason),
            Self::Cancelled => EndReason::Cancelled,
        }
    }
}
