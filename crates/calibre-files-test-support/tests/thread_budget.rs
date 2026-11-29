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
    use std::collections::BTreeSet;

    use calibre_files_core::{Admission, Core, HELPER_THREAD, ReportReason, StartSend};
    use calibre_files_test_support::{Chunked, ReaderScript, session};
    use futures_lite::future;

    use super::common::{connect, listening, options, write_books};

    const LONG_BOOK: [u8; 2048] = [b'x'; 2048];
    const SMALL_READS: usize = 256;
    const READS: usize = 2 * LONG_BOOK.len() / SMALL_READS;

    /// The process's threads by name, from `/proc/self/task/*/comm`; one that ends while it is
    /// read is left out.
    fn threads() -> Vec<String> {
        std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
            .map(|comm| comm.trim().to_owned())
            .collect()
    }

    /// The threads once an ended helper has left `/proc` too.
    fn settled() -> Vec<String> {
        core::iter::once(())
            .chain(
                core::iter::repeat_with(|| {
                    std::thread::sleep(core::time::Duration::from_millis(10));
                })
                .take(499),
            )
            .map(|()| threads())
            .find(|now| !now.iter().any(|name| name == HELPER_THREAD))
            .unwrap_or_else(threads)
    }

    /// The main thread and the reactor, with the session's one helper while the session lives.
    fn within_budget(sample: &[String], main: &str) -> bool {
        let names: BTreeSet<&str> = sample.iter().map(String::as_str).collect();
        names.len() == sample.len()
            && (names == BTreeSet::from([main, "async-io", HELPER_THREAD])
                || names == BTreeSet::from([main, "async-io"]))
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
        let chunked = Chunked::new(SMALL_READS);
        (1..=READS).for_each(|read| {
            let samples = Rc::clone(&samples);
            chunked
                .hooks()
                .arm(read, Box::new(move || samples.borrow_mut().push(threads())));
        });
        let core = Core::with_hooks(chunked);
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
        let names: BTreeSet<&str> = samples.iter().flatten().map(String::as_str).collect();
        println!(
            "thread budget: {count} samples, peak {peak} threads, names {names:?}",
            count = samples.len()
        );
        samples
            .iter()
            .for_each(|sample| assert!(within_budget(sample, &main), "over budget: {sample:?}"));
        let after = settled();
        assert_eq!(
            after.iter().map(String::as_str).collect::<BTreeSet<_>>(),
            BTreeSet::from([main.as_str(), "async-io"]),
            "the helper ended with the session"
        );
        println!("thread budget: after the session, {after:?}");
    }
}
