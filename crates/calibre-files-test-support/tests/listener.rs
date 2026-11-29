// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The listener's rules: who may connect, how often, and on which port. Discovery's fixed ports
//! are the oracle's to use, one run at a time.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use core::net::Ipv4Addr;
use std::net::TcpListener;

use calibre_files_core::{
    Admission, AttemptFailure, Cancel, ConfirmDevice, Core, Deadline, DeadlineKind, EventKind,
    ExtendTimeout, Milliseconds, ReportReason, SendOptions, SessionId, SourcePolicy, StartSend,
    StartSendError, Stopped,
};
use calibre_files_test_support::{Ending, ReaderScript, session};
use common::{TEXT_BOOK, connect, listening, options, send_to_reader, until, write_books};
use futures_lite::{AsyncReadExt, AsyncWriteExt, StreamExt, future, stream};

const CANCEL: Cancel = Cancel {
    session: SessionId(1),
};

fn attempt_ended(kind: &EventKind) -> Option<()> {
    matches!(kind, EventKind::AttemptEnded { .. }).then_some(())
}

#[test]
fn ten_failed_handshakes_end_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, ()) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            let port = listening(&observer).await;
            stream::iter(0..10)
                .then(|_| async {
                    drop(connect(port).await);
                    until(&observer, attempt_ended).await;
                })
                .collect::<Vec<()>>()
                .await;
        },
    ));
    let report = report.unwrap();
    assert_eq!(report.reason, ReportReason::AttemptsExhausted);
    assert_eq!(report.attempts, 10);
}

#[test]
fn nine_failed_handshakes_then_a_good_one_still_delivers() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, received) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            let port = listening(&observer).await;
            stream::iter(0..9)
                .then(|_| async {
                    drop(connect(port).await);
                    until(&observer, attempt_ended).await;
                })
                .collect::<Vec<()>>()
                .await;
            session(connect(port).await, &ReaderScript::default()).await
        },
    ));
    let report = report.unwrap();
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(
        report.attempts, 9,
        "failed attempts are counted, the good one isn't"
    );
    assert_eq!(received.unwrap().books.len(), 1);
}

#[test]
fn a_reconnect_that_opens_with_a_stale_reply_is_not_an_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let (report, received) = send_to_reader(
        &Core::new(),
        StartSend {
            books,
            options: options(Admission::Open),
        },
        &ReaderScript {
            opens_with_stale_reply: true,
            ..ReaderScript::default()
        },
    );
    let report = report.unwrap();
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(report.attempts, 0);
    assert_eq!(received.unwrap().books.len(), 1);
}

#[test]
fn a_second_connection_is_closed_while_one_is_in_session() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, (received, extra)) = async_io::block_on(future::zip(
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
                    until(&observer, |kind| {
                        matches!(kind, EventKind::ConfirmationRequested { .. }).then_some(())
                    })
                    .await;
                    let mut extra = connect(port).await;
                    let mut byte = [0_u8; 1];
                    let read = extra.read(&mut byte).await;
                    core.request(ConfirmDevice {
                        session: SessionId(1),
                        accept: false,
                    })
                    .await
                    .unwrap();
                    read
                },
            )
            .await
        },
    ));
    assert!(matches!(report.unwrap().reason, ReportReason::Declined(_)));
    assert_eq!(received.unwrap().ending, Ending::Ejected);
    assert!(matches!(extra, Ok(0) | Err(_)));
}

#[test]
fn a_source_outside_the_policy_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, read) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: SendOptions {
                connect_timeout: Milliseconds(500),
                sources: SourcePolicy {
                    local: false,
                    also: Box::new([]),
                },
                ..options(Admission::Open)
            },
        }),
        async {
            let mut link = connect(listening(&observer).await).await;
            let mut byte = [0_u8; 1];
            link.read(&mut byte).await
        },
    ));
    let report = report.unwrap();
    assert_eq!(report.reason, ReportReason::NoDevice);
    assert_eq!(report.attempts, 0);
    assert!(matches!(read, Ok(0) | Err(_)));
}

#[test]
fn a_taken_port_is_a_typed_error_and_never_another_port() {
    let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let report = async_io::block_on(Core::new().request(StartSend {
        books,
        options: SendOptions {
            port,
            ..options(Admission::Open)
        },
    }));
    assert_eq!(report, Err(StartSendError::PortInUse { port }));
}

#[test]
fn the_connect_deadline_extends_and_a_cancel_ends_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, (deadline, stopped)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: SendOptions {
                connect_timeout: Milliseconds(1_000),
                ..options(Admission::Open)
            },
        }),
        async {
            listening(&observer).await;
            let deadline = core
                .request(ExtendTimeout {
                    session: SessionId(1),
                    by: Milliseconds(60_000),
                })
                .await;
            (deadline, core.request(CANCEL).await)
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert!(matches!(
        deadline,
        Ok(Deadline {
            which: DeadlineKind::Connect,
            remaining: Milliseconds(remaining),
        }) if remaining > 1_000
    ));
    assert_eq!(stopped, Ok(Stopped::Cancelled));
}

#[test]
fn a_reader_that_only_parts_with_a_noop_is_reader_left_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, reason) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            let mut link = connect(listening(&observer).await).await;
            let mut request = [0_u8; 64];
            link.read(&mut request).await.unwrap();
            link.write_all(b"7[12,{}]").await.unwrap();
            drop(link);
            let reason = until(&observer, |kind| match kind {
                EventKind::AttemptEnded { reason, .. } => Some(reason.clone()),
                _ => None,
            })
            .await;
            drop(core.request(CANCEL));
            reason
        },
    ));
    let report = report.unwrap();
    assert_eq!(reason, AttemptFailure::ReaderLeft);
    assert_eq!(report.attempts, 1);
    assert_eq!(report.reason, ReportReason::Cancelled);
}

#[test]
fn an_extension_asked_while_books_are_prepared_extends_the_connect_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, (deadline, stopped)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: SendOptions {
                connect_timeout: Milliseconds(1_000),
                ..options(Admission::Open)
            },
        }),
        async {
            let extended = core.request(ExtendTimeout {
                session: SessionId(1),
                by: Milliseconds(60_000),
            });
            listening(&observer).await;
            (extended.await, core.request(CANCEL).await)
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert_eq!(
        deadline,
        Ok(Deadline {
            which: DeadlineKind::Connect,
            remaining: Milliseconds(61_000),
        }),
        "answered as the session starts listening, with the whole extended deadline"
    );
    assert_eq!(stopped, Ok(Stopped::Cancelled));
}
