// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Book bytes in small reads, with an action armed on a chosen read, so a test stops a session at
//! an exact point in a book without sleeping.

use core::cell::{Cell, RefCell};
use std::rc::Rc;

use calibre_files_core::ReadHooks;

/// At most `most` bytes per read, and the armed actions run as reads complete.
pub struct Chunked {
    most: usize,
    hooks: Rc<Hooks>,
}

/// Counts reads across every book, and runs each armed action as its read completes, before the
/// bytes are written.
#[derive(Default)]
pub struct Hooks {
    reads: Cell<usize>,
    armed: RefCell<Vec<Armed>>,
}

/// An action and the read it waits for.
type Armed = (usize, Box<dyn Fn()>);

impl Chunked {
    #[must_use]
    pub fn new(most: usize) -> Self {
        Self {
            most,
            hooks: Rc::default(),
        }
    }

    #[must_use]
    pub fn hooks(&self) -> Rc<Hooks> {
        Rc::clone(&self.hooks)
    }
}

impl Hooks {
    /// Run `action` once the `read`th read, counted from 1 across every book, completes.
    pub fn arm(&self, read: usize, action: Box<dyn Fn()>) {
        self.armed.borrow_mut().push((read, action));
    }
}

impl ReadHooks for Chunked {
    fn most_per_read(&self) -> usize {
        self.most
    }

    fn read_completed(&self) {
        let read = self.hooks.reads.get().saturating_add(1);
        self.hooks.reads.set(read);
        self.hooks
            .armed
            .borrow()
            .iter()
            .filter(|(at, _)| *at == read)
            .for_each(|(_, action)| action());
    }
}
