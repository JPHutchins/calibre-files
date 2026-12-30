// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use core::time::Duration;

use calibre_files_core::{
    Admission, AfterSend, BookFile, BookOutcome, Cancel, Chosen, ConfirmDevice, Core, Event,
    EventKind, ExtendTimeout, Fate, Listen, MarkBooks, Marked, Milliseconds, Observer,
    ReportReason, SendChosen, SendOptions, SessionId, SessionReport, StartSend, Version,
};
use calibre_files_test_support::{Ending, Heard, ReaderScript, Received, session};
use common::{TEXT_BOOK, connect, in_time, listening, options, outcomes, until, write_books};
use futures_lite::{FutureExt, StreamExt, future, stream};
use rstest::rstest;

const SESSION: SessionId = SessionId(1);
const CONFIRM: Admission = Admission::Confirm {
    timeout: Milliseconds(30_000),
};
const DELIVERED: BookOutcome = BookOutcome::Sent(Fate::Delivered);

struct Sending<'a> {
    core: &'a Core,
    observer: Observer<Event>,
    port: u16,
    first: BookFile,
    second: BookFile,
}

fn going_on(admission: Admission) -> SendOptions {
    SendOptions {
        after: AfterSend::GoOn,
        ..options(admission)
    }
}

/// `named` starts with the first book, as a send does whose books are named.
fn sending<T: Send + 'static>(
    named: bool,
    options: SendOptions,
    uses: impl AsyncFnOnce(Sending<'_>) -> T + Send + 'static,
) -> (SessionReport, T) {
    in_time(move || {
        let dir = tempfile::tempdir().unwrap();
        let books = write_books(
            dir.path(),
            &[("One - Ann.txt", TEXT_BOOK), ("Two - Bea.txt", b"other")],
        );
        let [first, second] = <[BookFile; 2]>::try_from(books.into_vec()).unwrap();
        let core = Core::new();
        let observer = core.observe();
        let session = if named {
            core.request(StartSend {
                books: Box::new([first.clone()]),
                options,
            })
        } else {
            core.request(Listen { options })
        };
        let (report, done) = async_io::block_on(future::zip(session, async {
            if named {
                core.request(ExtendTimeout {
                    session: SESSION,
                    by: Milliseconds(10_000),
                })
                .await
                .unwrap();
            }
            let port = listening(&observer).await;
            uses(Sending {
                core: &core,
                observer,
                port,
                first,
                second,
            })
            .await
        }));
        (report.unwrap(), done)
    })
}

impl Sending<'_> {
    async fn choose(&self, book: &BookFile) {
        assert_eq!(
            self.core
                .request(SendChosen {
                    session: SESSION,
                    books: Box::new([book.clone()]),
                })
                .await,
            Ok(Chosen)
        );
    }

    async fn hears(&self, awaited: impl Fn(&EventKind) -> bool) {
        until(&self.observer, |kind| awaited(kind).then_some(())).await;
    }

    async fn sent(&self) -> SessionReport {
        until(&self.observer, |kind| match kind {
            EventKind::SendEnded { report } => Some(report.clone()),
            EventKind::SessionEnded { report } => panic!("the session ended: {report:?}"),
            _ => None,
        })
        .await
    }

    async fn accept(&self) {
        self.hears(|kind| matches!(kind, EventKind::ConfirmationRequested { .. }))
            .await;
        self.core
            .request(ConfirmDevice {
                session: SESSION,
                accept: true,
            })
            .await
            .unwrap();
    }

    async fn cancel(&self) {
        self.core
            .request(Cancel { session: SESSION })
            .await
            .unwrap();
    }

    async fn reader(&self) -> Received {
        self.reader_with(&ReaderScript::default()).await
    }

    async fn reader_with(&self, script: &ReaderScript) -> Received {
        session(connect(self.port).await, script).await.unwrap()
    }

    async fn reader_that_leaves<T>(&self, until_then: impl Future<Output = T>) -> T {
        let done = async {
            self.reader().await;
            panic!("the reader was let go first");
        }
        .or(until_then)
        .await;
        self.hears(|kind| matches!(kind, EventKind::ReaderGone { .. }))
            .await;
        done
    }

    async fn failed_attempts(&self, count: u8) {
        stream::iter(0..count)
            .then(|_| async {
                drop(connect(self.port).await);
                self.hears(|kind| matches!(kind, EventKind::AttemptEnded { .. }))
                    .await;
            })
            .collect::<Vec<()>>()
            .await;
    }
}

fn delivered_one(report: &SessionReport) {
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(outcomes(report), [DELIVERED]);
}

#[rstest]
fn a_second_send_goes_over_the_same_connection_unasked(#[values(true, false)] named: bool) {
    let (report, ([first, second], received)) =
        sending(named, going_on(CONFIRM), async move |sending| {
            let sends = async {
                sending.accept().await;
                if !named {
                    sending.choose(&sending.first).await;
                }
                let first = sending.sent().await;
                sending.choose(&sending.second).await;
                let second = until(&sending.observer, |kind| match kind {
                    EventKind::ConfirmationRequested { .. } => panic!("asked again"),
                    EventKind::SendEnded { report } => Some(report.clone()),
                    _ => None,
                })
                .await;
                sending.cancel().await;
                [first, second]
            };
            future::zip(sends, sending.reader()).await
        });
    delivered_one(&first);
    delivered_one(&second);
    assert!(first.device.is_some());
    assert!(first.books[0].book.0.ends_with("One - Ann.txt"));
    assert!(second.books[0].book.0.ends_with("Two - Bea.txt"));
    assert_eq!(received.books.len(), 2);
    assert_eq!(received.ending, Ending::Ejected);
    let ejects = |heard: &&Heard| **heard == Heard::Eject;
    assert_eq!(received.heard.iter().filter(ejects).count(), 1);
    assert_eq!(report.reason, ReportReason::Cancelled);
    assert_eq!(*report.books, []);
}

