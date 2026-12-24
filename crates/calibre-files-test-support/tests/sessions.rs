// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::rc::Rc;

use calibre_files_core::{
    Admission, BookOutcome, Cancel, ConfirmDevice, Confirmation, Core, EventKind, IoKind,
    Milliseconds, ReportReason, SessionId, SessionReport, StartSend, Stopped, Trace,
};
use calibre_files_protocol::{DeclineReason, Fate, Password};
use calibre_files_test_support::{Chunked, Ending, ReaderError, ReaderScript, WireError, session};
use common::{
    TEXT_BOOK, connect, events, listening, options, outcomes, send_to_reader, until, write_books,
};
use futures_lite::future;
use sha2::{Digest, Sha256};

/// Large enough to stream in several of the hook's small reads.
const LONG_BOOK: [u8; 2048] = [b'x'; 2048];
const SMALL_READS: usize = 256;

fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

#[test]
fn one_book_is_delivered_and_the_reader_ejected() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Plain Book - Ada Author.txt", TEXT_BOOK)]);
    let (report, received) = send_to_reader(
        &Core::new(),
        StartSend {
            books,
            options: options(Admission::Open),
        },
        &ReaderScript::default(),
    );
    let (report, received) = (report.unwrap(), received.unwrap());
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(outcomes(&report), [BookOutcome::Sent(Fate::Delivered)]);
    assert_eq!(received.ending, Ending::Ejected);
    assert_eq!(received.books.len(), 1);
    assert_eq!(received.books[0].sha256, sha256(TEXT_BOOK));
    assert_eq!(&*received.books[0].metadata.title, "Plain Book");
    assert_eq!(
        &*received.books[0].metadata.lpath,
        "Plain Book - Ada Author.txt"
    );
}

#[test]
fn two_books_go_in_order_with_an_unreadable_one_reported_between() {
    let dir = tempfile::tempdir().unwrap();
    let written = write_books(
        dir.path(),
        &[
            ("First - Ann.txt", TEXT_BOOK),
            ("Second - Bea.txt", &LONG_BOOK),
        ],
    );
    let books = [
        written[0].clone(),
        calibre_files_core::BookFile(dir.path().join("missing.txt").to_str().unwrap().into()),
        written[1].clone(),
    ];
    let (report, received) = send_to_reader(
        &Core::new(),
        StartSend {
            books: books.into(),
            options: options(Admission::Open),
        },
        &ReaderScript::default(),
    );
    let (report, received) = (report.unwrap(), received.unwrap());
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(
        outcomes(&report),
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::Unreadable(calibre_files_core::IoKind::NotFound),
            BookOutcome::Sent(Fate::Delivered),
        ]
    );
    assert_eq!(
        received
            .books
            .iter()
            .map(|book| (book.this_book, book.total_books, book.sha256))
            .collect::<Vec<_>>(),
        [(0, 2, sha256(TEXT_BOOK)), (1, 2, sha256(&LONG_BOOK))]
    );
}

#[test]
fn a_refused_book_is_skipped_and_the_session_continues() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(
        dir.path(),
        &[
            ("Refused - Ann.txt", TEXT_BOOK),
            ("Kept - Bea.txt", TEXT_BOOK),
        ],
    );
    let (report, received) = send_to_reader(
        &Core::new(),
        StartSend {
            books,
            options: options(Admission::Open),
        },
        &ReaderScript {
            refused: Box::new(["Refused - Ann.txt".into()]),
            ..ReaderScript::default()
        },
    );
    let (report, received) = (report.unwrap(), received.unwrap());
    assert_eq!(report.reason, ReportReason::Completed);
    assert!(matches!(
        outcomes(&report)[..],
        [
            BookOutcome::Sent(Fate::Refused { .. }),
            BookOutcome::Sent(Fate::Delivered)
        ]
    ));
    assert_eq!(received.books.len(), 1);
}

#[test]
fn the_right_password_admits_the_reader() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Locked - Ann.txt", TEXT_BOOK)]);
    let (report, received) = send_to_reader(
        &Core::new(),
        StartSend {
            books,
            options: options(Admission::Password(
                Password::new("oracle-password").unwrap(),
            )),
        },
        &ReaderScript {
            password: Some("oracle-password".into()),
            ..ReaderScript::default()
        },
    );
    assert_eq!(report.unwrap().reason, ReportReason::Completed);
    assert_eq!(received.unwrap().books.len(), 1);
}

