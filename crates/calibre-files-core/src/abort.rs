// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A second Cancel must stop a session at once, even mid-write to a reader that has stopped
//! reading, or while a book's file has stopped answering. The request raises this as it is queued.

use core::cell::Cell;

#[derive(Default)]
pub(crate) struct Abort {
    raised: Cell<bool>,
    ready: event_listener::Event,
}

impl Abort {
    pub(crate) fn raise(&self) {
        self.raised.set(true);
        self.ready.notify(usize::MAX);
    }

    pub(crate) async fn raised(&self) {
        if !self.raised.get() {
            let ready = self.ready.listen();
            if !self.raised.get() {
                ready.await;
            }
        }
    }
}
