// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use calibre_files_core::{
    Admission, BookFile, BookIndex, BookOutcome, Cancel, Chosen, Core, Departure, Event, EventKind,
    Fate, Listen, Milliseconds, Observer, ReportReason, SendChosen, SendChosenError, SendOptions,
    SessionError, SessionId, SessionReport,
};
use calibre_files_test_support::{Ending, ReaderScript, Received, session};
use common::{TEXT_BOOK, connect, in_time, listening, options, outcomes, until, write_books};
use futures_lite::{FutureExt, StreamExt, future, stream};
use rstest::rstest;

const SESSION: SessionId = SessionId(1);
const CONFIRM: Admission = Admission::Confirm {
    timeout: Milliseconds(30_000),
};

struct Choosing<'a> {
    core: &'a Core,
    observer: Observer<Event>,
    port: u16,
    books: Box<[BookFile]>,
}

fn choosing<T: Send + 'static>(
    options: SendOptions,
    chooses: impl AsyncFnOnce(Choosing<'_>) -> T + Send + 'static,
) -> (SessionReport, T) {
    in_time(|| {
        let dir = tempfile::tempdir().unwrap();
        let books = write_books(
            dir.path(),
            &[("One - Ann.txt", TEXT_BOOK), ("Two - Bea.txt", TEXT_BOOK)],
        );
        let core = Core::new();
        let observer = core.observe();
        let (report, done) =
            async_io::block_on(future::zip(core.request(Listen { options }), async {
                let port = listening(&observer).await;
                chooses(Choosing {
                    core: &core,
                    observer,
                    port,
                    books,
                })
                .await
            }));
        (report.unwrap(), done)
    })
}

impl Choosing<'_> {
    async fn send(&self, books: &[BookFile]) -> Result<Chosen, SendChosenError> {
        self.core
            .request(SendChosen {
                session: SESSION,
                books: books.into(),
            })
            .await
    }

    async fn cancel(&self) {
        self.core
            .request(Cancel { session: SESSION })
            .await
            .unwrap();
    }

    async fn confirm(&self, accept: bool) {
        use calibre_files_core::ConfirmDevice;

        self.core
            .request(ConfirmDevice {
                session: SESSION,
                accept,
            })
            .await
            .unwrap();
    }

    async fn accept(&self) {
        until(&self.observer, asked).await;
        self.confirm(true).await;
    }

    async fn reader(&self) -> Received {
        self.reader_with(&ReaderScript::default()).await
    }

    async fn reader_with(&self, script: &ReaderScript) -> Received {
        session(connect(self.port).await, script).await.unwrap()
    }

    /// Hangs up once `until` is done.
    async fn reader_that_leaves(&self, until: impl Future<Output = ()>) {
        async {
            self.reader().await;
            panic!("the reader was let go first");
        }
        .or(until)
        .await;
    }

    async fn attempts(&self, count: u8) {
        stream::iter(0..count)
            .then(|_| async {
                drop(connect(self.port).await);
                until(&self.observer, |kind| {
                    matches!(kind, EventKind::AttemptEnded { .. }).then_some(())
                })
                .await;
            })
            .collect::<Vec<()>>()
            .await;
    }
}

fn connected(kind: &EventKind) -> Option<()> {
    matches!(kind, EventKind::DeviceConnected { .. }).then_some(())
}

/// Whether the answer has a limit.
fn asked(kind: &EventKind) -> Option<bool> {
    match kind {
        EventKind::ConfirmationRequested { remaining } => Some(remaining.is_some()),
        _ => None,
    }
}

fn gone(kind: &EventKind) -> Option<Departure> {
    match kind {
        EventKind::ReaderGone { why, .. } => Some(why.clone()),
        _ => None,
    }
}

fn both_delivered(report: &SessionReport) {
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(
        outcomes(report),
        [Fate::Delivered, Fate::Delivered].map(BookOutcome::Sent)
    );
}

#[test]
fn books_chosen_before_a_reader_comes_go_to_the_first_that_does() {
    let (report, received) = choosing(options(Admission::Open), async |choosing| {
        assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
        choosing.reader().await
    });
    both_delivered(&report);
    assert_eq!(received.books.len(), 2);
}

#[test]
fn a_reader_confirmed_while_the_books_are_chosen_gets_them_without_another_question() {
    let (report, (received, limited)) = choosing(options(CONFIRM), async |choosing| {
        future::zip(choosing.reader(), async {
            let limited = until(&choosing.observer, asked).await;
            choosing.confirm(true).await;
            assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
            until(&choosing.observer, |kind| match kind {
                EventKind::ConfirmationRequested { .. } => panic!("asked again"),
                EventKind::BookStarted { .. } => Some(()),
                _ => None,
            })
            .await;
            limited
        })
        .await
    });
    both_delivered(&report);
    assert_eq!(received.ending, Ending::Ejected);
    assert!(!limited, "nothing hurries the user while choosing");
}

