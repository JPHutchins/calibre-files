// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The shipped binary's threads while it sends: its main thread, the reactor and the core's one
//! helper, and nothing else; a credential store, the log writer or Ctrl+C adds none. A thread
//! names itself once it runs, so each is judged by the last name it was seen with, and one only
//! ever seen with the main thread's name, caught before it named itself, still counts against
//! the budget.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};

use calibre_files_core::HELPER_THREAD;
use calibre_files_test_support::{ReaderScript, Trickle, session};

static BOOK: [u8; 64 * 1024] = [b'x'; 64 * 1024];

/// The main thread's name, which a new thread carries until it names itself.
const MAIN: &str = "calibre-files";

/// The child's threads, each by its id and name, from `/proc/<pid>/task/<tid>/comm`; one that
/// ends while it is read is left out.
fn threads(pid: u32) -> Vec<(u64, String)> {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .into_iter()
        .flatten()
        .filter_map(|task| {
            let path = task.ok()?.path();
            let tid = path.file_name()?.to_str()?.parse().ok()?;
            let name = std::fs::read_to_string(path.join("comm")).ok()?;
            Some((tid, name.trim().to_owned()))
        })
        .collect()
}

#[test]
fn a_send_runs_on_the_main_thread_the_reactor_and_one_helper() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Long - Book.txt"), BOOK).unwrap();
    let port = common::free_port();
    let mut child = common::command(folder.path(), None)
        .args([
            "send",
            "--yes",
            "--no-discovery",
            "--port",
            &port.to_string(),
        ])
        .arg("Long - Book.txt")
        .spawn()
        .unwrap();
    let pid = child.id();
    let reader = std::thread::spawn(move || {
        async_io::block_on(async {
            let script = ReaderScript {
                trickles_on_book: Some(Trickle {
                    piece: 4096,
                    gap: Duration::from_millis(25),
                }),
                ..ReaderScript::default()
            };
            session(common::connect_once_listening(port).await, &script).await
        })
    });
    let samples: Vec<Vec<(u64, String)>> = core::iter::from_fn(|| {
        std::thread::sleep(Duration::from_millis(5));
        child.try_wait().unwrap().is_none().then(|| threads(pid))
    })
    .filter(|sample| !sample.is_empty())
    .collect();
    let received = reader.join().unwrap().unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(received.books.len(), 1);
    let last_name_of: BTreeMap<u64, &str> = samples
        .iter()
        .flatten()
        .map(|(tid, name)| (*tid, name.as_str()))
        .collect();
    let seen: BTreeSet<&str> = last_name_of.values().copied().collect();
    let unnamed = last_name_of
        .iter()
        .filter(|(tid, name)| **tid != u64::from(pid) && **name == MAIN)
        .count();
    println!(
        "{count} samples, peak {peak} threads, {threads} threads in all, named {seen:?}, \
         {unnamed} only ever seen before naming itself",
        count = samples.len(),
        peak = samples.iter().map(Vec::len).max().unwrap_or(0),
        threads = last_name_of.len()
    );
    assert!(
        seen.contains(HELPER_THREAD),
        "no sample caught the session's helper: {last_name_of:?}"
    );
    let main = u64::from(pid);
    for sample in &samples {
        let others: Vec<&str> = sample
            .iter()
            .filter(|(tid, _)| *tid != main)
            .map(|(tid, _)| last_name_of[tid])
            .collect();
        let named: BTreeSet<&str> = others
            .iter()
            .copied()
            .filter(|name| *name != MAIN)
            .collect();
        assert!(
            sample.iter().any(|(tid, _)| *tid == main) && sample.len() <= 3,
            "over budget: {sample:?}"
        );
        assert_eq!(
            named.len(),
            others.iter().filter(|name| **name != MAIN).count(),
            "two threads at once share their name: {sample:?}"
        );
        assert!(
            named.is_subset(&BTreeSet::from(["async-io", HELPER_THREAD])),
            "a thread outside the budget: {sample:?}"
        );
    }
}
