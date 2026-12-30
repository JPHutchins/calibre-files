// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::path::Path;

use calibre_files_core::{
    AddBooks, AddBooksError, Added, Admission, BookFile, BookOutcome, Cancel, Core, Event,
    EventKind, Fate, Listen, Milliseconds, Observer, ReportReason, SendOptions, SessionId,
    SessionReport, StartSend,
};
use calibre_files_test_support::{ReaderScript, Received, session};
use common::{TEXT_BOOK, connect, in_time, listening, options, outcomes, until, write_books};
use futures_lite::future;

const SESSION: SessionId = SessionId(1);
const DELIVERED: BookOutcome = BookOutcome::Sent(Fate::Delivered);

struct Waiting<'a> {
    core: &'a Core,
    observer: Observer<Event>,
    port: u16,
    folder: &'a Path,
    more: Box<[BookFile]>,
}

fn waiting<T: Send + 'static>(
    options: SendOptions,
    adds: impl AsyncFnOnce(Waiting<'_>) -> T + Send + 'static,
) -> (SessionReport, T) {
    in_time(|| {
        let dir = tempfile::tempdir().unwrap();
        let more = write_books(
            dir.path(),
            &[("Two - Bea.txt", b"other"), ("Three - Cid.txt", b"third")],
        );
        let core = Core::new();
        let observer = core.observe();
        let (report, done) = async_io::block_on(future::zip(
            core.request(StartSend {
                books: write_books(dir.path(), &[("One - Ann.txt", TEXT_BOOK)]),
                options,
            }),
            async {
                let port = listening(&observer).await;
                adds(Waiting {
                    core: &core,
                    observer,
                    port,
                    folder: dir.path(),
                    more,
                })
                .await
            },
        ));
        (report.unwrap(), done)
    })
}

impl Waiting<'_> {
    async fn add(&self, books: &[BookFile]) -> Result<Added, AddBooksError> {
        self.core
            .request(AddBooks {
                session: SESSION,
                books: books.into(),
            })
            .await
    }

    async fn reader(&self) -> Received {
        session(connect(self.port).await, &ReaderScript::default())
            .await
            .unwrap()
    }

    async fn cancel(&self) {
        self.core
            .request(Cancel { session: SESSION })
            .await
            .unwrap();
    }
}

#[cfg(target_os = "linux")]
async fn once_read(slow: &calibre_files_test_support::Fifo) {
    while !slow.lets_go() {
        async_io::Timer::after(core::time::Duration::from_millis(5)).await;
    }
}

fn added(kind: &EventKind) -> Option<Box<[BookFile]>> {
    match kind {
        EventKind::BooksAdded { books } => Some(books.clone()),
        _ => None,
    }
}

#[test]
fn books_added_before_a_reader_comes_go_with_those_that_wait() {
    let (report, received) = waiting(options(Admission::Open), async |waiting| {
        assert_eq!(waiting.add(&waiting.more[..1]).await, Ok(Added));
        assert_eq!(
            *until(&waiting.observer, added).await,
            waiting.more[..1],
            "the event names the new books only"
        );
        assert_eq!(waiting.add(&waiting.more[1..]).await, Ok(Added));
        waiting.reader().await
    });
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(outcomes(&report), [DELIVERED, DELIVERED, DELIVERED]);
    assert_eq!(
        report
            .books
            .iter()
            .map(|book| Path::new(&*book.book.0).file_name().unwrap())
            .collect::<Vec<_>>(),
        ["One - Ann.txt", "Two - Bea.txt", "Three - Cid.txt"]
    );
    assert_eq!(received.books.len(), 3);
}

#[test]
fn books_added_while_the_first_ones_are_read_go_with_them() {
    use std::rc::Rc;

    use calibre_files_test_support::Chunked;

    let dir = tempfile::tempdir().unwrap();
    let books = write_books(
        dir.path(),
        &[("One - Ann.txt", TEXT_BOOK), ("Two - Bea.txt", b"other")],
    );
    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let hooks = chunked.hooks();
    let core = Rc::new(Core::with_hooks(chunked));
    let (weak, late) = (Rc::downgrade(&core), books[1].clone());
    hooks.arm_prepared(
        1,
        Box::new(move || {
            drop(weak.upgrade().unwrap().request(AddBooks {
                session: SESSION,
                books: Box::new([late.clone()]),
            }));
        }),
    );
    let observer = core.observe();
    let (report, _) = async_io::block_on(future::zip(
        core.request(StartSend {
            books: Box::new([books[0].clone()]),
            options: options(Admission::Open),
        }),
        async {
            let port = until(&observer, |kind| match kind {
                EventKind::Listening { port, .. } => Some(*port),
                _ => None,
            })
            .await;
            session(connect(port).await, &ReaderScript::default()).await
        },
    ));
    assert_eq!(outcomes(&report.unwrap()), [DELIVERED, DELIVERED]);
}

#[test]
fn the_time_to_connect_starts_anew_with_added_books() {
    use core::time::Duration;

    use calibre_files_core::{Deadline, ExtendTimeout};

    let own = SendOptions {
        connect_timeout: Milliseconds(5_000),
        ..options(Admission::Open)
    };
    let (_, remaining) = waiting(own, async |waiting| {
        async_io::Timer::after(Duration::from_millis(1_500)).await;
        waiting.add(&waiting.more).await.unwrap();
        let Deadline { remaining, .. } = waiting
            .core
            .request(ExtendTimeout {
                session: SESSION,
                by: Milliseconds(0),
            })
            .await
            .unwrap();
        waiting.cancel().await;
        remaining
    });
    assert!(remaining.0 > 3_500, "{remaining:?}");
}