#[test]
fn a_wrong_password_is_told_and_counted_and_the_session_keeps_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Locked - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, (received, seen)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: calibre_files_core::SendOptions {
                connect_timeout: Milliseconds(1_000),
                ..options(Admission::Password(
                    Password::new("oracle-password").unwrap(),
                ))
            },
        }),
        async {
            let port = listening(&observer).await;
            let received = session(
                connect(port).await,
                &ReaderScript {
                    password: Some("not-the-password".into()),
                    ..ReaderScript::default()
                },
            )
            .await;
            (received, events(&observer).await)
        },
    ));
    let report = report.unwrap();
    assert_eq!(report.reason, ReportReason::NoDevice);
    assert_eq!(report.attempts, 1);
    assert_eq!(outcomes(&report), [BookOutcome::Sent(Fate::NotSent)]);
    let received = received.unwrap();
    assert_eq!(&*received.messages, [Box::<str>::from("Invalid password")]);
    assert_eq!(received.ending, Ending::Closed);
    assert!(seen.iter().any(|kind| matches!(
        kind,
        EventKind::AttemptEnded {
            reason: calibre_files_core::AttemptFailure::Handshake(
                calibre_files_protocol::HandshakeFailure::PasswordMismatch
            ),
            ..
        }
    )));
}

fn asked(kind: &EventKind) -> Option<()> {
    matches!(kind, EventKind::ConfirmationRequested { .. }).then_some(())
}

fn confirmed_session(
    accept: bool,
) -> (
    calibre_files_core::SessionReport,
    calibre_files_test_support::Received,
    Confirmation,
) {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Asked - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, (received, confirmation)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Confirm {
                timeout: Milliseconds(30_000),
            }),
        }),
        async {
            let port = listening(&observer).await;
            future::zip(
                session(connect(port).await, &ReaderScript::default()),
                async {
                    until(&observer, asked).await;
                    core.request(ConfirmDevice {
                        session: SessionId(1),
                        accept,
                    })
                    .await
                    .unwrap()
                },
            )
            .await
        },
    ));
    (report.unwrap(), received.unwrap(), confirmation)
}

#[test]
fn a_confirmed_device_gets_its_books() {
    let (report, received, confirmation) = confirmed_session(true);
    assert_eq!(confirmation, Confirmation::Confirmed);
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(received.books.len(), 1);
    assert_eq!(received.ending, Ending::Ejected);
}

#[test]
fn a_declined_device_is_ejected_with_nothing_sent() {
    let (report, received, confirmation) = confirmed_session(false);
    assert_eq!(confirmation, Confirmation::Rejected);
    assert_eq!(report.reason, ReportReason::Declined(DeclineReason::User));
    assert_eq!(outcomes(&report), [BookOutcome::Sent(Fate::NotSent)]);
    assert!(received.books.is_empty());
    assert_eq!(received.ending, Ending::Ejected);
}

#[test]
fn a_cancel_before_any_reader_ends_the_session_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Waiting - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, stopped) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            listening(&observer).await;
            core.request(Cancel {
                session: SessionId(1),
            })
            .await
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert_eq!(stopped, Ok(Stopped::Cancelled));
}

#[test]
fn a_second_cancel_aborts_and_the_first_resolves_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Asked - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, (received, (first, second))) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Confirm {
                timeout: Milliseconds(30_000),
            }),
        }),
        async {
            let port = listening(&observer).await;
            future::zip(
                session(connect(port).await, &ReaderScript::default()),
                async {
                    until(&observer, asked).await;
                    let first = core.request(Cancel {
                        session: SessionId(1),
                    });
                    let second = core.request(Cancel {
                        session: SessionId(1),
                    });
                    future::zip(first, second).await
                },
            )
            .await
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Aborted);
    assert_eq!(
        (first, second),
        (Ok(Stopped::Aborted), Ok(Stopped::Aborted))
    );
    assert_eq!(received.unwrap().ending, Ending::Ejected);
}

