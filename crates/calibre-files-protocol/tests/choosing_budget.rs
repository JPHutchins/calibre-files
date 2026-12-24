// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Alone in its process, so that no other test's allocations are counted.

#![allow(clippy::unwrap_used)]

mod common;

use std::alloc::System;

use calibre_files_protocol::{Input, Lpath, MAX_LISTED, Millis, Output, Plan, Session};
use common::driver::{DEVICE_INFORMATION, initialization_info, plan, wire};
use common::listing::{OURS, count, listed};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const KEPT_BUDGET: usize = 32 * 1024 * 1024;
const DROPPED_BUDGET: usize = 4 * 1024;

/// `bytes` long, in the order in which they come.
fn name(index: u32, bytes: usize) -> String {
    format!(
        "{index:0digits$}.epub",
        digits = bytes.checked_sub(".epub".len()).unwrap()
    )
}

fn kept(bytes: usize) -> (Session, usize) {
    let asked = [
        initialization_info(),
        DEVICE_INFORMATION.to_owned(),
        count(MAX_LISTED.into()),
    ]
    .iter()
    .fold(
        Session::start(
            Plan {
                books: None,
                ..plan(&["a.epub"])
            },
            Millis(0),
        )
        .0,
        |session, reply| session.handle(Millis(10), Input::Received(&wire(reply))).0,
    );
    let region = Region::new(GLOBAL);
    let (read, outputs) = (0..MAX_LISTED).fold(
        (asked, Box::<[Output]>::default()),
        |(session, _), index| {
            session.handle(
                Millis(20),
                Input::Received(&wire(&listed(&name(index, bytes), OURS))),
            )
        },
    );
    assert!(outputs.contains(&Output::ListRead));
    drop(outputs);
    let change = region.change();
    (
        read,
        change
            .bytes_allocated
            .saturating_sub(change.bytes_deallocated),
    )
}

#[test]
fn the_longest_list_of_the_longest_names_is_kept_and_longer_names_are_not() {
    let (longest, bytes) = kept(Lpath::MAX_BYTES);
    assert!(bytes <= KEPT_BUDGET, "{bytes}");
    assert!(
        longest
            .listed(&Lpath::new(&name(MAX_LISTED - 1, Lpath::MAX_BYTES)).unwrap())
            .is_some()
    );
    drop(longest);
    let (_, bytes) = kept(Lpath::MAX_BYTES + 1);
    assert!(bytes <= DROPPED_BUDGET, "{bytes}");
}
