// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Alone in its process, so that no other test's allocations are counted.

#![allow(clippy::unwrap_used)]

use std::alloc::System;

use calibre_files_frontend::MOST_OFFER_BYTES;
use stats_alloc::{INSTRUMENTED_SYSTEM, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const BUDGET: usize = MOST_OFFER_BYTES + 64 * 1024;

#[test]
fn the_largest_offer_takes_little_more_memory_than_its_paths() {
    use calibre_files_core::BookFile;
    use calibre_files_frontend::{MOST_HANDED, Offer, Written};
    use stats_alloc::Region;

    let offer = |length: usize| {
        let root = if cfg!(windows) { "C:/" } else { "/" };
        let path = format!("{root}{name}.epub", name = "x".repeat(length));
        serde_json::to_vec(&Offer {
            id: 1,
            books: vec![BookFile(path.into()); MOST_HANDED].into(),
        })
        .unwrap()
    };
    let longest = MOST_OFFER_BYTES.saturating_sub(offer(0).len()) / MOST_HANDED;
    let json = offer(longest);
    assert!(json.len() > MOST_OFFER_BYTES - MOST_HANDED);
    let region = Region::new(GLOBAL);
    assert!(Offer::read(&json).is_some());
    let allocated = region.change().bytes_allocated;
    assert!(allocated <= BUDGET, "{allocated}");
}