/// The cancels go out before the bytes of read `at` are written.
fn stopped_mid_book(
    stops: usize,
    at: usize,
) -> (
    calibre_files_core::SessionReport,
    Result<calibre_files_test_support::Received, ReaderError>,
) {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(
        dir.path(),
        &[
            ("Long - Ann.txt", &LONG_BOOK),
            ("Later - Bea.txt", &LONG_BOOK),
        ],
    );
    let chunked = Chunked::new(SMALL_READS);
    let hooks = chunked.hooks();
    let core = Rc::new(Core::with_hooks(chunked));
    let weak = Rc::downgrade(&core);
    hooks.arm(
        at,
        Box::new(move || {
            if let Some(core) = weak.upgrade() {
                (0..stops).for_each(|_| {
                    drop(core.request(Cancel {
                        session: SessionId(1),
                    }));
                });
            }
        }),
    );
    let (report, received) = send_to_reader(
        &core,
        StartSend {
            books,
            options: options(Admission::Open),
        },
        &ReaderScript::default(),
    );
    (report.unwrap(), received)
}

#[test]
fn a_cancel_mid_book_finishes_it_then_closes_through_the_barrier() {
    let (report, received) = stopped_mid_book(1, 3);
    assert_eq!(report.reason, ReportReason::Cancelled);
    assert_eq!(
        outcomes(&report),
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::Sent(Fate::NotSent)
        ]
    );
    let received = received.unwrap();
    assert_eq!(received.ending, Ending::Ejected);
    assert_eq!(received.books.len(), 1);
    assert_eq!(received.books[0].sha256, sha256(&LONG_BOOK));
}

#[test]
fn an_abort_mid_book_drops_the_link_and_marks_it_possibly_partial() {
    let (report, received) = stopped_mid_book(2, 3);
    assert_eq!(report.reason, ReportReason::Aborted);
    assert_eq!(
        outcomes(&report),
        [
            BookOutcome::Sent(Fate::PossiblyPartial),
            BookOutcome::Sent(Fate::NotSent)
        ]
    );
    assert_eq!(received, Err(ReaderError::Wire(WireError::Truncated)));
}

/// Its file is as it was until the session listens.
fn sent_after(change: impl FnOnce(&Path), chunked: Chunked) -> SessionReport {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Long - Ann.txt", &LONG_BOOK)]);
    let core = Core::with_hooks(chunked);
    let observer = core.observe();
    async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            let port = listening(&observer).await;
            change(&dir.path().join("Long - Ann.txt"));
            drop(session(connect(port).await, &ReaderScript::default()).await);
        },
    ))
    .0
    .unwrap()
}

fn cut_to(path: &Path, length: u64) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_len(length)
        .unwrap();
}

fn failed_to_read_it(report: &SessionReport, traces: &[Trace], expected: IoKind) {
    use calibre_files_core::{CoreTrace, SessionError};

    assert_eq!(
        report.reason,
        ReportReason::Failed(SessionError::StreamFailed)
    );
    assert_eq!(outcomes(report), [BookOutcome::Sent(Fate::PossiblyPartial)]);
    assert!(
        traces
            .iter()
            .any(|trace| matches!(trace, Trace::Core(CoreTrace::Io { kind }) if *kind == expected)),
        "{traces:?}"
    );
}

#[rstest::rstest]
#[case::is_shorter(|path: &Path| cut_to(path, 300), IoKind::UnexpectedEof)]
#[case::is_a_folder(|path: &Path| {
    std::fs::remove_file(path).unwrap();
    std::fs::create_dir(path).unwrap();
}, if cfg!(windows) { IoKind::PermissionDenied } else { IoKind::Other })]
#[case::is_gone(|path: &Path| std::fs::remove_file(path).unwrap(), IoKind::NotFound)]
fn a_book_whose_file_changed_before_it_was_sent_failed_to_be_read(
    #[case] change: fn(&Path),
    #[case] expected: IoKind,
) {
    let chunked = Chunked::new(SMALL_READS);
    let traces = chunked.traces();
    failed_to_read_it(&sent_after(change, chunked), &traces.borrow(), expected);
}

#[test]
fn a_book_whose_file_shrinks_while_it_is_sent_failed_to_be_read() {
    let chunked = Chunked::new(SMALL_READS);
    let (hooks, traces) = (chunked.hooks(), chunked.traces());
    failed_to_read_it(
        &sent_after(
            |path| {
                let path = path.to_owned();
                hooks.arm(2, Box::new(move || cut_to(&path, 512)));
            },
            chunked,
        ),
        &traces.borrow(),
        IoKind::UnexpectedEof,
    );
}

