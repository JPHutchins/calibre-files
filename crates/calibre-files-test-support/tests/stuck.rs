// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use core::cell::RefCell;
use core::future::Future;
use core::time::Duration;
use std::io;
use std::path::Path;
use std::rc::Rc;

use calibre_files_core::{
    Admission, Core, Event, Hooks, Observer, ReportReason, StartSend, Trace, ValidateInputs,
};
use calibre_files_test_support::{Chunked, Fifo, ReaderScript};
use common::{TEXT_BOOK, options, send_to_reader, write_books};
use futures_lite::future;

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

/// Long enough for the helper to be opening or reading the stuck file.
async fn once_stuck() {
    async_io::Timer::after(Duration::from_millis(200)).await;
}

type Traces = Rc<RefCell<Vec<Trace>>>;

fn tracing() -> (Core<Chunked>, Traces) {
    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let traces = chunked.traces();
    (Core::with_hooks(chunked), traces)
}

fn left(traces: &Traces) -> usize {
    use calibre_files_core::CoreTrace;

    traces
        .borrow()
        .iter()
        .filter(|trace| matches!(trace, Trace::Core(CoreTrace::HelperLeft)))
        .count()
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
        let stuck = Fifo::never_opens(&folder.path().join("Stuck - Cid.txt")).unwrap();
        let ready = write_books(
            folder.path(),
            &[
                ("First - Ann.txt", TEXT_BOOK),
                ("Last - Bea.txt", TEXT_BOOK),
            ],
        );
        let (core, traces) = tracing();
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
            left(&traces),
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
        let stuck = Fifo::never_opens(&folder.path().join("Stuck - Cid.txt")).unwrap();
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
        let stuck = Fifo::never_opens(&folder.path().join("Stuck - Cid.txt")).unwrap();
        let (core, traces) = tracing();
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
        assert_eq!(left(&traces), 1);
    });
}

#[test]
fn a_stuck_check_dropped_before_its_session_holds_up_nothing_after_it() {
    in_time(|| {
        let folder = tempfile::tempdir().unwrap();
        let stuck = Fifo::never_opens(&folder.path().join("Stuck - Cid.txt")).unwrap();
        let ready = write_books(folder.path(), &[("Ready - Ann.txt", TEXT_BOOK)]);
        let (core, traces) = tracing();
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
        assert_eq!(left(&traces), 1);
    });
}

async fn sent_to_a_reader<T>(
    observer: &Observer<Event>,
    path: &Path,
    replaced: fn(&Path) -> io::Result<Fifo>,
    then: impl Future<Output = T>,
) -> (Fifo, T) {
    use calibre_files_test_support::session;
    use common::{connect, listening};

    let port = listening(observer).await;
    std::fs::remove_file(path).unwrap();
    let stuck = replaced(path).unwrap();
    let reader = async {
        drop(session(connect(port).await, &ReaderScript::default()).await);
        future::pending().await
    };
    (stuck, future::or(reader, then).await)
}

fn stops_partway(path: &Path) -> io::Result<Fifo> {
    Fifo::stops_after(path, b"Plain")
}

async fn until_traced(traces: &Traces, wanted: fn(&Trace) -> bool) {
    use futures_lite::{StreamExt, stream};

    core::pin::pin!(
        stream::repeat_with(|| traces.borrow().iter().any(wanted)).then(|traced| async move {
            async_io::Timer::after(Duration::from_millis(1)).await;
            traced
        })
    )
    .find(|traced| *traced)
    .await;
}

fn a_chunk_is_written(trace: &Trace) -> bool {
    use calibre_files_core::CoreTrace;

    matches!(trace, Trace::Core(CoreTrace::ChunkWritten { .. }))
}

fn a_book_is_streamed(trace: &Trace) -> bool {
    use calibre_files_protocol::{Phase, ProtocolTrace};

    matches!(
        trace,
        Trace::Protocol(ProtocolTrace::PhaseChanged {
            to: Phase::Streaming,
            ..
        })
    )
}

