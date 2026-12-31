// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What the core observed, unasked: never a request's result.

use core::net::Ipv4Addr;

use calibre_files_book::Text;
use calibre_files_protocol::{
    BookIndex, BookLength, DeviceIdentity, HandshakeFailure, ListFault, Lpath, ReplacementAnswer,
    ReplacementQuestion, SessionError, Version,
};
use serde::{Deserialize, Serialize};

use crate::api::{BookFile, BookOutcome, Milliseconds, SessionId, SessionReport};
use crate::observe::Coalesce;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub session: SessionId,
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EventKind {
    /// Always the first, even of a session that then can't start.
    SessionCreated {
        books: usize,
    },
    BooksAdded {
        books: Box<[BookFile]>,
    },
    Listening {
        port: u16,
        addresses: Box<[Address]>,
        discovery: DiscoveryStatus,
    },
    /// Only the first from this source.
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
    /// Without a limit while the books are being chosen; again, with one, when they are ready
    /// before the answer.
    ConfirmationRequested {
        remaining: Option<Milliseconds>,
    },
    /// After `DeviceConnected`, while this reader has no books to take: the session goes on.
    ReaderGone {
        from: Ipv4Addr,
        why: Departure,
    },
    /// While the books are being chosen, [`MarkBooks`] can now be asked for. It may be told again
    /// after a send.
    ///
    /// [`MarkBooks`]: crate::MarkBooks
    ListRead,
    /// While the books are being chosen: none can be marked.
    ListUnread {
        fault: ListFault,
    },
    /// Some of the books in `MarkBooks`, as they are found by what the reader was sent on this
    /// connection, or else on its list. One without a mark is in neither, or wouldn't be compared by
    /// a send either.
    BooksMarked {
        marks: Box<[Mark]>,
    },
    /// By what the reader was sent on this connection, or else by its own list. A book in neither
    /// isn't there, has a format the reader doesn't accept, or couldn't be read or named.
    BooksCompared {
        same: Box<[BookIndex]>,
        different: Box<[BookIndex]>,
    },
    ReplacementRequested {
        question: ReplacementQuestion,
        remaining: Milliseconds,
    },
    ReplacementSettled {
        answer: ReplacementAnswer,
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
    /// Not for every book: only the report at the end of its send, in `SendEnded` or `SessionEnded`,
    /// always has each one's outcome.
    BookFinished {
        index: BookIndex,
        outcome: BookOutcome,
    },
    /// In place of `SessionEnded`, when the session goes on after a send.
    SendEnded {
        report: SessionReport,
    },
    SessionEnded {
        report: SessionReport,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttemptFailure {
    /// The reader's only frame was its own parting `NOOP`: a reconnect on its way out.
    ReaderLeft,
    Handshake(HandshakeFailure),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub file: BookFile,
    pub version: Version,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Departure {
    Left(SessionError),
    /// The user declined it.
    TurnedAway,
}

/// An address this computer can be reached at, for a reader set to a fixed address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub address: Ipv4Addr,
    pub interface: Text,
    /// The address the OS would reach the local network from.
    pub primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

    #[test]
    fn an_event_reads_back_as_it_was_written() {
        let written = serde_json::to_string(&progress(2, 40)).unwrap_or_default();
        assert_eq!(
            written,
            "{\"session\":1,\"kind\":{\"Progress\":{\"index\":2,\"sent\":40,\"length\":100}}}"
        );
        assert_eq!(
            serde_json::from_str::<Event>(&written).ok(),
            Some(progress(2, 40))
        );
    }

    #[test]
    fn a_read_event_keeps_the_invariants_of_what_it_carries() {
        let device = serde_json::from_str::<Event>(
            "{\"session\":1,\"kind\":{\"DeviceConnected\":{\"from\":\"10.0.0.2\",\"identity\":\
             {\"name\":\"\\u001b]0;evil\\u0007Kobo\",\"app_version\":\"v1\",\"device_version\":\"v1\"}}}}",
        );
        assert!(matches!(
            device.map(|event| event.kind),
            Ok(EventKind::DeviceConnected { identity, .. }) if identity.name.as_str() == "Kobo"
        ));
        let oversized = format!(
            "{{\"session\":1,\"kind\":{{\"Progress\":{{\"index\":0,\"sent\":0,\"length\":{length}}}}}}}",
            length = BookLength::MAX.saturating_add(1)
        );
        assert!(serde_json::from_str::<Event>(&oversized).is_err());
    }
}
