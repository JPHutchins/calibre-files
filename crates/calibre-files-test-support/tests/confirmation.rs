// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The confirmation deadline and what the reader hears while it runs, and the order a session
//! closes in.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::time::{Duration, Instant};

use calibre_files_core::{
    Admission, Core, Deadline, DeadlineKind, EventKind, ExtendTimeout, Milliseconds, ReportReason,
    SessionId, StartSend,
};
use calibre_files_protocol::DeclineReason;
use calibre_files_test_support::{Heard, ReaderScript, session};
use common::{TEXT_BOOK, connect, events, listening, options, send_to_reader, until, write_books};
use futures_lite::future;

const SESSION: SessionId = SessionId(1);
const ASKED_FOR: Duration = Duration::from_millis(3_000);
const EXTENDED_BY: Duration = Duration::from_millis(3_000);

fn asked(kind: &EventKind) -> Option<()> {
    matches!(kind, EventKind::ConfirmationRequested { .. }).then_some(())
}

#[test]
fn an_extension_moves_the_confirmation_deadline_and_keepalives_hold_the_reader() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Asked - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, (received, (extended, waited))) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Confirm {
                timeout: Milliseconds(3_000),
            }),
        }),
        async {
            let port = listening(&observer).await;
            future::zip(
                session(connect(port).await, &ReaderScript::default()),
                async {
                    until(&observer, asked).await;
                    let asked_at = Instant::now();
                    let extended = core
                        .request(ExtendTimeout {
                            session: SESSION,
                            by: Milliseconds(3_000),
                        })
                        .await;
                    drop(events(&observer).await);
                    (extended, asked_at.elapsed())
                },
            )
            .await
        },
    ));
    let Ok(Deadline {
        which: DeadlineKind::Confirmation,
        remaining,
    }) = extended
    else {
        panic!("expected the confirmation deadline, got {extended:?}");
    };
    assert!(
        Duration::from_millis(remaining.0) > ASKED_FOR,
        "the deadline moved past the one asked for: {remaining:?}"
    );
    assert!(
        waited > ASKED_FOR + Duration::from_millis(500),
        "still waiting past the deadline first asked for: {waited:?}"
    );
    assert!(
        waited < ASKED_FOR + EXTENDED_BY + Duration::from_millis(1_500),
        "done by the extended deadline: {waited:?}"
    );
    assert_eq!(
        report.unwrap().reason,
        ReportReason::Declined(DeclineReason::Timeout)
    );
    let heard = received.unwrap().heard;
    assert!(
        heard.contains(&Heard::Noop),
        "a keepalive went out while the user was asked: {heard:?}"
    );
    assert!(!heard.contains(&Heard::SendBook), "{heard:?}");
}

#[test]
fn free_space_comes_after_the_books_and_before_the_eject() {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(
        dir.path(),
        &[
            ("First - Ann.txt", TEXT_BOOK),
            ("Second - Bea.txt", TEXT_BOOK),
        ],
    );
    let (report, received) = send_to_reader(
        &Core::new(),
        StartSend {
            books,
            options: options(Admission::Open),
        },
        &ReaderScript::default(),
    );
    assert!(report.is_ok());
    let heard = received.unwrap().heard;
    let position = |wanted: &Heard| heard.iter().rposition(|heard| heard == wanted);
    let (last_book, free_space, eject) = (
        position(&Heard::SendBook),
        position(&Heard::FreeSpace),
        position(&Heard::Eject),
    );
    assert!(
        last_book < free_space && free_space < eject && last_book.is_some(),
        "{heard:?}"
    );
    assert_eq!(eject, heard.len().checked_sub(1), "{heard:?}");
}
