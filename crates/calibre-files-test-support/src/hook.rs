// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Book bytes in small reads, with an action armed on a chosen read or on a book's preparation, so
//! a test acts at an exact point without sleeping; and every trace, kept for the test to read.

use core::cell::{Cell, RefCell};
use core::time::Duration;
use std::rc::Rc;

use calibre_files_core::{Hooks, Trace};

/// At most `most` bytes per read, the armed actions run as reads and preparations complete, and
/// writes given `write_deadline` of no progress.
pub struct Chunked {
    most: usize,
    hooks: Rc<Reads>,
    write_deadline: Duration,
    traces: Rc<RefCell<Vec<Trace>>>,
}

/// Counts reads and preparations over the core's whole life, every session's, and runs each armed
/// action as its read completes, before its bytes are written, or as its preparation completes.
/// An action may arm another for a later read or preparation; one armed for a count already
/// reached never runs.
#[derive(Default)]
pub struct Reads {
    completed: Cell<usize>,
    armed: RefCell<Vec<Armed>>,
    prepared: Cell<usize>,
    armed_prepared: RefCell<Vec<Armed>>,
}

/// An action and the read, or the preparation, it waits for.
type Armed = (usize, Rc<dyn Fn()>);

impl Chunked {
    #[must_use]
    pub fn new(most: usize) -> Self {
        use calibre_files_core::WRITE_DEADLINE;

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
        self.armed.borrow_mut().push((read, Rc::from(action)));
    }

    /// Run `action` once the `book`th book, counted from 1 across every session, has been prepared,
    /// before the next is.
    pub fn arm_prepared(&self, book: usize, action: Box<dyn Fn()>) {
        self.armed_prepared
            .borrow_mut()
            .push((book, Rc::from(action)));
    }
}

impl Hooks for Chunked {
    fn most_per_read(&self) -> usize {
        self.most
    }

    fn write_deadline(&self) -> Duration {
        self.write_deadline
    }

    fn prepared(&self) {
        let book = self.hooks.prepared.get().saturating_add(1);
        self.hooks.prepared.set(book);
        for action in due(&self.hooks.armed_prepared, book) {
            action();
        }
    }

    fn traced(&self, trace: &Trace) {
        self.traces.borrow_mut().push(trace.clone());
    }

    fn read_completed(&self) {
        let read = self.hooks.completed.get().saturating_add(1);
        self.hooks.completed.set(read);
        for action in due(&self.hooks.armed, read) {
            action();
        }
    }
}

/// The actions armed for `at`, cloned out of the cell, so running them may arm more.
fn due(armed: &RefCell<Vec<Armed>>, at: usize) -> Vec<Rc<dyn Fn()>> {
    armed
        .borrow()
        .iter()
        .filter(|(when, _)| *when == at)
        .map(|(_, action)| Rc::clone(action))
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_action_may_arm_a_later_one_of_either_kind_but_not_a_passed_one() {
        use core::cell::Cell;
        use std::rc::Rc;

        use calibre_files_core::Hooks;

        use super::{Chunked, Reads};

        let chunked = Chunked::new(1);
        let hooks = chunked.hooks();
        let chained = |first: fn(&Reads, usize, Box<dyn Fn()>),
                       then: fn(&Reads, usize, Box<dyn Fn()>)| {
            let ran = Rc::new(Cell::new(0_u8));
            let (outer, counted) = (Rc::downgrade(&hooks), Rc::clone(&ran));
            first(
                &hooks,
                1,
                Box::new(move || {
                    let counted = Rc::clone(&counted);
                    if let Some(outer) = outer.upgrade() {
                        then(
                            &outer,
                            2,
                            Box::new(move || counted.set(counted.get().saturating_add(1))),
                        );
                    }
                }),
            );
            ran
        };
        let runs = [
            chained(Reads::arm_prepared, Reads::arm_prepared),
            chained(Reads::arm_prepared, Reads::arm),
            chained(Reads::arm, Reads::arm),
            chained(Reads::arm, Reads::arm_prepared),
        ];
        chunked.prepared();
        chunked.prepared();
        chunked.read_completed();
        chunked.read_completed();
        assert_eq!(
            runs.map(|ran| ran.get()),
            [1, 1, 1, 0],
            "two preparations, then two reads: each chain arms count 2 of its second kind, and \
             the one armed by a read for the second preparation, already past, never runs"
        );
    }
}
