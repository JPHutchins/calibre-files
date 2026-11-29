// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Test-only: a scripted stand-in for KOReader's calibre client, written apart from the protocol
//! crate so the two check each other, and the scenarios that drive the core against it or the
//! real reader. Never shipped.

use calibre_files_core::Milliseconds;

mod hook;
mod reader;
mod scenario;
mod wire;

pub use hook::{Chunked, Reads};
pub use reader::{
    Ending, Heard, ReaderError, ReaderScript, Received, ReceivedBook, Trickle, discover, session,
};
pub use scenario::{
    Action, Answer, BookVerdict, FateName, Reason, SMALL_READS, Scenario, Stop, Verdict, announce,
    run,
};
pub use wire::{JsonCategory, SentMetadata, WireError};

/// calibre's default port for its wireless device server, which the loopback gate listens on.
pub const DEFAULT_PORT: u16 = 9090;

/// How long a test session waits for its reader.
pub const CONNECT_TIMEOUT: Milliseconds = Milliseconds(10_000);