#[test]
fn a_question_left_open_until_the_books_are_ready_then_has_the_users_limit() {
    let (report, _) = choosing(options(CONFIRM), async |choosing| {
        future::zip(choosing.reader(), async {
            assert!(!until(&choosing.observer, asked).await);
            assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
            assert!(until(&choosing.observer, asked).await);
            choosing.confirm(true).await;
        })
        .await
    });
    both_delivered(&report);
}

#[test]
fn an_accepted_reader_that_leaves_while_the_books_are_chosen_is_asked_about_again() {
    let (report, why) = choosing(options(CONFIRM), async |choosing| {
        choosing.reader_that_leaves(choosing.accept()).await;
        let why = until(&choosing.observer, gone).await;
        assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
        future::zip(choosing.reader(), choosing.accept()).await;
        why
    });
    both_delivered(&report);
    assert_eq!(report.attempts, 0);
    assert!(matches!(why, Departure::Left(_)), "{why:?}");
}

#[test]
fn a_reader_turned_away_while_the_books_are_chosen_ends_nothing() {
    let (report, (received, why)) = choosing(options(CONFIRM), async |choosing| {
        let turned_away = future::zip(choosing.reader(), async {
            until(&choosing.observer, asked).await;
            choosing.confirm(false).await;
            until(&choosing.observer, gone).await
        })
        .await;
        choosing.cancel().await;
        turned_away
    });
    assert_eq!(received.ending, Ending::Ejected);
    assert_eq!(why, Departure::TurnedAway);
    assert_eq!(report.reason, ReportReason::Cancelled);
    assert_eq!(report.device, None);
    assert_eq!(*report.books, []);
}

#[test]
fn a_reader_turned_away_before_it_is_offered_the_books_ends_nothing() {
    let own = SendOptions {
        connect_timeout: Milliseconds(1_000),
        ..options(CONFIRM)
    };
    let (report, why) = choosing(own, async |choosing| {
        let slow_to_part = ReaderScript {
            holds_eject: Some(core::time::Duration::from_millis(1_500)),
            ..ReaderScript::default()
        };
        let (_, why) = future::zip(choosing.reader_with(&slow_to_part), async {
            until(&choosing.observer, asked).await;
            choosing.confirm(false).await;
            assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
            until(&choosing.observer, gone).await
        })
        .await;
        future::zip(choosing.reader(), choosing.accept()).await;
        why
    });
    both_delivered(&report);
    assert_eq!(why, Departure::TurnedAway);
}

#[test]
fn each_connection_has_a_challenge_of_its_own() {
    use calibre_files_protocol::Password;

    let own = options(Admission::Password(Password::new("right").unwrap()));
    let (_, [first, second]) = choosing(own, async |choosing| {
        let wrong = ReaderScript {
            password: Some("wrong".into()),
            ..ReaderScript::default()
        };
        let greeted = async || choosing.reader_with(&wrong).await.heard[0].clone();
        let greetings = [greeted().await, greeted().await];
        choosing.cancel().await;
        greetings
    });
    assert_ne!(first, second);
}

#[test]
fn a_reader_turned_away_once_the_books_are_ready_ends_the_send() {
    use calibre_files_core::DeclineReason;

    let (report, _) = choosing(options(CONFIRM), async |choosing| {
        future::zip(choosing.reader(), async {
            assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
            while !until(&choosing.observer, asked).await {}
            choosing.confirm(false).await;
        })
        .await
    });
    assert_eq!(report.reason, ReportReason::Declined(DeclineReason::User));
    assert_eq!(
        outcomes(&report),
        [Fate::NotSent, Fate::NotSent].map(BookOutcome::Sent)
    );
}

#[test]
fn a_stop_while_the_books_are_chosen_lets_the_reader_go() {
    let (report, received) = choosing(options(Admission::Open), async |choosing| {
        future::zip(choosing.reader(), async {
            until(&choosing.observer, connected).await;
            choosing.cancel().await;
        })
        .await
        .0
    });
    assert_eq!(received.ending, Ending::Ejected);
    assert_eq!(report.reason, ReportReason::Cancelled);
    assert_eq!(*report.books, []);
}

