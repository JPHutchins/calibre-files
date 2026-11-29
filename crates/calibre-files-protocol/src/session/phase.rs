// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::{BookIndex, Millis};
use crate::trace::Phase as PhaseName;
use crate::{BookLength, Opcode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    AwaitingInitializationInfo {
        deadline: Millis,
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
    Ended,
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
            Self::AwaitingInitializationInfo { deadline }
            | Self::AwaitingDeviceInformation { deadline }
            | Self::Draining { deadline }
            | Self::AwaitingSendOk { deadline, .. }
            | Self::AwaitingFreeSpace { deadline }
            | Self::AwaitingEjectReply { deadline }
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
            Self::Confirming {
                keepalive: Keepalive::Due(_),
                ..
            }
            | Self::Streaming
            | Self::Ended => None,
        }
    }

    /// Whether the books have started, so the user's confirmation was already given.
    pub(super) fn past_confirmation(self) -> bool {
        matches!(
            self,
            Self::Draining { .. }
                | Self::AwaitingSendOk { .. }
                | Self::Streaming
                | Self::AwaitingFreeSpace { .. }
                | Self::AwaitingEjectReply { .. }
        )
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
            Self::Ended => PhaseName::Ended,
        }
    }
}
