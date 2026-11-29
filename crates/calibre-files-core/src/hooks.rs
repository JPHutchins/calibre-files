// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What a test may tune about how book bytes go out: how many are read at a time, a word as each
//! read completes (on the executor's thread, before its bytes are written), a word as each book's
//! preparation completes, how long a write may make no progress, and every trace. Production uses
//! the defaults.

use core::time::Duration;

use crate::trace::Trace;

/// The most book bytes read and written in one step.
pub const CHUNK_BYTES: usize = 65_536;

/// How long a write to the reader may make no progress before the link counts as dead.
pub const WRITE_DEADLINE: Duration = Duration::from_secs(300);

pub trait Hooks {
    /// The most bytes to read in one step, at most [`CHUNK_BYTES`].
    fn most_per_read(&self) -> usize {
        CHUNK_BYTES
    }

    /// A read completed; its bytes are written next.
    fn read_completed(&self) {}

    fn write_deadline(&self) -> Duration {
        WRITE_DEADLINE
    }

    /// A trace, as it goes out to `tracing`.
    fn traced(&self, _trace: &Trace) {}

    /// A book's preparation completed; the next book's starts after it.
    fn prepared(&self) {}
}

/// Production's reads and writes.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHooks;

impl Hooks for NoHooks {}
