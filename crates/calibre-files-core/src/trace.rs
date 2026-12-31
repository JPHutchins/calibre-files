// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The core never installs a subscriber.

use core::net::Ipv4Addr;

use calibre_files_book::BookTrace;
use calibre_files_naming::NamingTrace;
use calibre_files_protocol::{BookIndex, ProtocolTrace};
use serde::Serialize;

use crate::Core;
use crate::api::IoKind;
use crate::hooks::Hooks;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Trace {
    Protocol(ProtocolTrace),
    Naming(NamingTrace),
    Book(BookTrace),
    Core(CoreTrace),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum CoreTrace {
    Listening { port: u16 },
    DiscoveryBound { port: u16 },
    DiscoveryUnavailable,
    DiscoveryOff,
    Accepted { from: Ipv4Addr },
    Dropped { from: Ipv4Addr, reason: DropReason },
    DatagramIgnored { from: Ipv4Addr, length: usize },
    Answered { to: Ipv4Addr },
    ChunkWritten { index: BookIndex, bytes: usize },
    ConnectionClosed,
    Io { kind: IoKind },
    WriteTimedOut,
    ConnectDeadlinePassed,
    BooksToMark { books: usize },
    BooksChosen { books: usize },
    BooksAdded { books: usize },
    CancelReceived,
    AbortReceived,
    RequestRefused { request: RefusedRequest },
    AttemptsExhausted { attempts: u8 },
    AcceptTolerated { kind: IoKind },
    AcceptBackedOff { kind: IoKind, counted: u8 },
    ListenerFailed { kind: IoKind, counted: u8 },
    HelperFailed { kind: IoKind },
    HelperLeft,
    DiscoveredUnreported { from: Ipv4Addr },
    MetadataCut { field: MetadataField, chars: usize },
    AuthorsDropped { kept: usize, given: usize },
    SeriesIndexOutOfBounds,
    SameName { book: BookIndex, first: BookIndex },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum RefusedRequest {
    Confirm,
    AnswerReplacement,
    Extend,
    SendChosen,
    AddBooks,
    MarkBooks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum DropReason {
    FilteredSource,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum MetadataField {
    Title,
    Author,
    AuthorSort,
    Series,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum Verbosity {
    Trace,
    Debug,
    Info,
}

#[must_use]
pub fn verbosity(trace: &Trace) -> Verbosity {
    match trace {
        Trace::Protocol(protocol) => match protocol {
            ProtocolTrace::FrameSent { .. }
            | ProtocolTrace::FrameReceived { .. }
            | ProtocolTrace::ClientNoop
            | ProtocolTrace::BookBytesRequested { .. } => Verbosity::Trace,
            ProtocolTrace::PhaseChanged { .. }
            | ProtocolTrace::UnknownFields { .. }
            | ProtocolTrace::ExtensionNotAccepted { .. }
            | ProtocolTrace::StaleReplyDiscarded
            | ProtocolTrace::ListRead { .. }
            | ProtocolTrace::ListGivenUp { .. }
            | ProtocolTrace::ListDrained
            | ProtocolTrace::CancelAfterBooks
            | ProtocolTrace::BooksDone { .. }
            | ProtocolTrace::ErrorWhileClosing { .. } => Verbosity::Debug,
            ProtocolTrace::PasswordVerified => Verbosity::Info,
        },
        Trace::Naming(_) | Trace::Book(_) => Verbosity::Debug,
        Trace::Core(core) => match core {
            CoreTrace::ChunkWritten { .. } | CoreTrace::DatagramIgnored { .. } => Verbosity::Trace,
            CoreTrace::BooksToMark { .. }
            | CoreTrace::RequestRefused { .. }
            | CoreTrace::AcceptTolerated { .. }
            | CoreTrace::AcceptBackedOff { .. }
            | CoreTrace::DiscoveredUnreported { .. }
            | CoreTrace::Dropped { .. }
            | CoreTrace::Answered { .. }
            | CoreTrace::ConnectionClosed
            | CoreTrace::Io { .. }
            | CoreTrace::WriteTimedOut
            | CoreTrace::MetadataCut { .. }
            | CoreTrace::AuthorsDropped { .. }
            | CoreTrace::SeriesIndexOutOfBounds
            | CoreTrace::SameName { .. } => Verbosity::Debug,
            CoreTrace::Listening { .. }
            | CoreTrace::DiscoveryBound { .. }
            | CoreTrace::DiscoveryUnavailable
            | CoreTrace::DiscoveryOff
            | CoreTrace::Accepted { .. }
            | CoreTrace::ConnectDeadlinePassed
            | CoreTrace::BooksChosen { .. }
            | CoreTrace::BooksAdded { .. }
            | CoreTrace::CancelReceived
            | CoreTrace::AbortReceived
            | CoreTrace::AttemptsExhausted { .. }
            | CoreTrace::ListenerFailed { .. }
            | CoreTrace::HelperFailed { .. }
            | CoreTrace::HelperLeft => Verbosity::Info,
        },
    }
}

impl<H: Hooks> Core<H> {
    /// Every trace goes out here.
    pub(crate) fn trace(&self, trace: &Trace) {
        self.hooks().traced(trace);
        forward(trace);
    }

    pub(crate) fn trace_core(&self, trace: CoreTrace) {
        self.trace(&Trace::Core(trace));
    }
}

/// Each source crate is its own target, so a filter can pick one.
fn forward(trace: &Trace) {
    macro_rules! emit {
        ($target:literal) => {
            match verbosity(trace) {
                Verbosity::Trace => tracing::trace!(target: $target, ?trace),
                Verbosity::Debug => tracing::debug!(target: $target, ?trace),
                Verbosity::Info => tracing::info!(target: $target, ?trace),
            }
        };
    }
    match trace {
        Trace::Protocol(_) => emit!("calibre_files::protocol"),
        Trace::Naming(_) => emit!("calibre_files::naming"),
        Trace::Book(_) => emit!("calibre_files::book"),
        Trace::Core(_) => emit!("calibre_files::core"),
    }
}

#[cfg(test)]
mod tests {
    use calibre_files_protocol::{Opcode, Phase, ProtocolTrace};
    use rstest::rstest;

    use super::{CoreTrace, Trace, Verbosity, verbosity};

    #[rstest]
    #[case(Trace::Protocol(ProtocolTrace::FrameSent { opcode: Opcode::SendBook, length: 1 }), Verbosity::Trace)]
    #[case(Trace::Protocol(ProtocolTrace::PhaseChanged { from: Phase::Streaming, to: Phase::AwaitingFreeSpace }), Verbosity::Debug)]
    #[case(Trace::Protocol(ProtocolTrace::PasswordVerified), Verbosity::Info)]
    #[case(Trace::Core(CoreTrace::ChunkWritten { index: calibre_files_protocol::BookIndex(0), bytes: 1 }), Verbosity::Trace)]
    #[case(Trace::Core(CoreTrace::ConnectionClosed), Verbosity::Debug)]
    #[case(Trace::Core(CoreTrace::Listening { port: 9090 }), Verbosity::Info)]
    fn frames_and_chunks_trace_state_changes_debug_milestones_info(
        #[case] trace: Trace,
        #[case] expected: Verbosity,
    ) {
        assert_eq!(verbosity(&trace), expected);
    }
}
