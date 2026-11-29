// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The core's decisions, as the traces it gives for them, and no secret in any trace or event.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::rc::Rc;

use calibre_files_core::{
    Admission, Cancel, ConfirmDevice, ConfirmError, Core, CoreTrace, EventKind, ExtendTimeout,
    Milliseconds, RefusedRequest, ReportReason, SendOptions, SessionId, StartSend, Trace,
};
use calibre_files_protocol::Password;
use calibre_files_test_support::{Chunked, Heard, ReaderScript, session};
use common::{TEXT_BOOK, connect, events, listening, options, send_to_reader, until, write_books};
use futures_lite::{StreamExt, future, stream};

const LONG_BOOK: [u8; 2048] = [b'x'; 2048];
const SMALL_READS: usize = 256;
const SESSION: SessionId = SessionId(1);

#[test]
fn the_connect_deadline_passing_is_traced() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Waiting - Ann.txt", TEXT_BOOK)]);
    let chunked = Chunked::new(SMALL_READS);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
    let report = async_io::block_on(core.request(StartSend {
        books,
        options: SendOptions {
            connect_timeout: Milliseconds(200),
            ..options(Admission::Open)
        },
    }))
    .unwrap();
    assert_eq!(report.reason, ReportReason::NoDevice);
    assert!(
        traces
            .borrow()
            .contains(&Trace::Core(CoreTrace::ConnectDeadlinePassed))
    );
}

#[test]
fn a_cancel_then_an_abort_are_traced_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Long - Ann.txt", &LONG_BOOK)]);
    let chunked = Chunked::new(SMALL_READS);
    let hooks = chunked.hooks();
    let traces = chunked.traces();
    let core = Rc::new(Core::with_hooks(chunked));
    let weak = Rc::downgrade(&core);
    hooks.arm(
        3,
        Box::new(move || {
            if let Some(core) = weak.upgrade() {
                (0..2).for_each(|_| drop(core.request(Cancel { session: SESSION })));
            }
        }),
    );
    let (report, _) = send_to_reader(
        &core,
        StartSend {
            books,
            options: options(Admission::Open),
        },
        &ReaderScript::default(),
    );
    assert_eq!(report.unwrap().reason, ReportReason::Aborted);
    let stops: Vec<CoreTrace> = traces
        .borrow()
        .iter()
        .filter_map(|trace| match trace {
            Trace::Core(stop @ (CoreTrace::CancelReceived | CoreTrace::AbortReceived)) => {
                Some(stop.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(stops, [CoreTrace::CancelReceived, CoreTrace::AbortReceived]);
}

#[test]
fn a_refused_confirmation_and_extension_are_traced() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Long - Ann.txt", &LONG_BOOK)]);
    let chunked = Chunked::new(SMALL_READS);
    let hooks = chunked.hooks();
    let traces = chunked.traces();
    let core = Rc::new(Core::with_hooks(chunked));
    let weak = Rc::downgrade(&core);
    hooks.arm(
        1,
        Box::new(move || {
            if let Some(core) = weak.upgrade() {
                drop(core.request(ExtendTimeout {
                    session: SESSION,
                    by: Milliseconds(1_000),
                }));
            }
        }),
    );
    let observer = core.observe();
    let (report, (confirmed, received)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            let port = listening(&observer).await;
            let confirmed = core
                .request(ConfirmDevice {
                    session: SESSION,
                    accept: true,
                })
                .await;
            (
                confirmed,
                session(connect(port).await, &ReaderScript::default()).await,
            )
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Completed);
    assert_eq!(received.unwrap().books.len(), 1);
    assert_eq!(confirmed, Err(ConfirmError::NotAwaitingConfirmation));
    let refused: Vec<CoreTrace> = core_traces_of(&traces.borrow())
        .into_iter()
        .filter(|trace| matches!(trace, CoreTrace::RequestRefused { .. }))
        .collect();
    assert_eq!(
        refused,
        [
            CoreTrace::RequestRefused {
                request: RefusedRequest::Confirm
            },
            CoreTrace::RequestRefused {
                request: RefusedRequest::Extend
            }
        ]
    );
}

fn core_traces_of(traces: &[Trace]) -> Vec<CoreTrace> {
    traces
        .iter()
        .filter_map(|trace| match trace {
            Trace::Core(core) => Some(core.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn ten_failed_attempts_are_traced_as_exhausted() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Book - Ann.txt", TEXT_BOOK)]);
    let chunked = Chunked::new(SMALL_READS);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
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
                    until(&observer, |kind| {
                        matches!(kind, EventKind::AttemptEnded { .. }).then_some(())
                    })
                    .await;
                })
                .collect::<Vec<()>>()
                .await;
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::AttemptsExhausted);
    assert!(
        core_traces_of(&traces.borrow()).contains(&CoreTrace::AttemptsExhausted { attempts: 10 })
    );
}

/// A password session's every trace and event, the secrets the reader saw, and the password.
fn password_session(given: &str) -> (Vec<String>, [Box<str>; 3]) {
    const PASSWORD: &str = "oracle-password";
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Locked - Ann.txt", TEXT_BOOK)]);
    let chunked = Chunked::new(SMALL_READS);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
    let observer = core.observe();
    let (report, (received, seen)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: SendOptions {
                connect_timeout: Milliseconds(1_000),
                ..options(Admission::Password(Password::new(PASSWORD).unwrap()))
            },
        }),
        async {
            let port = listening(&observer).await;
            let received = session(
                connect(port).await,
                &ReaderScript {
                    password: Some(given.into()),
                    ..ReaderScript::default()
                },
            )
            .await;
            (received, events(&observer).await)
        },
    ));
    let (challenge, answer) = received
        .unwrap()
        .heard
        .iter()
        .find_map(|heard| match heard {
            Heard::InitializationInfo {
                challenge: Some(challenge),
                answer,
            } => Some((challenge.clone(), answer.clone())),
            _ => None,
        })
        .unwrap();
    let shown = traces
        .borrow()
        .iter()
        .map(|trace| format!("{trace:?}"))
        .chain(seen.iter().map(|kind| format!("{kind:?}")))
        .chain([format!("{report:?}")])
        .collect();
    (shown, [PASSWORD.into(), challenge, answer])
}

#[rstest::rstest]
#[case::the_right_password("oracle-password")]
#[case::a_wrong_password("not-the-password")]
fn no_secret_is_in_any_trace_or_event(#[case] given: &str) {
    let (shown, secrets) = password_session(given);
    assert!(shown.len() > 10, "{shown:?}");
    assert!(
        secrets.iter().all(|secret| secret.len() >= 15),
        "{secrets:?}"
    );
    assert_eq!(
        secrets
            .iter()
            .map(|secret| &**secret)
            .chain([given])
            .find(|secret| shown.iter().any(|line| line.contains(secret))),
        None,
        "a secret was shown"
    );
}
