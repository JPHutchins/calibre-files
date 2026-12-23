// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used)]

use core::cell::RefCell;

use crate::Hooks;
use crate::trace::Trace;

#[derive(Default)]
struct Traced(RefCell<Vec<Trace>>);

impl Hooks for Traced {
    fn traced(&self, trace: &Trace) {
        self.0.borrow_mut().push(trace.clone());
    }
}

#[test]
fn a_book_and_a_link_that_fail_alike_are_told_apart() {
    use std::io::{Error, ErrorKind};

    use calibre_files_protocol::Input;

    use super::write::{Health, Unsent};
    use crate::Core;
    use crate::api::IoKind;
    use crate::trace::CoreTrace;

    for health in [Health::Sound, Health::Broken, Health::TimedOut] {
        for (unsent, expected) in [
            (
                Unsent::Book as fn(Error) -> Unsent,
                (health, Some(Input::StreamFailed)),
            ),
            (Unsent::Link, (Health::Broken, None)),
        ] {
            let core = Core::with_hooks(Traced::default());
            assert_eq!(
                unsent(ErrorKind::BrokenPipe.into()).told(&core, health),
                expected
            );
            assert_eq!(
                core.hooks().0.take(),
                [Trace::Core(CoreTrace::Io {
                    kind: IoKind::BrokenPipe
                })]
            );
        }
    }
}
