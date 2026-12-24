// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use core::time::Duration;

use calibre_files_core::{
    Admission, BookOutcome, Cancel, Core, EventKind, ReportReason, SessionId, SessionReport,
    StartSend,
};
use calibre_files_protocol::Fate;
use calibre_files_test_support::{
    Chunked, Ending, ReaderError, ReaderScript, Received, Trickle, session,
};
use common::{connect, listening, options, outcomes, until, write_books};

/// Far more than the loopback socket buffers hold, so a reader that stops reading blocks writes.
const HUGE: usize = 32 * 1024 * 1024;
const SHORT_DEADLINE: Duration = Duration::from_secs(1);
/// As production writes.
const CHUNK: usize = calibre_files_core::CHUNK_BYTES;

fn started(kind: &EventKind) -> Option<()> {
    matches!(kind, EventKind::BookStarted { .. }).then_some(())
}

/// With how long the core took from the first cancel, or from the start.
fn huge_book(
    script: &ReaderScript,
    deadline: Duration,
    cancels: usize,
    cancel_after: Duration,
) -> (
    SessionReport,
    Duration,
    Result<Received, ReaderError>,
    [u8; 32],
) {
    use std::time::Instant;

    use futures_lite::future;
    use sha2::{Digest, Sha256};

    let dir = tempfile::tempdir().unwrap();
    let bytes = vec![b'x'; HUGE];
    let books = write_books(dir.path(), &[("Huge - Ann.txt", &bytes)]);
    let core = Core::with_hooks(Chunked::new(CHUNK).with_write_deadline(deadline));
    let observer = core.observe();
    let begun = Instant::now();
    let ((report, finished), (received, cancelled)) = async_io::block_on(future::zip(
        async {
            let report = core
                .request(StartSend {
                    books,
                    options: options(Admission::Open),
                })
                .await;
            (report, Instant::now())
        },
        async {
            let port = listening(&observer).await;
            future::zip(session(connect(port).await, script), async {
                if cancels == 0 {
                    return begun;
                }
                until(&observer, started).await;
                async_io::Timer::after(cancel_after).await;
                (0..cancels).for_each(|_| {
                    drop(core.request(Cancel {
                        session: SessionId(1),
                    }));
                });
                Instant::now()
            })
            .await
        },
    ));
    (
        report.unwrap(),
        finished.duration_since(cancelled),
        received,
        Sha256::digest(&bytes).into(),
    )
}

#[test]
fn a_pause_within_the_deadline_still_delivers_the_book() {
    let (report, _, received, sha256) = huge_book(
        &ReaderScript {
            pauses_on_book: Some(Duration::from_millis(500)),
            ..ReaderScript::default()
        },
        SHORT_DEADLINE,
        0,
        Duration::ZERO,
    );
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(outcomes(&report), [BookOutcome::Sent(Fate::Delivered)]);
    let received = received.unwrap();
    assert_eq!(received.ending, Ending::Ejected);
    assert_eq!(received.books[0].sha256, sha256);
}

#[test]
fn a_stall_past_the_deadline_fails_the_session_long_before_the_reader_closes() {
    let (report, took, received, _) = huge_book(
        &ReaderScript {
            stalls_on_book: Some(Duration::from_secs(30)),
            ..ReaderScript::default()
        },
        SHORT_DEADLINE,
        0,
        Duration::ZERO,
    );
    assert_eq!(report.reason, ReportReason::WriteTimedOut);
    assert_eq!(
        outcomes(&report),
        [BookOutcome::Sent(Fate::PossiblyPartial)]
    );
    assert!(took < Duration::from_secs(5), "the core took {took:?}");
    assert_eq!(received.unwrap().ending, Ending::Closed);
}

#[test]
fn a_reader_that_leaves_mid_book_closed_the_connection() {
    use calibre_files_core::SessionError;

    let (report, _, _, _) = huge_book(
        &ReaderScript {
            stalls_on_book: Some(Duration::from_millis(100)),
            ..ReaderScript::default()
        },
        calibre_files_core::WRITE_DEADLINE,
        0,
        Duration::ZERO,
    );
    assert_eq!(
        report.reason,
        ReportReason::Failed(SessionError::PeerClosed { awaiting: None })
    );
    assert_eq!(
        outcomes(&report),
        [BookOutcome::Sent(Fate::PossiblyPartial)]
    );
}

#[test]
fn an_abort_during_a_stalled_write_ends_the_session_at_once() {
    let (report, took, _, _) = huge_book(
        &ReaderScript {
            stalls_on_book: Some(Duration::from_secs(30)),
            ..ReaderScript::default()
        },
        calibre_files_core::WRITE_DEADLINE,
        2,
        Duration::from_secs(2),
    );
    assert_eq!(report.reason, ReportReason::Aborted);
    assert_eq!(
        outcomes(&report),
        [BookOutcome::Sent(Fate::PossiblyPartial)]
    );
    assert!(took < Duration::from_secs(2), "the abort took {took:?}");
}

/// The book is the last, so the Cancel has nothing left to stop and the session completes.
#[test]
fn a_graceful_cancel_during_a_paused_write_lets_the_book_finish() {
    let (report, _, received, sha256) = huge_book(
        &ReaderScript {
            pauses_on_book: Some(Duration::from_secs(3)),
            ..ReaderScript::default()
        },
        calibre_files_core::WRITE_DEADLINE,
        1,
        Duration::from_secs(1),
    );
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(outcomes(&report), [BookOutcome::Sent(Fate::Delivered)]);
    let received = received.unwrap();
    assert_eq!(received.ending, Ending::Ejected);
    assert_eq!(received.books[0].sha256, sha256);
}

/// Each gap well under the deadline, all of them together well over it: the deadline restarts as
/// the reader takes each piece. Gaps far over the deadline show the writes really wait in them.
/// The reader and the core share one thread, so each side keeps a margin of seconds against that
/// thread being held up on a loaded machine.
#[rstest::rstest]
#[case::gaps_within_the_deadline(
    Duration::from_millis(500),
    ReportReason::Completed,
    Fate::Delivered
)]
#[case::gaps_past_it(
    Duration::from_secs(6),
    ReportReason::WriteTimedOut,
    Fate::PossiblyPartial
)]
fn a_reader_that_trickles_is_judged_by_each_gap_not_the_whole_book(
    #[case] gap: Duration,
    #[case] reason: ReportReason,
    #[case] fate: Fate,
) {
    const PIECE: usize = HUGE / 8;
    const DEADLINE: Duration = Duration::from_secs(2);
    let (report, took, received, sha256) = huge_book(
        &ReaderScript {
            trickles_on_book: Some(Trickle { piece: PIECE, gap }),
            ..ReaderScript::default()
        },
        DEADLINE,
        0,
        Duration::ZERO,
    );
    assert_eq!(report.reason, reason);
    assert_eq!(outcomes(&report), [BookOutcome::Sent(fate)]);
    if reason == ReportReason::Completed {
        assert!(
            took > Duration::from_secs(3),
            "the whole book took {took:?}"
        );
        assert_eq!(received.unwrap().books[0].sha256, sha256);
    }
}