#[test]
fn a_book_just_sent_is_marked_the_same() {
    let (_, (marked, marks)) = sending(true, going_on(Admission::Open), async |sending| {
        let marks = async {
            sending.sent().await;
            sending.hears(|kind| *kind == EventKind::ListRead).await;
            let marked = sending
                .core
                .request(MarkBooks {
                    session: SESSION,
                    books: Box::new([sending.first.clone(), sending.second.clone()]),
                })
                .await;
            let marks = until(&sending.observer, |kind| match kind {
                EventKind::BooksMarked { marks } => Some(marks.clone()),
                _ => None,
            })
            .await;
            sending.cancel().await;
            (marked, marks)
        };
        future::zip(marks, sending.reader()).await.0
    });
    assert_eq!(marked, Ok(Marked::All));
    assert_eq!(marks.len(), 1);
    assert!(marks[0].file.0.ends_with("One - Ann.txt"));
    assert_eq!(marks[0].version, Version::Same);
}

#[rstest]
fn books_of_which_none_can_be_sent_leave_the_session_as_it_was(
    #[values(true, false)] connected: bool,
) {
    let (_, (nothing, after)) = sending(false, going_on(Admission::Open), async move |sending| {
        let sends = async {
            if connected {
                sending.hears(|kind| *kind == EventKind::ListRead).await;
            }
            sending.choose(&BookFile("no-extension".into())).await;
            let nothing = sending.sent().await;
            sending.choose(&sending.first).await;
            nothing
        };
        let after = async {
            let after = sending.sent().await;
            sending.cancel().await;
            after
        };
        if connected {
            future::zip(async { (sends.await, after.await) }, sending.reader())
                .await
                .0
        } else {
            let nothing = sends.await;
            (nothing, future::zip(after, sending.reader()).await.0)
        }
    });
    assert_eq!(nothing.reason, ReportReason::NothingToSend);
    assert_eq!(nothing.device.is_some(), connected);
    assert_eq!(outcomes(&nothing), [BookOutcome::NoExtension]);
    delivered_one(&after);
}

#[test]
fn a_reader_that_leaves_after_a_send_is_waited_for_and_asked_about_again() {
    let own = SendOptions {
        connect_timeout: Milliseconds(500),
        ..going_on(CONFIRM)
    };
    let (_, second) = sending(true, own, async |sending| {
        sending
            .reader_that_leaves(async {
                sending.accept().await;
                sending.sent().await;
            })
            .await;
        async_io::Timer::after(Duration::from_millis(1_000)).await;
        let sends = async {
            sending.accept().await;
            sending.choose(&sending.second).await;
            let second = sending.sent().await;
            sending.cancel().await;
            second
        };
        future::zip(sends, sending.reader()).await.0
    });
    delivered_one(&second);
}

#[test]
fn the_time_to_connect_starts_anew_with_the_next_books() {
    let own = SendOptions {
        connect_timeout: Milliseconds(500),
        ..going_on(Admission::Open)
    };
    let (report, waited) = sending(true, own, async |sending| {
        sending.reader_that_leaves(sending.sent()).await;
        let chosen = std::time::Instant::now();
        sending.choose(&sending.second).await;
        sending
            .hears(|kind| matches!(kind, EventKind::SessionEnded { .. }))
            .await;
        chosen.elapsed()
    });
    assert_eq!(report.reason, ReportReason::NoDevice);
    assert_eq!(outcomes(&report), [BookOutcome::Sent(Fate::NotSent)]);
    assert!((499..10_000).contains(&waited.as_millis()), "{waited:?}");
}

#[test]
fn failed_attempts_are_counted_anew_after_a_send() {
    let (report, ()) = sending(true, going_on(Admission::Open), async |sending| {
        sending.failed_attempts(9).await;
        sending.reader_that_leaves(sending.sent()).await;
        sending.failed_attempts(9).await;
        sending.cancel().await;
    });
    assert_eq!(report.reason, ReportReason::Cancelled);
    assert_eq!(report.attempts, 9);
}

#[test]
fn a_stop_during_the_last_book_ends_the_session_once_it_is_delivered() {
    let (report, received) = sending(true, going_on(Admission::Open), async |sending| {
        let slow = ReaderScript {
            pauses_on_book: Some(Duration::from_millis(500)),
            ..ReaderScript::default()
        };
        let stops = async {
            sending
                .hears(|kind| matches!(kind, EventKind::BookStarted { .. }))
                .await;
            drop(sending.core.request(Cancel { session: SESSION }));
            until(&sending.observer, |kind| match kind {
                EventKind::SendEnded { .. } => panic!("the session went on"),
                EventKind::SessionEnded { .. } => Some(()),
                _ => None,
            })
            .await;
        };
        future::zip(stops, sending.reader_with(&slow)).await.1
    });
    delivered_one(&report);
    assert_eq!(received.ending, Ending::Ejected);
}

#[test]
fn a_session_ends_after_its_send_unless_asked_to_go_on() {
    let options: SendOptions = serde_json::from_str(
        r#"{"port":0,"connect_timeout":1,"admission":"Open","sources":{"local":true,"also":[]},"discovery":"Off","replace":"Always"}"#,
    )
    .unwrap();
    assert_eq!(options.after, AfterSend::End);
}
