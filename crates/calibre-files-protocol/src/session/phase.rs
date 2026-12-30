// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use super::{
    BookIndex, DeclineReason, EndReason, KEEPALIVE_INTERVAL, Millis, REPLY_DEADLINE,
    ReplacementQuestion,
};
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
    Asking {
        about: About,
        keepalive: Keepalive,
    },
    /// The session goes on after a question once the keepalive's reply that is still owed arrives.
    Draining {
        deadline: Millis,
    },
    AwaitingBookCount {
        limits: Limits,
    },
    ReadingList {
        limits: Limits,
        left: u32,
    },
    /// A keepalive's reply ends the list that was given up, or that a stop interrupted: then come
    /// the books, or the eject.
    DrainingList {
        limits: Limits,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ending {
    Completed,
    Declined(DeclineReason),
    Cancelled,
    /// The reader's list couldn't be read, and nobody said to send anyway.
    AllLeftOut,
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
    /// Its reply is owed behind what is left of the list, whose next message is due by then.
    BehindTheList(Millis),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum About {
    Reader {
        /// None while the books are chosen.
        until: Option<Millis>,
    },
    /// Which ones to send: the session goes on once it has them.
    Books,
    List {
        question: ReplacementQuestion,
        until: Millis,
    },
}

impl About {
    pub(super) fn until(self) -> Option<Millis> {
        match self {
            Self::Reader { until } => until,
            Self::Books => None,
            Self::List { until, .. } => Some(until),
        }
    }

    pub(super) fn extended(self, by: Millis) -> Self {
        match self {
            Self::Reader { until } => Self::Reader {
                until: until.map(|until| until.after(by)),
            },
            Self::Books => Self::Books,
            Self::List { question, until } => Self::List {
                question,
                until: until.after(by),
            },
        }
    }
}

/// For the list's next message, and for all that is left of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Limits {
    next: Millis,
    whole: Millis,
}

impl Limits {
    pub(super) fn new(now: Millis, whole: Millis) -> Self {
        Self {
            next: now,
            whole: now.after(whole),
        }
        .heard(now)
    }

    pub(super) fn heard(self, now: Millis) -> Self {
        Self {
            next: now.after(REPLY_DEADLINE).min(self.whole),
            ..self
        }
    }

    /// As long as any other reply may take, and never longer than before.
    pub(super) fn closing(self, now: Millis) -> Self {
        let whole = now.after(REPLY_DEADLINE).min(self.whole);
        Self { next: whole, whole }
    }
}

impl Keepalive {
    pub(super) fn next(now: Millis) -> Self {
        Self::Due(now.after(KEEPALIVE_INTERVAL))
    }

    pub(super) fn behind_the_list(now: Millis) -> Self {
        Self::BehindTheList(now.after(REPLY_DEADLINE))
    }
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
            | Self::Asking {
                keepalive: Keepalive::Owed(deadline) | Keepalive::BehindTheList(deadline),
                ..
            } => Some(deadline),
            Self::AwaitingBookCount { limits }
            | Self::ReadingList { limits, .. }
            | Self::DrainingList { limits } => Some(limits.next),
            Self::Asking {
                keepalive: Keepalive::Due(_),
                ..
            }
            | Self::Streaming
            | Self::Ended => None,
        }
    }

    pub(super) fn awaiting(self) -> Option<Opcode> {
        match self {
            Self::AwaitingInitializationInfo { .. } => Some(Opcode::GetInitializationInfo),
            Self::AwaitingDeviceInformation { .. } => Some(Opcode::GetDeviceInformation),
            Self::Draining { .. }
            | Self::DrainingList { .. }
            | Self::Asking {
                keepalive: Keepalive::Owed(_) | Keepalive::BehindTheList(_),
                ..
            }
            | Self::AwaitingEjectReply { .. } => Some(Opcode::Noop),
            Self::AwaitingBookCount { .. } | Self::ReadingList { .. } => Some(Opcode::GetBookCount),
            Self::AwaitingSendOk { .. } => Some(Opcode::SendBook),
            Self::AwaitingFreeSpace { .. } => Some(Opcode::FreeSpace),
            Self::Closing { owed, .. } => Some(owed.opcode()),
            Self::Asking {
                keepalive: Keepalive::Due(_),
                ..
            }
            | Self::Streaming
            | Self::Ended => None,
        }
    }

    /// The user's confirmation was given, or overtaken by a close.
    pub(super) fn past_confirmation(self) -> bool {
        matches!(
            self,
            Self::Draining { .. }
                | Self::AwaitingBookCount { .. }
                | Self::ReadingList { .. }
                | Self::Asking {
                    about: About::Books | About::List { .. },
                    ..
                }
                | Self::DrainingList { .. }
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
            | Self::Draining { .. }
            | Self::AwaitingBookCount { .. }
            | Self::ReadingList { .. }
            | Self::Asking { .. }
            | Self::DrainingList { .. }
            | Self::Closing { .. } => Some(NoBookBytes(())),
            Self::AwaitingSendOk { .. }
            | Self::Streaming
            | Self::AwaitingFreeSpace { .. }
            | Self::AwaitingEjectReply { .. }
            | Self::Ended => None,
        }
    }

    /// The reader is sending its list, or what is left of one that was given up.
    pub(super) fn hears_the_list(self) -> bool {
        matches!(
            self,
            Self::AwaitingBookCount { .. }
                | Self::ReadingList { .. }
                | Self::Asking {
                    keepalive: Keepalive::BehindTheList(_),
                    ..
                }
                | Self::DrainingList { .. }
        )
    }

    pub(super) fn name(self) -> PhaseName {
        match self {
            Self::AwaitingInitializationInfo { .. } => PhaseName::AwaitingInitializationInfo,
            Self::AwaitingDeviceInformation { .. } => PhaseName::AwaitingDeviceInformation,
            Self::Asking {
                about: About::Reader { .. },
                ..
            } => PhaseName::Confirming,
            Self::Asking {
                about: About::Books,
                ..
            } => PhaseName::Choosing,
            Self::Draining { .. } => PhaseName::Draining,
            Self::AwaitingBookCount { .. } => PhaseName::AwaitingBookCount,
            Self::ReadingList { .. } => PhaseName::ReadingList,
            Self::Asking {
                about: About::List { .. },
                ..
            } => PhaseName::Asking,
            Self::DrainingList { .. } => PhaseName::DrainingList,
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
            Self::Completed | Self::AllLeftOut => EndReason::Completed,
            Self::Declined(reason) => EndReason::Declined(reason),
            Self::Cancelled => EndReason::Cancelled,
        }
    }
}
