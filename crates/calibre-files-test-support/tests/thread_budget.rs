// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! No test harness: the session runs on the process's main thread, as the CLI's does.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

#[cfg(target_os = "linux")]
fn main() {
    linux::two_books_stay_within_the_thread_budget();
    linux::validating_during_a_session_shares_its_helper();
    linux::marks_and_the_books_chosen_after_them_share_one_helper();
    linux::two_validations_share_one_helper();
    linux::a_stop_soon_ends_the_helper_of_a_long_read();
    println!("thread budget: ok");
}

#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
mod linux {
    use core::cell::{Cell, RefCell};
    use std::rc::Rc;

    use async_executor::LocalExecutor;

    use calibre_files_core::{
        Admission, BookFile, Core, HELPER_THREAD, ReportReason, StartSend, ValidateInputs,
    };
    use calibre_files_test_support::{Chunked, ReaderScript, session};
    use futures_lite::{StreamExt, future, stream};

    use super::common::{connect, listening, options, write_books};

    const LONG_BOOK: [u8; 2048] = [b'x'; 2048];
    const SMALL_READS: usize = 256;
    const READS: usize = 2 * LONG_BOOK.len() / SMALL_READS;
    const REACTOR: &str = "async-io";

    pub fn two_books_stay_within_the_thread_budget() {
        let main = main_thread();
        let reads: Rc<RefCell<Vec<Vec<Task>>>> = Rc::default();
        let ends: RefCell<Vec<Vec<Task>>> = RefCell::default();
        let dir = tempfile::tempdir().unwrap();
        let books = two_long_books(dir.path());
        let core = Core::with_hooks(sampling_reads(&reads));
        let observer = core.observe();
        let executor = LocalExecutor::new();
        let (report, received) = async_io::block_on(executor.run(future::zip(
            core.request(StartSend {
                books,
                options: options(Admission::Open),
            }),
            async {
                let port = listening(&observer).await;
                ends.borrow_mut().push(threads());
                let received = session(connect(port).await, &ReaderScript::default()).await;
                ends.borrow_mut().push(threads());
                received
            },
        )));
        assert_eq!(report.unwrap().reason, ReportReason::Completed);
        assert_eq!(received.unwrap().books.len(), 2);
        assert_reads_name_the_helper(&reads.borrow());
        let samples = merged(&reads, &ends);
        assert_eq!(
            samples.len(),
            READS + 2,
            "every read and both ends were sampled"
        );
        println!(
            "thread budget: {count} samples, peak {peak} threads",
            count = samples.len(),
            peak = samples.iter().map(Vec::len).max().unwrap_or(0)
        );
        let after = assert_within_budget(&samples, &main);
        println!("thread budget: after the session, {after:?}");
    }

    pub fn validating_during_a_session_shares_its_helper() {
        let main = main_thread();
        let reads: Rc<RefCell<Vec<Vec<Task>>>> = Rc::default();
        let validated: RefCell<Vec<Vec<Task>>> = RefCell::default();
        let dir = tempfile::tempdir().unwrap();
        let books = two_long_books(dir.path());
        let core = Core::with_hooks(sampling_reads(&reads));
        let observer = core.observe();
        let done = Cell::new(false);
        let listened = Cell::new(false);
        let (validations, (report, received)) = async_io::block_on(future::zip(
            validate_until(&core, &books, &done, &listened, &validated),
            future::zip(
                async {
                    let report = core
                        .request(StartSend {
                            books: books.clone(),
                            options: options(Admission::Open),
                        })
                        .await;
                    done.set(true);
                    report
                },
                async {
                    let port = listening(&observer).await;
                    listened.set(true);
                    session(connect(port).await, &ReaderScript::default()).await
                },
            ),
        ));
        assert_eq!(report.unwrap().reason, ReportReason::Completed);
        assert_eq!(received.unwrap().books.len(), 2);
        assert!(
            validations > 0,
            "a validation finished while the session listened"
        );
        assert_reads_name_the_helper(&reads.borrow());
        let samples = merged(&reads, &validated);
        println!(
            "thread budget: {validations} validations while the session listened, {count} samples",
            count = samples.len()
        );
        assert_within_budget(&samples, &main);
    }

