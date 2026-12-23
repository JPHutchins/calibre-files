// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Alone in its process, so that no other test's allocations are counted.

#![allow(clippy::unwrap_used)]

mod common;

use std::alloc::System;

use calibre_files_protocol::{Input, MAX_LISTED, Millis, Output, Plan, Replacement, Session};
use common::driver::{DEVICE_INFORMATION, initialization_info, plan, wire};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const KEPT_BUDGET: usize = 4 * 1024;

#[test]
fn nothing_of_a_list_of_the_most_books_is_kept_while_it_is_read() {
    let count = format!(r#"[0,{{"count":{MAX_LISTED}}}]"#);
    let entry = wire(&format!(
        r#"[0,{{"uuid":"{uuid}","lpath":"{lpath}"}}]"#,
        uuid = "u".repeat(1_000),
        lpath = "l".repeat(1_000)
    ));
    let (session, _) = Session::start(
        Plan {
            replacement: Replacement::Never,
            ..plan(&["a.epub"])
        },
        Millis(0),
    );
    let asked = [initialization_info(), DEVICE_INFORMATION.to_owned(), count]
        .iter()
        .fold(session, |session, reply| {
            session.handle(Millis(10), Input::Received(&wire(reply))).0
        });
    let region = Region::new(GLOBAL);
    let read = (1..MAX_LISTED).fold(asked, |session, _| {
        session.handle(Millis(20), Input::Received(&entry)).0
    });
    let change = region.change();
    let kept = change
        .bytes_allocated
        .saturating_sub(change.bytes_deallocated);
    assert!(kept <= KEPT_BUDGET, "{kept}");
    let (_, outputs) = read.handle(Millis(30), Input::Received(&entry));
    assert!(
        outputs
            .iter()
            .any(|output| matches!(output, Output::OnReader(_)))
    );
}
