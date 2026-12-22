// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Test-only, and written apart from the protocol crate so the two check each other. Never shipped.

use calibre_files_core::Milliseconds;

#[cfg(target_os = "linux")]
mod fifo;
mod hook;
mod reader;
mod scenario;
mod script;
mod wire;

#[cfg(target_os = "linux")]
pub use fifo::Fifo;
pub use hook::{Chunked, Reads};
pub use reader::{Ending, Heard, ReaderError, Received, ReceivedBook, discover, session};
pub use scenario::{
    Action, Answer, BookVerdict, FateName, Reason, SMALL_READS, Scenario, Stop, Verdict, announce,
    run,
};
pub use script::{ListFault, Listed, ReaderScript, Trickle};
pub use wire::{JsonCategory, SentMetadata, WireError};

/// calibre's default port for its wireless device server.
pub const DEFAULT_PORT: u16 = 9090;

pub const CONNECT_TIMEOUT: Milliseconds = Milliseconds(10_000);
