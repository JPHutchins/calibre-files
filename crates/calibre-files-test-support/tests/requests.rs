// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Each typed error a request can be answered with.

#![allow(clippy::unwrap_used)]

mod common;

use calibre_files_core::{
    Admission, BookFile, Cancel, ConfirmDevice, ConfirmError, Core, ExtendError, ExtendTimeout,
    InputProblem, InvalidInputs, IoKind, Milliseconds, ProblemKind, ReportReason, SessionId,
    StartSend, StartSendError, Stopped, UnknownSession, ValidateInputs, Validated,
};
use calibre_files_protocol::Books;
use common::{TEXT_BOOK, listening, options, write_books};
use futures_lite::future;
use rstest::rstest;

const SESSION: SessionId = SessionId(1);

fn missing(count: usize) -> Box<[BookFile]> {
    (0..count)
        .map(|index| BookFile(format!("/nonexistent/calibre-files/{index}.txt").into()))
        .collect()
}

#[test]
fn a_second_send_while_one_runs_is_session_busy() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("First - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, (busy, stopped)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books: books.clone(),
            options: options(Admission::Open),
        }),
        async {
            listening(&observer).await;
            let busy = core
                .request(StartSend {
                    books,
                    options: options(Admission::Open),
                })
                .await;
            (busy, core.request(Cancel { session: SESSION }).await)
        },
    ));
    assert_eq!(busy, Err(StartSendError::SessionBusy));
    assert_eq!(stopped, Ok(Stopped::Cancelled));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
}

#[test]
fn a_send_with_no_books_is_no_books() {
    assert_eq!(
        async_io::block_on(Core::new().request(StartSend {
            books: Box::new([]),
            options: options(Admission::Open),
        })),
        Err(StartSendError::NoBooks)
    );
}

#[rstest]
#[case::at_the_limit(Books::MAX, Ok(ReportReason::NothingToSend))]
#[case::one_past_it(
    Books::MAX + 1,
    Err(StartSendError::TooManyBooks { most: Books::MAX }),
)]
fn too_many_books_is_refused_past_the_limit_and_not_at_it(
    #[case] count: usize,
    #[case] expected: Result<ReportReason, StartSendError>,
) {
    assert_eq!(Books::MAX, 10_000);
    assert_eq!(
        async_io::block_on(Core::new().request(StartSend {
            books: missing(count),
            options: options(Admission::Open),
        }))
        .map(|report| report.reason),
        expected
    );
}

#[test]
fn requests_for_a_session_that_isn_t_running_are_unknown_session() {
    let core = Core::new();
    assert_eq!(
        async_io::block_on(core.request(Cancel { session: SESSION })),
        Err(UnknownSession::UnknownSession)
    );
    assert_eq!(
        async_io::block_on(core.request(ConfirmDevice {
            session: SESSION,
            accept: true,
        })),
        Err(ConfirmError::UnknownSession)
    );
    assert_eq!(
        async_io::block_on(core.request(ExtendTimeout {
            session: SESSION,
            by: Milliseconds(1_000),
        })),
        Err(ExtendError::UnknownSession)
    );
}

#[test]
fn a_request_for_another_session_than_the_running_one_is_unknown_session() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Waiting - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let other = SessionId(2);
    let (report, (cancelled, confirmed, extended)) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            listening(&observer).await;
            let confirmed = core
                .request(ConfirmDevice {
                    session: other,
                    accept: true,
                })
                .await;
            let extended = core
                .request(ExtendTimeout {
                    session: other,
                    by: Milliseconds(1_000),
                })
                .await;
            let cancelled = core.request(Cancel { session: other }).await;
            drop(core.request(Cancel { session: SESSION }).await);
            (cancelled, confirmed, extended)
        },
    ));
    assert_eq!(cancelled, Err(UnknownSession::UnknownSession));
    assert_eq!(confirmed, Err(ConfirmError::UnknownSession));
    assert_eq!(extended, Err(ExtendError::UnknownSession));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
}

#[test]
fn a_confirmation_nobody_asked_for_is_not_awaiting_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Waiting - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, confirmed) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            listening(&observer).await;
            let confirmed = core
                .request(ConfirmDevice {
                    session: SESSION,
                    accept: true,
                })
                .await;
            drop(core.request(Cancel { session: SESSION }).await);
            confirmed
        },
    ));
    assert_eq!(confirmed, Err(ConfirmError::NotAwaitingConfirmation));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
}

#[test]
fn readable_books_validate() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(
        dir.path(),
        &[
            ("First - Ann.txt", TEXT_BOOK),
            ("Second - Bea.epub", TEXT_BOOK),
        ],
    );
    assert_eq!(
        async_io::block_on(Core::new().request(ValidateInputs { books })),
        Ok(Validated)
    );
}

#[cfg(unix)]
#[test]
fn each_problem_a_book_can_have_is_named_against_it() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let good = write_books(dir.path(), &[("Good - Ann.txt", TEXT_BOOK)]);
    let no_extension = write_books(dir.path(), &[("No extension", TEXT_BOOK)]);
    let unreadable = write_books(dir.path(), &[("Locked - Ann.txt", TEXT_BOOK)]);
    std::fs::set_permissions(&*unreadable[0].0, std::fs::Permissions::from_mode(0o000)).unwrap();
    let directory = BookFile(dir.path().to_str().unwrap().into());
    let gone = BookFile(dir.path().join("Gone - Ann.txt").to_str().unwrap().into());
    let books: Box<[BookFile]> = [
        good[0].clone(),
        gone.clone(),
        directory.clone(),
        no_extension[0].clone(),
        unreadable[0].clone(),
    ]
    .into();
    let readable_anyway = std::fs::File::open(&*unreadable[0].0).is_ok();
    let validated = async_io::block_on(Core::new().request(ValidateInputs { books }));
    let expected: Box<[InputProblem]> = [
        InputProblem {
            book: gone,
            kind: ProblemKind::NotFound,
        },
        InputProblem {
            book: directory,
            kind: ProblemKind::NotAFile,
        },
        InputProblem {
            book: no_extension[0].clone(),
            kind: ProblemKind::NoExtension,
        },
    ]
    .into_iter()
    .chain((!readable_anyway).then(|| InputProblem {
        book: unreadable[0].clone(),
        kind: ProblemKind::Unreadable(IoKind::PermissionDenied),
    }))
    .collect();
    assert_eq!(validated, Err(InvalidInputs { problems: expected }));
}
