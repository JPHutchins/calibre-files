// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Book bytes in small reads, with an action armed on a chosen read, so a test stops a session at
//! an exact point in a book without sleeping; and every trace, kept for the test to read.

use core::cell::{Cell, RefCell};
use core::time::Duration;
use std::rc::Rc;

use calibre_files_core::{Hooks, Trace, WRITE_DEADLINE};

/// At most `most` bytes per read, the armed actions run as reads complete, and writes given
/// `write_deadline` of no progress.
pub struct Chunked {
    most: usize,
    hooks: Rc<Reads>,
    write_deadline: Duration,
    traces: Rc<RefCell<Vec<Trace>>>,
}

/// Counts reads across every book, and runs each armed action as its read completes, before the
/// bytes are written.
#[derive(Default)]
pub struct Reads {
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
            write_deadline: WRITE_DEADLINE,
            traces: Rc::default(),
        }
    }

    #[must_use]
    pub fn with_write_deadline(self, write_deadline: Duration) -> Self {
        Self {
            write_deadline,
            ..self
        }
    }

    #[must_use]
    pub fn hooks(&self) -> Rc<Reads> {
        Rc::clone(&self.hooks)
    }

    /// Every trace so far, in order.
    #[must_use]
    pub fn traces(&self) -> Rc<RefCell<Vec<Trace>>> {
        Rc::clone(&self.traces)
    }
}

impl Reads {
    /// Run `action` once the `read`th read, counted from 1 across every book, completes.
    pub fn arm(&self, read: usize, action: Box<dyn Fn()>) {
        self.armed.borrow_mut().push((read, action));
    }
}

impl Hooks for Chunked {
    fn most_per_read(&self) -> usize {
        self.most
    }

    fn write_deadline(&self) -> Duration {
        self.write_deadline
    }

    fn traced(&self, trace: &Trace) {
        self.traces.borrow_mut().push(trace.clone());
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
