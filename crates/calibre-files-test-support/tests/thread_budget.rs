// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A two-book session never runs more threads than the main thread, the reactor and one blocking
//! helper. No test harness: the session runs on the process's main thread, as the CLI's does.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

#[cfg(target_os = "linux")]
fn main() {
    linux::two_books_stay_within_the_thread_budget();
    println!("thread budget: ok");
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
mod linux {
    use core::cell::RefCell;
    use std::rc::Rc;

    use async_executor::LocalExecutor;
    use calibre_files_core::{Admission, Core, Files, ReportReason, StartSend};
    use calibre_files_test_support::{Chunked, ReaderScript, session};
    use futures_lite::future;

    use super::common::{connect, listening, options, write_books};

    const LONG_BOOK: [u8; 2048] = [b'x'; 2048];
    const SMALL_READS: usize = 256;
    const READS: usize = 2 * LONG_BOOK.len() / SMALL_READS;

    /// The process's threads by name, from `/proc/self/task/*/comm`.
    fn threads() -> Vec<String> {
        std::fs::read_dir("/proc/self/task")
            .unwrap()
            .map(|task| {
                std::fs::read_to_string(task.unwrap().path().join("comm"))
                    .unwrap()
                    .trim()
                    .to_owned()
            })
            .collect()
    }

    fn within_budget(sample: &[String], main: &str) -> bool {
        let helpers = sample
            .iter()
            .filter(|name| name.starts_with("blocking"))
            .count();
        sample.len() <= 3
            && helpers <= 1
            && sample
                .iter()
                .all(|name| name == main || name == "async-io" || name.starts_with("blocking"))
    }

    pub fn two_books_stay_within_the_thread_budget() {
        let main = threads().into_iter().next().unwrap();
        let samples: Rc<RefCell<Vec<Vec<String>>>> = Rc::default();
        let dir = tempfile::tempdir().unwrap();
        let books = write_books(
            dir.path(),
            &[
                ("First - Ann.txt", &LONG_BOOK),
                ("Second - Bea.txt", &LONG_BOOK),
            ],
        );
        let chunked = Chunked::new(Files, SMALL_READS);
        (1..=READS).for_each(|read| {
            let samples = Rc::clone(&samples);
            chunked
                .hooks()
                .arm(read, Box::new(move || samples.borrow_mut().push(threads())));
        });
        let core = Core::with_books(chunked);
        let observer = core.observe();
        let executor = LocalExecutor::new();
        let (report, received) = async_io::block_on(executor.run(future::zip(
            core.request(StartSend {
                books,
                options: options(Admission::Open),
            }),
            async {
                let port = listening(&observer).await;
                samples.borrow_mut().push(threads());
                let received = session(connect(port).await, &ReaderScript::default()).await;
                samples.borrow_mut().push(threads());
                received
            },
        )));
        assert_eq!(report.unwrap().reason, ReportReason::Completed);
        assert_eq!(received.unwrap().books.len(), 2);
        let samples = samples.borrow();
        assert_eq!(
            samples.len(),
            READS + 2,
            "every read and both ends were sampled"
        );
        let peak = samples.iter().map(Vec::len).max().unwrap_or(0);
        let names: std::collections::BTreeSet<&str> =
            samples.iter().flatten().map(String::as_str).collect();
        println!(
            "thread budget: {} samples, peak {peak} threads, names {names:?}",
            samples.len()
        );
        samples
            .iter()
            .for_each(|sample| assert!(within_budget(sample, &main), "over budget: {sample:?}"));
    }
}