    pub fn marks_and_the_books_chosen_after_them_share_one_helper() {
        use calibre_files_core::{EventKind, Listen, MarkBooks, SendChosen, SessionId};
        use calibre_files_test_support::session as reader;

        use crate::common::until;

        let session = SessionId(1);
        let main = main_thread();
        let reads: Rc<RefCell<Vec<Vec<Task>>>> = Rc::default();
        let marked: RefCell<Vec<Vec<Task>>> = RefCell::default();
        let dir = tempfile::tempdir().unwrap();
        let books = two_long_books(dir.path());
        let core = Core::with_hooks(sampling_reads(&reads));
        let observer = core.observe();
        let choose = async || {
            until(&observer, |kind| {
                (*kind == EventKind::ListRead).then_some(())
            })
            .await;
            for books in [books.clone(), books.clone()] {
                core.request(MarkBooks { session, books }).await.unwrap();
                marked.borrow_mut().push(threads());
            }
            core.request(SendChosen {
                session,
                books: books.clone(),
            })
            .await
            .unwrap();
        };
        let (report, _) = async_io::block_on(future::zip(
            core.request(Listen {
                options: options(Admission::Open),
            }),
            async {
                let link = connect(listening(&observer).await).await;
                future::zip(reader(link, &ReaderScript::default()), choose()).await
            },
        ));
        assert_eq!(report.unwrap().reason, ReportReason::Completed);
        assert_reads_name_the_helper(&reads.borrow());
        assert_within_budget(&merged(&reads, &marked), &main);
    }

