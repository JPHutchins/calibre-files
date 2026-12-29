// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use calibre_files_core::{
    Admission, BookFile, Core, ExtendError, ExtendTimeout, Milliseconds, RefusedRequest,
    ReportReason, SessionId, StartSend, Trace,
};
use calibre_files_test_support::Chunked;
use common::options;
use futures_lite::future;

const SESSION: SessionId = SessionId(1);

fn refusals(traces: &[Trace]) -> Vec<RefusedRequest> {
    use calibre_files_core::CoreTrace;

    traces
        .iter()
        .filter_map(|trace| match trace {
            Trace::Core(CoreTrace::RequestRefused { request }) => Some(*request),
            _ => None,
        })
        .collect()
}

#[test]
fn a_session_that_cannot_bind_ends_like_any_other_before_its_error_returns() {
    use core::net::Ipv4Addr;
    use std::net::TcpListener;

    use calibre_files_core::{
        BookOutcome, ConfirmDevice, ConfirmError, EventKind, SendOptions, StartFailure,
        StartSendError,
    };
    use calibre_files_protocol::Fate;
    use common::{TEXT_BOOK, events, write_books};

    let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Held - Ann.txt", TEXT_BOOK)]);
    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
    let observer = core.observe();
    let started = core.request(StartSend {
        books: books.clone(),
        options: SendOptions {
            port,
            ..options(Admission::Open)
        },
    });
    let extended = core.request(ExtendTimeout {
        session: SESSION,
        by: Milliseconds(1_000),
    });
    let confirmed = core.request(ConfirmDevice {
        session: SESSION,
        accept: true,
    });
    let ((outcome, seen), (extended, confirmed)) = async_io::block_on(future::zip(
        async {
            let outcome = started.await;
            (
                outcome,
                future::poll_once(events(&observer))
                    .await
                    .unwrap_or_default(),
            )
        },
        future::zip(extended, confirmed),
    ));
    let failure = StartFailure::PortInUse { port };
    assert_eq!(outcome, Err(StartSendError::NotStarted(failure.clone())));
    let [
        EventKind::SessionCreated { books: 1 },
        EventKind::SessionEnded { report },
    ] = seen.as_slice()
    else {
        panic!(
            "expected the session's first and last events before the error returned, got {seen:?}"
        );
    };
    assert_eq!(report.reason, ReportReason::NotStarted(failure));
    assert_eq!(
        report
            .books
            .iter()
            .map(|book| (book.book.clone(), book.outcome.clone()))
            .collect::<Vec<(BookFile, BookOutcome)>>(),
        [(books[0].clone(), BookOutcome::Sent(Fate::NotSent))]
    );
    assert_eq!(extended, Err(ExtendError::NothingToExtend));
    assert_eq!(confirmed, Err(ConfirmError::NotAwaitingConfirmation));
    assert_eq!(
        refusals(&traces.borrow()),
        [RefusedRequest::Confirm, RefusedRequest::Extend]
    );
    drop(held);
}

#[test]
fn an_extension_queued_before_a_session_ends_unsent_is_refused_and_traced() {
    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
    let started = core.request(StartSend {
        books: Box::new([BookFile("/nonexistent/calibre-files/Gone.txt".into())]),
        options: options(Admission::Open),
    });
    let extended = core.request(ExtendTimeout {
        session: SESSION,
        by: Milliseconds(1_000),
    });
    let (report, extended) = async_io::block_on(future::zip(started, extended));
    assert_eq!(report.unwrap().reason, ReportReason::NothingToSend);
    assert_eq!(extended, Err(ExtendError::NothingToExtend));
    assert_eq!(refusals(&traces.borrow()), [RefusedRequest::Extend]);
}

#[test]
fn an_extension_asked_for_while_the_chosen_books_are_read_is_refused_and_traced_by_a_stop() {
    use calibre_files_core::{Cancel, Listen, SendChosen};

    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
    let session = core.request(Listen {
        options: options(Admission::Open),
    });
    drop(core.request(SendChosen {
        session: SESSION,
        books: Box::new([BookFile("/nonexistent/calibre-files/Gone.txt".into())]),
    }));
    let extended = core.request(ExtendTimeout {
        session: SESSION,
        by: Milliseconds(1_000),
    });
    drop(core.request(Cancel { session: SESSION }));
    let (report, extended) = async_io::block_on(future::zip(session, extended));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert_eq!(extended, Err(ExtendError::NothingToExtend));
    assert_eq!(refusals(&traces.borrow()), [RefusedRequest::Extend]);
}

#[test]
fn an_early_cancel_ends_the_session_before_it_tries_a_held_port() {
    use core::net::Ipv4Addr;
    use std::net::TcpListener;

    use calibre_files_core::{BookOutcome, Cancel, CoreTrace, EventKind, SendOptions, Stopped};
    use calibre_files_protocol::Fate;
    use common::{TEXT_BOOK, events, write_books};

    let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = held.local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Held - Ann.txt", TEXT_BOOK)]);
    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
    let observer = core.observe();
    let started = core.request(StartSend {
        books,
        options: SendOptions {
            port,
            ..options(Admission::Open)
        },
    });
    let cancelled = core.request(Cancel { session: SESSION });
    let extended = core.request(ExtendTimeout {
        session: SESSION,
        by: Milliseconds(1_000),
    });
    let (report, ((stopped, extended), seen)) = async_io::block_on(future::zip(
        started,
        future::zip(future::zip(cancelled, extended), events(&observer)),
    ));
    let report = report.unwrap();
    assert_eq!(report.reason, ReportReason::Cancelled);
    assert!(
        report
            .books
            .iter()
            .all(|book| book.outcome == BookOutcome::Sent(Fate::NotSent)),
        "{report:?}"
    );
    assert!(
        traces
            .borrow()
            .contains(&Trace::Core(CoreTrace::CancelReceived)),
        "the Cancel was taken as the books were prepared"
    );
    assert_eq!(stopped, Ok(Stopped::Cancelled));
    assert_eq!(extended, Err(ExtendError::NothingToExtend));
    assert_eq!(refusals(&traces.borrow()), [RefusedRequest::Extend]);
    assert!(
        !seen
            .iter()
            .any(|kind| matches!(kind, EventKind::Listening { .. })),
        "{seen:?}"
    );
    drop(held);
}