#[cfg(target_os = "linux")]
#[test]
fn nobody_runs_out_of_time_to_connect_while_added_books_are_read() {
    use calibre_files_test_support::Fifo;

    let own = SendOptions {
        connect_timeout: Milliseconds(1_000),
        ..options(Admission::Open)
    };
    let (report, ()) = waiting(own, async |waiting| {
        let slow = Fifo::never_opens(&waiting.folder.join("Slow - Dee.txt")).unwrap();
        waiting.add(&[slow.book()]).await.unwrap();
        async_io::Timer::after(core::time::Duration::from_millis(1_500)).await;
        once_read(&slow).await;
        waiting.reader().await;
    });
    assert_eq!(report.reason, ReportReason::Completed);
}

#[test]
fn a_connection_closes_the_list_until_it_fails() {
    let (report, refused) = waiting(options(Admission::Open), async |waiting| {
        let link = connect(waiting.port).await;
        link.readable().await.unwrap();
        let refused = waiting.add(&waiting.more).await;
        drop(link);
        until(&waiting.observer, |kind| {
            matches!(kind, EventKind::AttemptEnded { .. }).then_some(())
        })
        .await;
        assert_eq!(waiting.add(&waiting.more).await, Ok(Added));
        waiting.reader().await;
        refused
    });
    assert_eq!(refused, Err(AddBooksError::ReaderConnected));
    assert_eq!(outcomes(&report), [DELIVERED, DELIVERED, DELIVERED]);
}

#[cfg(target_os = "linux")]
#[test]
fn a_reader_that_left_while_the_books_were_read_lets_more_be_added() {
    use calibre_files_test_support::Fifo;

    let (report, received) = waiting(options(Admission::Open), async |waiting| {
        let slow = Fifo::never_opens(&waiting.folder.join("Slow - Dee.txt")).unwrap();
        waiting.add(&[slow.book()]).await.unwrap();
        future::or(
            async {
                waiting.reader().await;
            },
            async {
                until(&waiting.observer, |kind| {
                    matches!(kind, EventKind::DeviceConnected { .. }).then_some(())
                })
                .await;
            },
        )
        .await;
        until(&waiting.observer, |kind| {
            matches!(kind, EventKind::ReaderGone { .. }).then_some(())
        })
        .await;
        assert_eq!(waiting.add(&waiting.more).await, Ok(Added));
        once_read(&slow).await;
        waiting.reader().await
    });
    assert_eq!(report.books.len(), 4);
    assert_eq!(outcomes(&report)[2..], [DELIVERED, DELIVERED]);
    assert!(received.books.len() >= 3);
}

#[cfg(target_os = "linux")]
#[test]
fn a_reader_that_connects_while_added_books_are_read_waits_for_them() {
    use calibre_files_test_support::Fifo;

    let (report, received) = waiting(options(Admission::Open), async |waiting| {
        let slow = Fifo::never_opens(&waiting.folder.join("Slow - Dee.txt")).unwrap();
        waiting.add(&waiting.more[..1]).await.unwrap();
        waiting.add(&[slow.book()]).await.unwrap();
        future::zip(waiting.reader(), async {
            until(&waiting.observer, |kind| {
                matches!(kind, EventKind::DeviceConnected { .. }).then_some(())
            })
            .await;
            assert_eq!(
                waiting.add(&waiting.more[1..]).await,
                Err(AddBooksError::ReaderConnected)
            );
            once_read(&slow).await;
        })
        .await
        .0
    });
    assert_eq!(report.books.len(), 3);
    assert_eq!(outcomes(&report)[..2], [DELIVERED, DELIVERED]);
    assert!(received.books.len() >= 2);
}

#[test]
fn what_cant_be_added_leaves_the_send_as_it_was() {
    use calibre_files_protocol::Books;

    let (report, ()) = waiting(options(Admission::Open), async |waiting| {
        let another = waiting
            .core
            .request(AddBooks {
                session: SessionId(2),
                books: waiting.more.clone(),
            })
            .await;
        assert_eq!(another, Err(AddBooksError::UnknownSession));
        assert_eq!(waiting.add(&[]).await, Err(AddBooksError::NoBooks));
        let too_many = vec![waiting.more[0].clone(); Books::MAX];
        assert_eq!(
            waiting.add(&too_many).await,
            Err(AddBooksError::TooManyBooks { most: Books::MAX })
        );
        waiting.reader().await;
    });
    assert_eq!(outcomes(&report), [DELIVERED]);
}

#[test]
fn as_many_books_as_a_send_takes_can_be_added() {
    use calibre_files_protocol::Books;

    let (report, ()) = waiting(options(Admission::Open), async |waiting| {
        let all = vec![waiting.more[0].clone(); Books::MAX - 1];
        assert_eq!(waiting.add(&all).await, Ok(Added));
        waiting.cancel().await;
    });
    assert_eq!(report.books.len(), Books::MAX);
}

#[test]
fn a_session_whose_books_arent_chosen_has_none_to_add_to() {
    let refused = in_time(|| {
        let core = Core::new();
        let observer = core.observe();
        async_io::block_on(future::zip(
            core.request(Listen {
                options: options(Admission::Open),
            }),
            async {
                listening(&observer).await;
                let refused = core
                    .request(AddBooks {
                        session: SESSION,
                        books: Box::new([BookFile("One - Ann.txt".into())]),
                    })
                    .await;
                core.request(Cancel { session: SESSION }).await.unwrap();
                refused
            },
        ))
        .1
    });
    assert_eq!(refused, Err(AddBooksError::NoneChosen));
}