    pub fn two_validations_share_one_helper() {
        let main = main_thread();
        let samples: RefCell<Vec<Vec<Task>>> = RefCell::default();
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..200)
            .map(|index| format!("Book {index} - Ann.txt"))
            .collect();
        let books = write_books(
            dir.path(),
            &names
                .iter()
                .map(|name| (name.as_str(), &LONG_BOOK[..]))
                .collect::<Vec<_>>(),
        );
        let core = Core::new();
        let done = Cell::new(false);
        let validate = || async {
            core.request(ValidateInputs {
                books: books.clone(),
            })
            .await
        };
        let ((first, second), sample_count) = async_io::block_on(future::zip(
            async {
                let both = future::zip(validate(), validate()).await;
                done.set(true);
                both
            },
            core::pin::pin!(
                stream::repeat(())
                    .take_while(|()| !done.get())
                    .then(|()| async {
                        future::yield_now().await;
                        samples.borrow_mut().push(threads());
                    })
            )
            .count(),
        ));
        assert!(first.is_ok() && second.is_ok());
        assert!(
            sample_count > 0,
            "the threads were sampled while both validations ran"
        );
        println!("thread budget: {sample_count} samples during two validations");
        assert_within_budget(&samples.borrow(), &main);
    }

    pub fn a_stop_soon_ends_the_helper_of_a_long_read() {
        use calibre_files_core::{Cancel, SessionId};

        const TERABYTE: u64 = 1 << 40;

        let main = main_thread();
        let dir = tempfile::tempdir().unwrap();
        let long = dir.path().join("Long - Ann.txt");
        std::fs::File::create(&long)
            .unwrap()
            .set_len(TERABYTE)
            .unwrap();
        let core = Core::new();
        let (report, reading) = async_io::block_on(future::zip(
            core.request(StartSend {
                books: Box::new([BookFile(long.to_str().unwrap().into())]),
                options: options(Admission::Open),
            }),
            async {
                async_io::Timer::after(core::time::Duration::from_millis(200)).await;
                let reading = threads();
                drop(core.request(Cancel {
                    session: SessionId(1),
                }));
                reading
            },
        ));
        assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
        assert!(
            reading.iter().any(|task| task.name == HELPER_THREAD),
            "{reading:?}"
        );
        let after = settled(&main);
        assert!(is_settled(&after, &main), "still reading: {after:?}");
    }

    fn two_long_books(dir: &std::path::Path) -> Box<[BookFile]> {
        write_books(
            dir,
            &[
                ("First - Ann.txt", &LONG_BOOK),
                ("Second - Bea.txt", &LONG_BOOK),
            ],
        )
    }

    /// How many finished while `listening`.
    async fn validate_until<H: calibre_files_core::Hooks>(
        core: &Core<H>,
        books: &[BookFile],
        done: &Cell<bool>,
        listening: &Cell<bool>,
        samples: &RefCell<Vec<Vec<Task>>>,
    ) -> usize {
        core::pin::pin!(
            stream::repeat(())
                .take_while(|()| !done.get())
                .then(|()| async {
                    assert!(
                        core.request(ValidateInputs {
                            books: books.into()
                        })
                        .await
                        .is_ok()
                    );
                    samples.borrow_mut().push(threads());
                    listening.get()
                })
                .filter(|while_listening| *while_listening)
        )
        .count()
        .await
    }

    /// Sampled after the helper ran each read.
    fn sampling_reads(samples: &Rc<RefCell<Vec<Vec<Task>>>>) -> Chunked {
        let chunked = Chunked::new(SMALL_READS);
        (1..=READS).for_each(|read| {
            let samples = Rc::clone(samples);
            chunked
                .hooks()
                .arm(read, Box::new(move || samples.borrow_mut().push(threads())));
        });
        chunked
    }

    fn merged(first: &RefCell<Vec<Vec<Task>>>, then: &RefCell<Vec<Vec<Task>>>) -> Vec<Vec<Task>> {
        first
            .borrow()
            .iter()
            .chain(then.borrow().iter())
            .cloned()
            .collect()
    }

    fn assert_reads_name_the_helper(reads: &[Vec<Task>]) {
        assert_eq!(reads.len(), READS, "every read was sampled");
        assert_eq!(
            reads
                .iter()
                .find(|sample| !sample.iter().any(|task| task.name == HELPER_THREAD)),
            None,
            "a helper that ran a read has named itself"
        );
    }

    fn assert_within_budget(samples: &[Vec<Task>], main: &Task) -> Vec<Task> {
        assert_eq!(
            samples.iter().find(|sample| !within_budget(sample, main)),
            None,
            "over budget"
        );
        let after = settled(main);
        assert!(
            is_settled(&after, main),
            "the helper ended with the last request that used it: {after:?}"
        );
        after
    }

    /// The reactor or the helper is perhaps not yet named and so still under the main thread's
    /// name, as both are spawned from it.
    fn within_budget(sample: &[Task], main: &Task) -> bool {
        let named = |name: &str| sample.iter().filter(|task| task.name == name).count();
        sample.contains(main)
            && sample.len() <= 3
            && named(REACTOR) <= 1
            && named(HELPER_THREAD) <= 1
            && sample.iter().all(|task| {
                [main.name.as_str(), REACTOR, HELPER_THREAD].contains(&task.name.as_str())
            })
    }

    fn is_settled(sample: &[Task], main: &Task) -> bool {
        sample.len() == 2 && sample.contains(main) && sample.iter().any(|task| task.name == REACTOR)
    }

    /// The threads once the last helper has left `/proc` and the reactor has named itself.
    fn settled(main: &Task) -> Vec<Task> {
        core::iter::once(())
            .chain(
                core::iter::repeat_with(|| {
                    std::thread::sleep(core::time::Duration::from_millis(10));
                })
                .take(499),
            )
            .map(|()| threads())
            .find(|now| is_settled(now, main))
            .unwrap_or_else(threads)
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Task {
        tid: u32,
        name: String,
    }

    fn main_thread() -> Task {
        threads()
            .into_iter()
            .find(|task| task.tid == std::process::id())
            .unwrap()
    }

    /// A thread that ends while it is read is left out.
    fn threads() -> Vec<Task> {
        std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|task| {
                let path = task.ok()?.path();
                Some(Task {
                    tid: path.file_name()?.to_str()?.parse().ok()?,
                    name: std::fs::read_to_string(path.join("comm"))
                        .ok()?
                        .trim()
                        .to_owned(),
                })
            })
            .collect()
    }
}
