// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What a test may tune. Production uses the defaults.

use core::time::Duration;

use crate::trace::Trace;

pub const CHUNK_BYTES: usize = 65_536;

/// How long a write to the reader may make no progress before the link counts as dead.
pub const WRITE_DEADLINE: Duration = Duration::from_secs(300);

pub trait Hooks {
    /// At most [`CHUNK_BYTES`].
    fn most_per_read(&self) -> usize {
        CHUNK_BYTES
    }

    /// On the executor's thread, before the read's bytes are written.
    fn read_completed(&self) {}

    fn write_deadline(&self) -> Duration {
        WRITE_DEADLINE
    }

    fn traced(&self, _trace: &Trace) {}

    /// The next book's preparation starts after this.
    fn prepared(&self) {}
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NoHooks;

impl Hooks for NoHooks {}