#[test]
fn a_book_with_the_name_of_an_earlier_one_is_left_out() {
    let (report, _) = choosing(options(Admission::Open), async |choosing| {
        let twice = [0, 0, 1].map(|index| choosing.books[index].clone());
        assert_eq!(choosing.send(&twice).await, Ok(Chosen));
        choosing.reader().await
    });
    assert_eq!(
        outcomes(&report),
        [
            BookOutcome::Sent(Fate::Delivered),
            BookOutcome::SameNameAs(BookIndex(0)),
            BookOutcome::Sent(Fate::Delivered),
        ]
    );
}

fn nameless() -> Box<[BookFile]> {
    Box::new([BookFile("no-extension".into())])
}

#[rstest]
#[case::without_a_reader(false)]
#[case::and_the_reader_is_let_go(true)]
fn nothing_that_can_be_sent_ends_the_session(#[case] with_reader: bool) {
    let (report, received) = choosing(options(Admission::Open), async move |choosing| {
        let sends = async {
            if with_reader {
                until(&choosing.observer, connected).await;
            }
            assert_eq!(choosing.send(&nameless()).await, Ok(Chosen));
        };
        if with_reader {
            Some(future::zip(choosing.reader(), sends).await.0)
        } else {
            sends.await;
            None
        }
    });
    assert_eq!(report.reason, ReportReason::NothingToSend);
    assert_eq!(outcomes(&report), [BookOutcome::NoExtension]);
    assert_eq!(
        received.map(|received| received.ending),
        with_reader.then_some(Ending::Ejected)
    );
}

#[test]
fn nothing_that_can_be_sent_ends_a_session_in_a_handshake() {
    use futures_lite::AsyncReadExt;

    let (report, ()) = choosing(options(Admission::Open), async |choosing| {
        let mut link = connect(choosing.port).await;
        link.readable().await.unwrap();
        assert_eq!(choosing.send(&nameless()).await, Ok(Chosen));
        link.read_to_end(&mut Vec::new()).await.unwrap();
    });
    assert_eq!(report.reason, ReportReason::NothingToSend);
}

#[test]
fn ten_failed_attempts_while_the_books_are_chosen_end_the_session() {
    let (report, sent) = choosing(options(Admission::Open), async |choosing| {
        choosing.attempts(10).await;
        choosing.send(&choosing.books).await
    });
    assert_eq!(report.reason, ReportReason::AttemptsExhausted);
    assert_eq!(report.attempts, 10);
    assert_eq!(sent, Err(SendChosenError::UnknownSession));
}

#[test]
fn attempts_that_failed_while_the_books_were_chosen_no_longer_count() {
    let (report, ()) = choosing(options(Admission::Open), async |choosing| {
        choosing.attempts(9).await;
        assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
        choosing.attempts(9).await;
        choosing.reader().await;
    });
    both_delivered(&report);
    assert_eq!(report.attempts, 9);
}

#[test]
fn the_connect_timeout_starts_when_the_books_are_ready() {
    use calibre_files_core::{Deadline, DeadlineKind, ExtendError, ExtendTimeout};
    use core::time::Duration;

    let (report, (while_choosing, once_ready)) = choosing(
        SendOptions {
            connect_timeout: Milliseconds(500),
            ..options(Admission::Open)
        },
        async |choosing| {
            let extend = || {
                choosing.core.request(ExtendTimeout {
                    session: SESSION,
                    by: Milliseconds(100),
                })
            };
            async_io::Timer::after(Duration::from_millis(1_000)).await;
            let while_choosing = extend().await;
            assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
            let mut once_ready = extend().await;
            while once_ready.is_err() {
                async_io::Timer::after(Duration::from_millis(10)).await;
                once_ready = extend().await;
            }
            (while_choosing, once_ready)
        },
    );
    assert_eq!(report.reason, ReportReason::NoDevice);
    assert_eq!(while_choosing, Err(ExtendError::NothingToExtend));
    assert!(
        matches!(
            once_ready,
            Ok(Deadline {
                which: DeadlineKind::Connect,
                remaining: Milliseconds(1..=600)
            })
        ),
        "{once_ready:?}"
    );
}

#[test]
fn books_are_chosen_once_and_within_the_limits_of_a_send() {
    use calibre_files_protocol::Books;

    let (report, ()) = choosing(options(Admission::Open), async |choosing| {
        assert_eq!(choosing.send(&[]).await, Err(SendChosenError::NoBooks));
        assert_eq!(
            choosing
                .send(&vec![
                    choosing.books[0].clone();
                    Books::MAX.saturating_add(1)
                ])
                .await,
            Err(SendChosenError::TooManyBooks { most: Books::MAX })
        );
        assert_eq!(
            choosing
                .core
                .request(SendChosen {
                    session: SessionId(2),
                    books: choosing.books.clone(),
                })
                .await,
            Err(SendChosenError::UnknownSession)
        );
        assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
        assert_eq!(
            choosing.send(&choosing.books).await,
            Err(SendChosenError::AlreadyChosen)
        );
        choosing.cancel().await;
        assert_eq!(
            choosing.send(&choosing.books).await,
            Err(SendChosenError::UnknownSession)
        );
    });
    assert_eq!(report.reason, ReportReason::Cancelled);
}

