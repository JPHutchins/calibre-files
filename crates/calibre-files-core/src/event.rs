// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What the core observed, unasked: never a request's result.

use core::net::Ipv4Addr;

use calibre_files_book::Text;
use calibre_files_protocol::{BookIndex, BookLength, DeviceIdentity, HandshakeFailure, Lpath};
use serde::Serialize;

use crate::api::{BookOutcome, Milliseconds, SessionId, SessionReport};
use crate::observe::Coalesce;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Event {
    pub session: SessionId,
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum EventKind {
    Listening {
        port: u16,
        addresses: Box<[Address]>,
        discovery: DiscoveryStatus,
    },
    /// A reader's discovery broadcast arrived, the first time from this source.
    DeviceDiscovered {
        from: Ipv4Addr,
        answered: bool,
    },
    DeviceConnected {
        from: Ipv4Addr,
        identity: DeviceIdentity,
    },
    /// A connection was let go before its reader identified itself; the session keeps waiting.
    AttemptEnded {
        from: Ipv4Addr,
        reason: AttemptFailure,
    },
    ConfirmationRequested {
        remaining: Milliseconds,
    },
    BookStarted {
        index: BookIndex,
        lpath: Lpath,
        length: BookLength,
    },
    Progress {
        index: BookIndex,
        sent: u64,
        length: BookLength,
    },
    BookFinished {
        index: BookIndex,
        outcome: BookOutcome,
    },
    SessionEnded {
        report: SessionReport,
    },
}

/// Why a connection ended before its reader identified itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum AttemptFailure {
    /// The reader's only frame was its own parting `NOOP`: a reconnect on its way out.
    ReaderLeft,
    Handshake(HandshakeFailure),
}

/// An address this computer can be reached at, for a reader set to a fixed address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Address {
    pub address: Ipv4Addr,
    pub interface: Text,
    /// The address the OS would reach the local network from.
    pub primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum DiscoveryStatus {
    Answering {
        port: u16,
    },
    /// Every discovery port was taken, e.g. by a running calibre.
    Unavailable,
    Off,
}

impl Coalesce for Event {
    fn supersedes(&self, queued: &Self) -> bool {
        matches!(
            (&self.kind, &queued.kind),
            (EventKind::Progress { index, .. }, EventKind::Progress { index: queued_index, .. })
                if index == queued_index && self.session == queued.session
        )
    }
}

#[cfg(test)]
mod tests {
    use calibre_files_protocol::{BookIndex, BookLength};

    use super::{Event, EventKind};
    use crate::api::SessionId;
    use crate::observe::Coalesce;

    fn progress(book: u32, sent: u64) -> Event {
        Event {
            session: SessionId(1),
            kind: EventKind::Progress {
                index: BookIndex(book),
                sent,
                length: BookLength::new(100).unwrap_or_else(|| unreachable!()),
            },
        }
    }

    #[test]
    fn only_the_same_books_progress_supersedes() {
        assert!(progress(0, 50).supersedes(&progress(0, 10)));
        assert!(!progress(1, 0).supersedes(&progress(0, 100)));
    }
}
