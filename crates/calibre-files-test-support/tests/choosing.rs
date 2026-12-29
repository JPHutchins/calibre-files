// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use calibre_files_core::{
    Admission, BookFile, BookIndex, BookOutcome, Cancel, Chosen, Core, Departure, Event, EventKind,
    Fate, ListFault, Listen, Mark, MarkBooks, MarkError, Marked, Milliseconds, Observer, Pending,
    ReportReason, SendChosen, SendChosenError, SendOptions, SessionError, SessionId, SessionReport,
    Version,
};
use calibre_files_test_support::{Ending, Listed, ReaderScript, Received, session};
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

    fn mark(&self, books: &[BookFile]) -> Pending<'_, MarkBooks> {
        self.core.request(MarkBooks {
            session: SESSION,
            books: books.into(),
        })
    }

    /// The events with marks until `marking` is done, once the reader has told its list.
    async fn marks(&self, books: &[BookFile]) -> Vec<Box<[Mark]>> {
        assert_eq!(self.mark(books).await, Ok(Marked::All));
        stream::repeat(())
            .then(|()| future::poll_once(self.observer.next()))
            .map_while(Option::flatten)
            .filter_map(|event| match event.kind {
                EventKind::BooksMarked { marks } => Some(marks),
                _ => None,
            })
            .collect()
            .await
    }

    /// Hangs up once `until` is done.
    async fn reader_that_leaves<T>(&self, until: impl Future<Output = T>) -> T {
        async {
            self.reader().await;
            panic!("the reader was let go first");
        }
        .or(until)
        .await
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

fn ended(kind: &EventKind) -> Option<()> {
    matches!(kind, EventKind::SessionEnded { .. }).then_some(())
}

fn list_read(kind: &EventKind) -> Option<()> {
    (*kind == EventKind::ListRead).then_some(())
}

fn uuid(bytes: &[u8]) -> Box<str> {
    use calibre_files_book::book_uuid;

    book_uuid(&mut std::io::Cursor::new(bytes))
        .unwrap()
        .to_string()
        .into()
}

fn listing(books: &[(&str, &[u8])]) -> ReaderScript {
    ReaderScript {
        accepted_extensions: Box::new(["txt".into()]),
        listed: books
            .iter()
            .map(|(lpath, bytes)| Listed {
                uuid: uuid(bytes),
                lpath: (*lpath).into(),
            })
            .collect(),
        ..ReaderScript::default()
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

#[rstest]
#[case::which_hangs_up(b"", false)]
#[case::which_answers_nonsense(b"2[]", true)]
fn a_handshake_that_fails_once_nothing_can_be_sent_ends_the_session(
    #[case] answer: &'static [u8],
    #[case] is_told: bool,
) {
    use futures_lite::AsyncWriteExt;

    let (report, told) = choosing(options(Admission::Open), async move |choosing| {
        let mut link = connect(choosing.port).await;
        link.readable().await.unwrap();
        assert_eq!(choosing.send(&nameless()).await, Ok(Chosen));
        async_io::Timer::after(core::time::Duration::from_millis(200)).await;
        link.write_all(answer).await.unwrap();
        drop(link);
        until(&choosing.observer, |kind| match kind {
            EventKind::AttemptEnded { .. } => Some(true),
            EventKind::SessionEnded { .. } => Some(false),
            _ => None,
        })
        .await
    });
    assert_eq!(report.reason, ReportReason::NothingToSend);
    assert_eq!(told, is_told);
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

#[test]
fn a_mark_says_what_a_send_then_finds() {
    use calibre_files_core::Replace;

    let (_, ((same, different), compared)) = choosing(
        SendOptions {
            replace: Replace::Ask {
                timeout: Milliseconds(10),
            },
            ..options(Admission::Open)
        },
        async |choosing| {
            let dir = tempfile::tempdir().unwrap();
            let books = write_books(
                dir.path(),
                &[
                    ("No Extension", b"same"),
                    ("Same - Ann.txt", b"same"),
                    ("Other Case - Ann.txt", b"same"),
                    ("New - Ann.txt", b"same"),
                    ("Different - Ann.txt", b"ours"),
                    ("Twice The Same - Ann.txt", b"same"),
                    ("Twice - Ann.txt", b"same"),
                    ("Other Format - Ann.pdf", b"same"),
                ],
            );
            let on_reader = listing(&[
                ("Same - Ann.txt", b"same"),
                ("OTHER CASE - ann.TXT", b"same"),
                ("Different - Ann.txt", b"theirs"),
                ("Twice The Same - Ann.txt", b"same"),
                ("Twice The Same - Ann.txt", b"same"),
                ("Twice - Ann.txt", b"same"),
                ("Twice - Ann.txt", b"theirs"),
                ("Other Format - Ann.pdf", b"same"),
                ("Not Here - Ann.txt", b"same"),
            ]);
            future::zip(choosing.reader_with(&on_reader), async {
                until(&choosing.observer, list_read).await;
                let marks = choosing.marks(&books).await.concat();
                let marked = |version| -> Vec<BookIndex> {
                    marks
                        .iter()
                        .filter(|mark| mark.version == version)
                        .map(|mark| {
                            BookIndex::of(books.iter().position(|book| *book == mark.file).unwrap())
                        })
                        .collect()
                };
                assert_eq!(choosing.send(&books).await, Ok(Chosen));
                (
                    (marked(Version::Same), marked(Version::Different)),
                    until(&choosing.observer, |kind| match kind {
                        EventKind::BooksCompared { same, different } => {
                            Some((same.to_vec(), different.to_vec()))
                        }
                        _ => None,
                    })
                    .await,
                )
            })
            .await
            .1
        },
    );
    assert_eq!(same, [1, 2, 5].map(BookIndex));
    assert_eq!(different, [4, 6].map(BookIndex));
    assert_eq!((same, different), compared);
}

/// 50 ms, less the part of a millisecond that the core's clock leaves out.
#[test]
fn events_with_marks_are_49_ms_apart_or_more() {
    use std::time::Instant;

    let (_, (events, marks, took)) = choosing(options(Admission::Open), async |choosing| {
        let on_reader = listing(&[("One - Ann.txt", TEXT_BOOK)]);
        future::zip(choosing.reader_with(&on_reader), async {
            until(&choosing.observer, list_read).await;
            let start = Instant::now();
            let marks = choosing.marks(&vec![choosing.books[0].clone(); 300]).await;
            let took = start.elapsed();
            choosing.cancel().await;
            (marks.len(), marks.concat().len(), took)
        })
        .await
        .1
    });
    assert_eq!(marks, 300);
    assert!(
        (events as u128) <= took.as_millis() / 49 + 1,
        "{events} events in {took:?}"
    );
}

#[test]
fn nothing_is_marked_without_a_list_or_once_the_books_are_chosen() {
    use calibre_files_test_support::ListFault as Fault;

    let (_, ()) = choosing(options(Admission::Open), async |choosing| {
        let not_read = Err(MarkError::ListNotRead);
        let books = &choosing.books;
        assert_eq!(choosing.mark(books).await, not_read);
        let broken = ReaderScript {
            list_fault: Some(Fault::OpensWithError),
            ..listing(&[("One - Ann.txt", TEXT_BOOK)])
        };
        async {
            choosing.reader_with(&broken).await;
        }
        .or(async {
            until(&choosing.observer, |kind| {
                (*kind
                    == EventKind::ListUnread {
                        fault: ListFault::Broken,
                    })
                .then_some(())
            })
            .await;
            assert_eq!(choosing.mark(books).await, not_read);
        })
        .await;
        until(&choosing.observer, gone).await;
        assert_eq!(choosing.mark(books).await, not_read);
        future::zip(choosing.reader(), async {
            until(&choosing.observer, list_read).await;
            assert_eq!(choosing.mark(&[]).await, Ok(Marked::All));
            assert_eq!(choosing.send(books).await, Ok(Chosen));
            assert_eq!(choosing.mark(books).await, not_read);
        })
        .await;
        until(&choosing.observer, ended).await;
        assert_eq!(choosing.mark(books).await, Err(MarkError::UnknownSession));
    });
}

/// Longer than any test runs.
fn endless(dir: &tempfile::TempDir, name: &str) -> BookFile {
    let path = dir.path().join(name);
    std::fs::File::create(&path)
        .unwrap()
        .set_len(1 << 40)
        .unwrap();
    BookFile(path.to_str().unwrap().into())
}

#[test]
fn only_a_book_with_a_name_on_the_list_is_read_to_its_end_and_a_later_request_stops_that() {
    let (_, (replaced, marks)) = choosing(options(Admission::Open), async |choosing| {
        let dir = tempfile::tempdir().unwrap();
        let on_reader = listing(&[("One - Ann.txt", TEXT_BOOK), ("Listed - Ann.txt", b"")]);
        future::zip(choosing.reader_with(&on_reader), async {
            until(&choosing.observer, list_read).await;
            let unlisted = endless(&dir, "Unlisted - Ann.txt");
            assert_eq!(*choosing.marks(&[unlisted]).await, []);
            future::zip(choosing.mark(&[endless(&dir, "Listed - Ann.txt")]), async {
                async_io::Timer::after(core::time::Duration::from_millis(100)).await;
                let marks = choosing.marks(&choosing.books).await;
                choosing.cancel().await;
                marks
            })
            .await
        })
        .await
        .1
    });
    assert_eq!(replaced, Ok(Marked::GivenUp));
    assert_eq!(
        marks
            .concat()
            .iter()
            .map(|mark| mark.version)
            .collect::<Vec<_>>(),
        [Version::Same]
    );
}

#[cfg(target_os = "linux")]
mod while_a_marked_book_is_stuck {
    use calibre_files_core::{ValidateInputs, Validated};
    use calibre_files_test_support::Fifo;

    use super::*;

    async fn once_the_list_is_read(choosing: &Choosing<'_>) -> tempfile::TempDir {
        until(&choosing.observer, list_read).await;
        tempfile::tempdir().unwrap()
    }

    async fn once_stuck() {
        async_io::Timer::after(core::time::Duration::from_millis(100)).await;
    }

    #[test]
    fn the_chosen_books_are_read_and_sent() {
        let (report, marked) = choosing(options(Admission::Open), async |choosing| {
            future::zip(choosing.reader(), async {
                let dir = once_the_list_is_read(&choosing).await;
                let stuck = Fifo::never_opens(&dir.path().join("Stuck - Cid.txt")).unwrap();
                let marking = choosing.mark(&[stuck.book()]);
                once_stuck().await;
                assert_eq!(choosing.send(&choosing.books).await, Ok(Chosen));
                until(&choosing.observer, ended).await;
                marking.await
            })
            .await
            .1
        });
        both_delivered(&report);
        assert_eq!(marked, Ok(Marked::GivenUp));
    }

    #[test]
    fn the_books_of_a_later_request_are_marked() {
        let (_, (marked, marks)) = choosing(options(Admission::Open), async |choosing| {
            let on_reader = listing(&[("One - Ann.txt", TEXT_BOOK)]);
            future::zip(choosing.reader_with(&on_reader), async {
                let dir = once_the_list_is_read(&choosing).await;
                let stuck = Fifo::never_opens(&dir.path().join("Stuck - Cid.txt")).unwrap();
                let marking = choosing.mark(&[stuck.book()]);
                once_stuck().await;
                let marks = choosing.marks(&choosing.books).await;
                choosing.cancel().await;
                (marking.await, marks)
            })
            .await
            .1
        });
        assert_eq!(marked, Ok(Marked::GivenUp));
        assert_eq!(marks.concat().len(), 1);
    }

    fn check<'a>(choosing: &Choosing<'a>) -> Pending<'a, ValidateInputs> {
        choosing.core.request(ValidateInputs {
            books: choosing.books.clone(),
        })
    }

    #[test]
    fn other_files_are_checked_while_the_mark_is_still_wanted() {
        let (_, (checked, waits)) = choosing(options(Admission::Open), async |choosing| {
            future::zip(choosing.reader(), async {
                let dir = once_the_list_is_read(&choosing).await;
                let stuck = Fifo::never_opens(&dir.path().join("Stuck - Cid.txt")).unwrap();
                let mut marking = choosing.mark(&[stuck.book()]);
                once_stuck().await;
                let checked = check(&choosing).await;
                let waits = future::poll_once(&mut marking).await.is_none();
                choosing.cancel().await;
                (checked, waits)
            })
            .await
            .1
        });
        assert_eq!(checked, Ok(Validated));
        assert!(waits, "the mark is not given up for it");
    }

    #[rstest]
    #[case::and_were_asked_for_before(true)]
    #[case::and_are_asked_for_after(false)]
    fn other_files_are_checked_once_the_reader_left(#[case] before: bool) {
        let (_, checked) = choosing(options(Admission::Open), async move |choosing| {
            let (_stuck, checking) = choosing
                .reader_that_leaves(async {
                    let dir = once_the_list_is_read(&choosing).await;
                    let stuck = Fifo::never_opens(&dir.path().join("Stuck - Cid.txt")).unwrap();
                    drop(choosing.mark(&[stuck.book()]));
                    once_stuck().await;
                    let mut checking = before.then(|| check(&choosing));
                    if let Some(checking) = &mut checking {
                        assert!(future::poll_once(checking).await.is_none());
                    }
                    ((dir, stuck), checking)
                })
                .await;
            until(&choosing.observer, gone).await;
            let checked = checking.unwrap_or_else(|| check(&choosing)).await;
            choosing.cancel().await;
            checked
        });
        assert_eq!(checked, Ok(Validated));
    }

    #[test]
    fn a_reader_that_leaves_gives_it_up() {
        let (_, marked) = choosing(options(Admission::Open), async |choosing| {
            let (_stuck, marking) = choosing
                .reader_that_leaves(async {
                    let dir = once_the_list_is_read(&choosing).await;
                    let stuck = Fifo::never_opens(&dir.path().join("Stuck - Cid.txt")).unwrap();
                    let marking = choosing.mark(&[stuck.book()]);
                    once_stuck().await;
                    ((dir, stuck), marking)
                })
                .await;
            let marked = marking.await;
            choosing.cancel().await;
            marked
        });
        assert_eq!(marked, Ok(Marked::GivenUp));
    }
}

#[cfg(target_os = "linux")]
mod while_a_chosen_book_is_read {
    use core::time::Duration;

    use calibre_files_core::{Deadline, DeadlineKind, ExtendError, ExtendTimeout};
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

    #[rstest]
    #[case::without_a_reader(Admission::Open, DeadlineKind::Connect)]
    #[case::with_the_question_open(CONFIRM, DeadlineKind::Confirmation)]
    fn time_that_is_asked_for_is_given_once_it_is(
        #[case] admission: Admission,
        #[case] which: DeadlineKind,
    ) {
        let own = SendOptions {
            connect_timeout: Milliseconds(30_000),
            ..options(admission)
        };
        let (_, extended) = choosing(own, async move |choosing| {
            let dir = tempfile::tempdir().unwrap();
            let stuck = stuck(&dir);
            let extends = async {
                if which == DeadlineKind::Confirmation {
                    until(&choosing.observer, asked).await;
                }
                let books = [choosing.books.first().unwrap().clone(), stuck.book()];
                assert_eq!(choosing.send(&books).await, Ok(Chosen));
                let more = |by| {
                    choosing.core.request(ExtendTimeout {
                        session: SESSION,
                        by: Milliseconds(by),
                    })
                };
                let mut both = Box::pin(future::zip(more(60_000), more(240_000)));
                assert!(future::poll_once(&mut both).await.is_none());
                while !stuck.lets_go() {
                    async_io::Timer::after(Duration::from_millis(10)).await;
                }
                let both = both.await;
                choosing.cancel().await;
                both
            };
            if which == DeadlineKind::Confirmation {
                future::zip(choosing.reader(), extends).await.1
            } else {
                extends.await
            }
        });
        assert_eq!(extended.0, extended.1);
        assert!(
            matches!(
                extended.0,
                Ok(Deadline { which: given, remaining: Milliseconds(310_000..=330_000) })
                    if given == which
            ),
            "{extended:?}"
        );
    }

    #[test]
    fn the_reader_is_kept_and_a_stop_does_not_wait_for_the_book() {
        let (report, received) = choosing(options(Admission::Open), async |choosing| {
            let dir = tempfile::tempdir().unwrap();
            let stuck = stuck(&dir);
            future::zip(choosing.reader(), async {
                chosen_once_connected(&choosing, &stuck).await;
                async_io::Timer::after(Duration::from_millis(5_500)).await;
                let mut more = choosing.core.request(ExtendTimeout {
                    session: SESSION,
                    by: Milliseconds(1),
                });
                assert!(future::poll_once(&mut more).await.is_none());
                let mut cancelling = Box::pin(choosing.cancel());
                assert!(future::poll_once(&mut cancelling).await.is_none());
                assert_eq!(more.await, Err(ExtendError::NothingToExtend));
                assert!(future::poll_once(&mut cancelling).await.is_none());
                cancelling.await;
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
