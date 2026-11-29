// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! How book bytes are read while they stream: how many at a time, and a word as each read
//! completes, on the executor's thread, before its bytes go out.

/// The most book bytes read and written in one step.
pub const CHUNK_BYTES: usize = 65_536;

pub trait ReadHooks {
    /// The most bytes to read in one step, at most [`CHUNK_BYTES`].
    fn most_per_read(&self) -> usize {
        CHUNK_BYTES
    }

    /// A read completed; its bytes are written next.
    fn read_completed(&self) {}
}

/// Reads of [`CHUNK_BYTES`], with nothing to say about them.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoHooks;

impl ReadHooks for NoHooks {}