#[rstest::rstest]
#[case::reading_it(stops_partway, a_chunk_is_written)]
#[case::opening_it(Fifo::never_opens, a_book_is_streamed)]
fn a_session_dropped_while_the_file_it_sends_is_stuck_holds_up_nothing_after_it(
    #[case] replaced: fn(&Path) -> io::Result<Fifo>,
    #[case] waits: fn(&Trace) -> bool,
) {
    in_time(move || {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Stuck - Cid.txt");
        let (core, traces) = tracing();
        let observer = core.observe();
        let mut session = core.request(StartSend {
            books: write_books(folder.path(), &[("Stuck - Cid.txt", TEXT_BOOK)]),
            options: options(Admission::Open),
        });
        let _stuck = async_io::block_on(future::or(
            async { panic!("the session ended: {:?}", (&mut session).await) },
            sent_to_a_reader(&observer, &path, replaced, async {
                until_traced(&traces, waits).await;
                once_stuck().await;
            }),
        ));
        drop(session);
        delivers(&core, folder.path());
        assert_eq!(left(&traces), 1);
    });
}

fn is_io(trace: &Trace) -> bool {
    use calibre_files_core::CoreTrace;

    matches!(trace, Trace::Core(CoreTrace::Io { .. }))
}

#[rstest::rstest]
#[case::reading_it(stops_partway, a_chunk_is_written)]
#[case::opening_it(Fifo::never_opens, a_book_is_streamed)]
fn a_second_stop_ends_a_send_whose_file_is_stuck_and_the_next_one_still_delivers(
    #[case] replaced: fn(&Path) -> io::Result<Fifo>,
    #[case] waits: fn(&Trace) -> bool,
) {
    use calibre_files_core::{BookOutcome, Cancel, EventKind, Fate, SessionId, Stopped};
    use common::events;

    in_time(move || {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Stuck - Cid.txt");
        let (core, traces) = tracing();
        let observer = core.observe();
        let stop = || {
            core.request(Cancel {
                session: SessionId(1),
            })
        };
        let (report, (_stuck, (first_waits, answers))) = async_io::block_on(future::zip(
            core.request(StartSend {
                books: write_books(
                    folder.path(),
                    &[
                        ("Stuck - Cid.txt", TEXT_BOOK),
                        ("Last - Bea.txt", TEXT_BOOK),
                    ],
                ),
                options: options(Admission::Open),
            }),
            sent_to_a_reader(&observer, &path, replaced, async {
                until_traced(&traces, waits).await;
                let mut first = stop();
                once_stuck().await;
                let first_waits = future::poll_once(&mut first).await.is_none();
                (first_waits, future::zip(first, stop()).await)
            }),
        ));
        assert!(first_waits, "the first stop waits for the book");
        assert_eq!(answers, (Ok(Stopped::Aborted), Ok(Stopped::Aborted)));
        let report = report.unwrap();
        assert_eq!(report.reason, ReportReason::Aborted);
        assert_eq!(
            report
                .books
                .iter()
                .map(|book| book.outcome.clone())
                .collect::<Vec<_>>(),
            [Fate::PossiblyPartial, Fate::NotSent].map(BookOutcome::Sent)
        );
        assert!(!traces.borrow().iter().any(is_io), "{traces:?}");
        assert_eq!(
            async_io::block_on(events(&observer))
                .iter()
                .filter(|kind| matches!(kind, EventKind::BookStarted { .. }))
                .count(),
            1
        );
        delivers(&core, folder.path());
        assert_eq!(left(&traces), 1);
    });
}

/// The book is closed as the session ends, so whether the close is done by then differs from one
/// send to the next.
#[test]
fn sends_whose_book_was_cut_short_leave_no_thread() {
    use calibre_files_core::BookFile;
    use calibre_files_test_support::session;
    use common::{connect, listening};

    in_time(|| {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Cut - Eve.txt");
        let file = std::fs::File::create(&path).unwrap();
        let (core, traces) = tracing();
        let ends = || {
            file.set_len(4096).unwrap();
            let observer = core.observe();
            let (report, received) = async_io::block_on(future::zip(
                core.request(StartSend {
                    books: Box::new([BookFile(path.to_str().unwrap().into())]),
                    options: options(Admission::Open),
                }),
                async {
                    let port = listening(&observer).await;
                    file.set_len(1).unwrap();
                    session(connect(port).await, &ReaderScript::default()).await
                },
            ));
            assert!(matches!(report.unwrap().reason, ReportReason::Failed(_)));
            assert!(received.is_err(), "the book was cut short");
        };
        (0..200).for_each(|_| ends());
        assert_eq!(left(&traces), 0);
    });
}