#[test]
fn an_empty_book_is_delivered_and_the_next_one_too() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(
        dir.path(),
        &[("Empty - Ann.txt", b""), ("After - Bea.txt", TEXT_BOOK)],
    );
    let (report, received) = send_to_reader(
        &Core::new(),
        StartSend {
            books,
            options: options(Admission::Open),
        },
        &ReaderScript::default(),
    );
    let (report, received) = (report.unwrap(), received.unwrap());
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(
        outcomes(&report),
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::Sent(Fate::Delivered)
        ]
    );
    assert_eq!(received.books.len(), 2);
}

#[test]
fn a_cancel_queued_before_preparation_ends_the_session_before_it_listens() {
    let dir = tempfile::tempdir().unwrap();
    let missing =
        calibre_files_core::BookFile(dir.path().join("missing.txt").to_str().unwrap().into());
    let core = Core::new();
    let (report, stopped) = async_io::block_on(future::zip(
        core.request(StartSend {
            books: Box::new([missing]),
            options: options(Admission::Open),
        }),
        core.request(Cancel {
            session: SessionId(1),
        }),
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert_eq!(stopped, Ok(Stopped::Cancelled));
}

#[test]
fn two_cancels_queued_before_preparation_end_it_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Ready - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let cancel = || {
        core.request(Cancel {
            session: SessionId(1),
        })
    };
    let started = core.request(StartSend {
        books,
        options: options(Admission::Open),
    });
    let cancelled = future::zip(cancel(), cancel());
    let (report, (stopped, seen)) = async_io::block_on(future::zip(started, async {
        (cancelled.await, events(&observer).await)
    }));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert_eq!(stopped, (Ok(Stopped::Cancelled), Ok(Stopped::Cancelled)));
    assert!(
        !seen
            .iter()
            .any(|kind| matches!(kind, EventKind::Listening { .. })),
        "{seen:?}"
    );
}

#[test]
fn a_cancel_queued_before_preparation_of_ready_books_never_listens() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Ready - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let started = core.request(StartSend {
        books,
        options: options(Admission::Open),
    });
    let cancelled = core.request(Cancel {
        session: SessionId(1),
    });
    let (report, (stopped, seen)) = async_io::block_on(future::zip(started, async {
        (cancelled.await, events(&observer).await)
    }));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert_eq!(stopped, Ok(Stopped::Cancelled));
    assert!(
        !seen
            .iter()
            .any(|kind| matches!(kind, EventKind::Listening { .. })),
        "{seen:?}"
    );
}

#[test]
fn a_send_that_starts_with_its_books_says_nothing_of_choosing_them() {
    use calibre_files_core::{Replace, SendOptions};
    use calibre_files_test_support::Listed;
    use serde_json::Value;

    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Asked - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (_, (_, seen)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: SendOptions {
                replace: Replace::Ask {
                    timeout: Milliseconds(10),
                },
                ..options(Admission::Confirm {
                    timeout: Milliseconds(30_000),
                })
            },
        }),
        async {
            future::zip(
                session(
                    connect(listening(&observer).await).await,
                    &ReaderScript {
                        listed: Box::new([Listed {
                            uuid: "00000000-0000-0000-0000-000000000000".into(),
                            lpath: "Asked - Ann.txt".into(),
                        }]),
                        ..ReaderScript::default()
                    },
                ),
                async {
                    let connected = until(&observer, |kind| Some(kind.clone())).await;
                    let question = until(&observer, |kind| Some(kind.clone())).await;
                    drop(core.request(ConfirmDevice {
                        session: SessionId(1),
                        accept: true,
                    }));
                    [connected, question]
                        .into_iter()
                        .chain(events(&observer).await)
                        .collect::<Vec<_>>()
                },
            )
            .await
        },
    ));
    let lines: Vec<Value> = seen
        .iter()
        .map(|kind| serde_json::to_value(kind).unwrap())
        .collect();
    assert_eq!(
        lines
            .iter()
            .map(|line| match line {
                Value::String(name) => name,
                fields => fields.as_object().unwrap().keys().next().unwrap(),
            })
            .collect::<Vec<_>>(),
        [
            "DeviceConnected",
            "ConfirmationRequested",
            "BooksCompared",
            "ReplacementRequested",
            "ReplacementSettled",
            "BookFinished",
            "SessionEnded",
        ]
    );
    assert!(
        lines[1]["ConfirmationRequested"]["remaining"].is_u64(),
        "{seen:?}"
    );
}
