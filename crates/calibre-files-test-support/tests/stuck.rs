// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A FIFO that nobody writes to stands in for a file on a drive that no longer answers: opening it
//! doesn't return.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use core::time::Duration;
use std::path::{Path, PathBuf};

use calibre_files_core::{
    Admission, BookFile, Core, Hooks, ReportReason, StartSend, ValidateInputs,
};
use calibre_files_test_support::{Chunked, ReaderScript};
use common::{TEXT_BOOK, options, send_to_reader, write_books};
use futures_lite::future;

struct Fifo(PathBuf);

impl Fifo {
    fn new(folder: &Path) -> Self {
        use rustix::fs::{CWD, Mode, mkfifoat};

        let path = folder.join("Stuck - Cid.txt");
        mkfifoat(CWD, &path, Mode::RUSR | Mode::WUSR).unwrap();
        Self(path)
    }

    fn book(&self) -> BookFile {
        BookFile(self.0.to_str().unwrap().into())
    }
}

/// Lets go of a thread still opening it.
impl Drop for Fifo {
    fn drop(&mut self) {
        use rustix::fs::{Mode, OFlags, open};

        drop(open(
            &self.0,
            OFlags::WRONLY | OFlags::NONBLOCK,
            Mode::empty(),
        ));
    }
}

/// On a thread of its own, so that a test that blocks fails instead.
fn in_time(test: impl FnOnce() + Send + 'static) {
    let (done, finished) = std::sync::mpsc::channel();
    let running = std::thread::spawn(move || {
        test();
        done.send(()).unwrap();
    });
    if finished.recv_timeout(Duration::from_secs(20))
        == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    {
        panic!("still blocked by the stuck file");
    }
    running.join().unwrap();
}

/// Long enough for the helper to be opening the stuck file.
async fn once_stuck() {
    async_io::Timer::after(Duration::from_millis(200)).await;
}

fn tracing() -> (Core<Chunked>, impl Fn() -> usize) {
    use calibre_files_core::{CoreTrace, Trace};

    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let traces = chunked.traces();
    (Core::with_hooks(chunked), move || {
        traces
            .borrow()
            .iter()
            .filter(|trace| matches!(trace, Trace::Core(CoreTrace::HelperLeft)))
            .count()
    })
}

fn delivers<H: Hooks>(core: &Core<H>, folder: &Path) {
    let (report, received) = send_to_reader(
        core,
        StartSend {
            books: write_books(folder, &[("Next - Dee.txt", TEXT_BOOK)]),
            options: options(Admission::Open),
        },
        &ReaderScript::default(),
    );
    assert_eq!(report.unwrap().reason, ReportReason::Completed);
    assert_eq!(received.unwrap().books.len(), 1);
}

#[test]
fn a_stop_ends_a_stuck_session_and_the_next_one_still_delivers() {
    use calibre_files_core::{BookOutcome, Cancel, Fate, SessionId};

    in_time(|| {
        let folder = tempfile::tempdir().unwrap();
        let stuck = Fifo::new(folder.path());
        let ready = write_books(
            folder.path(),
            &[
                ("First - Ann.txt", TEXT_BOOK),
                ("Last - Bea.txt", TEXT_BOOK),
            ],
        );
        let (core, left) = tracing();
        let mut checking = core.request(ValidateInputs {
            books: ready.clone(),
        });
        let (report, waits) = async_io::block_on(future::zip(
            core.request(StartSend {
                books: Box::new([ready[0].clone(), stuck.book(), ready[1].clone()]),
                options: options(Admission::Open),
            }),
            async {
                once_stuck().await;
                let waits = future::poll_once(&mut checking).await.is_none();
                drop(core.request(Cancel {
                    session: SessionId(1),
                }));
                waits
            },
        ));
        let report = report.unwrap();
        assert_eq!(report.reason, ReportReason::Cancelled);
        assert_eq!(
            report
                .books
                .iter()
                .map(|book| (book.lpath.is_some(), book.outcome.clone()))
                .collect::<Vec<_>>(),
            [true, false, false].map(|read| (read, BookOutcome::Sent(Fate::NotSent)))
        );
        assert!(waits, "the check shares the stuck helper, and still has it");
        delivers(&core, folder.path());
        drop(checking);
        assert_eq!(
            left(),
            1,
            "the check held the same one, and the session that delivered joined its own"
        );
    });
}

#[test]
fn a_second_stop_while_a_file_never_opens_changes_nothing_and_both_are_answered() {
    use calibre_files_core::{BookOutcome, Cancel, Fate, SessionId, Stopped};

    in_time(|| {
        let folder = tempfile::tempdir().unwrap();
        let stuck = Fifo::new(folder.path());
        let core = Core::new();
        let stop = || {
            core.request(Cancel {
                session: SessionId(1),
            })
        };
        let (report, answers) = async_io::block_on(future::zip(
            core.request(StartSend {
                books: Box::new([stuck.book()]),
                options: options(Admission::Open),
            }),
            async {
                once_stuck().await;
                future::zip(stop(), stop()).await
            },
        ));
        let report = report.unwrap();
        assert_eq!(report.reason, ReportReason::Cancelled);
        assert_eq!(
            report
                .books
                .iter()
                .map(|book| &book.outcome)
                .collect::<Vec<_>>(),
            [&BookOutcome::Sent(Fate::NotSent)]
        );
        assert_eq!(answers, (Ok(Stopped::Cancelled), Ok(Stopped::Cancelled)));
    });
}

#[test]
fn a_check_dropped_while_the_helper_is_stuck_is_let_go_of() {
    in_time(|| {
        let folder = tempfile::tempdir().unwrap();
        let stuck = Fifo::new(folder.path());
        let (core, left) = tracing();
        let mut session = core.request(StartSend {
            books: Box::new([stuck.book()]),
            options: options(Admission::Open),
        });
        let mut checking = core.request(ValidateInputs {
            books: write_books(folder.path(), &[("Ready - Ann.txt", TEXT_BOOK)]),
        });
        async_io::block_on(async {
            assert!(future::poll_once(&mut session).await.is_none());
            once_stuck().await;
            assert!(future::poll_once(&mut checking).await.is_none());
        });
        drop(session);
        drop(checking);
        delivers(&core, folder.path());
        assert_eq!(left(), 1);
    });
}

#[test]
fn a_stuck_check_dropped_before_its_session_holds_up_nothing_after_it() {
    in_time(|| {
        let folder = tempfile::tempdir().unwrap();
        let stuck = Fifo::new(folder.path());
        let ready = write_books(folder.path(), &[("Ready - Ann.txt", TEXT_BOOK)]);
        let (core, left) = tracing();
        let mut session = core.request(StartSend {
            books: Box::new([stuck.book()]),
            options: options(Admission::Open),
        });
        let mut checking = core.request(ValidateInputs {
            books: ready.clone(),
        });
        async_io::block_on(async {
            assert!(future::poll_once(&mut session).await.is_none());
            once_stuck().await;
            assert!(future::poll_once(&mut checking).await.is_none());
        });
        drop(checking);
        assert!(async_io::block_on(core.request(ValidateInputs { books: ready })).is_ok());
        drop(session);
        delivers(&core, folder.path());
        assert_eq!(left(), 1);
    });
}
