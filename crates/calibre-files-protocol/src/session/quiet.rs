// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use crate::messages::FreeSpaceBarrier;

/// Proof that the reader isn't reading a book, so it can't take an eject for a part of one.
#[derive(Debug)]
pub(crate) struct Quiet(());

impl Quiet {
    pub(super) fn before_any_book() -> Self {
        Self(())
    }

    pub(super) fn after_the_books(_answered: FreeSpaceBarrier) -> Self {
        Self(())
    }
}