#[test]
fn a_session_that_is_being_stopped_takes_no_books() {
    let (report, _) = choosing(options(Admission::Open), async |choosing| {
        future::zip(choosing.reader(), async {
            until(&choosing.observer, connected).await;
            let stopping = choosing.core.request(Cancel { session: SESSION });
            assert_eq!(
                choosing.send(&choosing.books).await,
                Err(SendChosenError::UnknownSession)
            );
            stopping.await.unwrap();
        })
        .await
    });
    assert_eq!(*report.books, []);
}

#[test]
fn a_send_that_started_with_its_books_takes_no_others() {
    use calibre_files_core::StartSend;

    let (while_read, while_listening) = in_time(|| {
        let dir = tempfile::tempdir().unwrap();
        let books = write_books(dir.path(), &[("One - Ann.txt", TEXT_BOOK)]);
        let core = Core::new();
        let observer = core.observe();
        let more = || {
            core.request(SendChosen {
                session: SESSION,
                books: books.clone(),
            })
        };
        let sending = core.request(StartSend {
            books: books.clone(),
            options: options(Admission::Open),
        });
        let while_read = more();
        async_io::block_on(future::zip(sending, async {
            let while_read = while_read.await;
            listening(&observer).await;
            let while_listening = more().await;
            core.request(Cancel { session: SESSION }).await.unwrap();
            (while_read, while_listening)
        }))
        .1
    });
    assert_eq!(while_read, Err(SendChosenError::AlreadyChosen));
    assert_eq!(while_listening, Err(SendChosenError::AlreadyChosen));
}

#[cfg(target_os = "linux")]
mod while_a_chosen_book_is_read {
    use core::time::Duration;

    use calibre_files_test_support::{Fifo, Heard};

    use super::*;

    fn stuck(dir: &tempfile::TempDir) -> Fifo {
        Fifo::never_opens(&dir.path().join("Stuck - Cid.txt")).unwrap()
    }

    async fn chosen_once_connected(choosing: &Choosing<'_>, stuck: &Fifo) {
        until(&choosing.observer, connected).await;
        let books = [choosing.books.first().unwrap().clone(), stuck.book()];
        assert_eq!(choosing.send(&books).await, Ok(Chosen));
    }

    #[test]
    fn a_reader_that_leaves_is_waited_for_again_for_longer_than_the_connect_timeout() {
        let own = SendOptions {
            connect_timeout: Milliseconds(2_000),
            ..options(Admission::Open)
        };
        let (report, why) = choosing(own, async |choosing| {
            let dir = tempfile::tempdir().unwrap();
            let stuck = stuck(&dir);
            choosing
                .reader_that_leaves(chosen_once_connected(&choosing, &stuck))
                .await;
            let why = until(&choosing.observer, gone).await;
            async_io::Timer::after(Duration::from_millis(3_000)).await;
            while !stuck.lets_go() {
                async_io::Timer::after(Duration::from_millis(10)).await;
            }
            choosing.reader().await;
            why
        });
        assert_eq!(
            why,
            Departure::Left(SessionError::PeerClosed { awaiting: None })
        );
        assert_eq!(report.reason, ReportReason::Completed);
        assert_eq!(report.books[0].outcome, BookOutcome::Sent(Fate::Delivered));
    }

    #[test]
    fn the_reader_is_kept_and_a_stop_does_not_wait_for_the_book() {
        let (report, received) = choosing(options(Admission::Open), async |choosing| {
            let dir = tempfile::tempdir().unwrap();
            let stuck = stuck(&dir);
            future::zip(choosing.reader(), async {
                chosen_once_connected(&choosing, &stuck).await;
                async_io::Timer::after(Duration::from_millis(5_500)).await;
                choosing.cancel().await;
            })
            .await
            .0
        });
        assert_eq!(report.reason, ReportReason::Cancelled);
        assert_eq!(
            report
                .books
                .iter()
                .map(|book| (book.lpath.is_some(), book.outcome.clone()))
                .collect::<Vec<_>>(),
            [true, false].map(|read| (read, BookOutcome::Sent(Fate::NotSent)))
        );
        assert_eq!(received.ending, Ending::Ejected);
        assert!(received.heard.contains(&Heard::Noop), "{received:?}");
    }
}
