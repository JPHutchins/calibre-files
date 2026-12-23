// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::rc::Rc;

use calibre_files_core::{Admission, Cancel, Core, ReportReason, SessionId, StartSend};
use calibre_files_test_support::Chunked;
use common::{TEXT_BOOK, options, write_books};
use futures_lite::future;

const SESSION: SessionId = SessionId(1);
const BOOKS: [(&str, &[u8]); 2] = [
    ("First - Ann.txt", TEXT_BOOK),
    ("Second - Bea.txt", TEXT_BOOK),
];

fn asking_after_the_first_book(request: impl Fn(&Core<Chunked>) + 'static) -> Rc<Core<Chunked>> {
    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let hooks = chunked.hooks();
    let core = Rc::new(Core::with_hooks(chunked));
    let weak = Rc::downgrade(&core);
    hooks.arm_prepared(
        1,
        Box::new(move || {
            if let Some(core) = weak.upgrade() {
                request(&core);
            }
        }),
    );
    core
}

#[test]
fn the_session_is_announced_before_a_book_is_read() {
    use core::cell::RefCell;

    use calibre_files_core::{Event, EventKind, Observer};

    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &BOOKS);
    let observer: Rc<RefCell<Option<Observer<Event>>>> = Rc::default();
    let announced = Rc::new(RefCell::new(None));
    let (watching, heard) = (Rc::clone(&observer), Rc::clone(&announced));
    let core = asking_after_the_first_book(move |core| {
        heard.replace(
            watching
                .borrow()
                .as_ref()
                .and_then(|observer| future::block_on(future::poll_once(observer.next())))
                .flatten(),
        );
        drop(core.request(Cancel { session: SESSION }));
    });
    observer.replace(Some(core.observe()));
    let report = async_io::block_on(core.request(StartSend {
        books,
        options: options(Admission::Open),
    }));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert_eq!(
        announced.take(),
        Some(Event {
            session: SESSION,
            kind: EventKind::SessionCreated { books: 2 },
        })
    );
}

#[test]
fn a_cancel_during_preparation_ends_the_session_before_it_listens() {
    use calibre_files_core::{BookOutcome, EventKind, Fate};
    use common::events;

    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &BOOKS);
    let core = asking_after_the_first_book(|core| {
        drop(core.request(Cancel { session: SESSION }));
    });
    let observer = core.observe();
    let (report, seen) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        events(&observer),
    ));
    let report = report.unwrap();
    assert_eq!(report.reason, ReportReason::Cancelled);
    assert_eq!(
        report
            .books
            .iter()
            .map(|book| (book.lpath.is_some(), book.outcome.clone()))
            .collect::<Vec<_>>(),
        [true, false].map(|read| (read, BookOutcome::Sent(Fate::NotSent))),
        "only the first was read"
    );
    assert!(
        !seen
            .iter()
            .any(|kind| matches!(kind, EventKind::Listening { .. })),
        "{seen:?}"
    );
}

#[test]
fn an_extension_during_preparation_extends_the_connect_deadline() {
    use calibre_files_core::{Deadline, DeadlineKind, ExtendTimeout, Milliseconds, SendOptions};
    use common::listening;

    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &BOOKS);
    let core = asking_after_the_first_book(|core| {
        drop(core.request(ExtendTimeout {
            session: SESSION,
            by: Milliseconds(60_000),
        }));
    });
    let observer = core.observe();
    let (report, now) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: SendOptions {
                connect_timeout: Milliseconds(1_000),
                ..options(Admission::Open)
            },
        }),
        async {
            listening(&observer).await;
            let now = core
                .request(ExtendTimeout {
                    session: SESSION,
                    by: Milliseconds(0),
                })
                .await;
            drop(core.request(Cancel { session: SESSION }).await);
            now
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    let Ok(Deadline {
        which: DeadlineKind::Connect,
        remaining,
    }) = now
    else {
        panic!("expected the connect deadline, got {now:?}");
    };
    assert!(
        remaining.0 > 59_000,
        "the deadline is the 1 000 ms asked for plus the 60 000 ms extension: {remaining:?}"
    );
}

#[test]
fn the_first_of_the_books_with_one_name_is_sent_and_the_others_name_it() {
    use calibre_files_core::{BookIndex, BookOutcome, CoreTrace, EventKind, Fate, Trace};
    use calibre_files_test_support::{ReaderScript, session};
    use common::{connect, events, outcomes, until};

    let dir = tempfile::tempdir().unwrap();
    let names = ["a", "b", "c"].map(|folder| {
        std::fs::create_dir(dir.path().join(folder)).unwrap();
        format!("{folder}/Dune - Herbert.txt")
    });
    let books = write_books(
        dir.path(),
        &[
            ("No Extension", TEXT_BOOK),
            (&names[0], TEXT_BOOK),
            (&names[1], b"other contents"),
            ("Emma - Austen.txt", TEXT_BOOK),
            (&names[2], TEXT_BOOK),
        ],
    );
    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
    let observer = core.observe();
    let listens = core.observe();
    let (report, received) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: options(Admission::Open),
        }),
        async {
            let port = until(&listens, |kind| match kind {
                EventKind::Listening { port, .. } => Some(*port),
                _ => None,
            })
            .await;
            session(connect(port).await, &ReaderScript::default()).await
        },
    ));
    let same_name = BookOutcome::SameNameAs(BookIndex(1));
    assert_eq!(
        outcomes(&report.unwrap()),
        [
            BookOutcome::NoExtension,
            BookOutcome::Sent(Fate::Delivered),
            same_name.clone(),
            BookOutcome::Sent(Fate::Delivered),
            same_name.clone(),
        ]
    );
    let titles: Vec<_> = received
        .unwrap()
        .books
        .iter()
        .map(|book| book.metadata.title.clone())
        .collect();
    assert_eq!(titles, ["Dune".into(), "Emma".into()]);
    let before_listening: Vec<EventKind> = async_io::block_on(events(&observer))
        .into_iter()
        .take_while(|kind| !matches!(kind, EventKind::Listening { .. }))
        .collect();
    assert_eq!(
        before_listening,
        [
            EventKind::SessionCreated { books: 5 },
            EventKind::BookFinished {
                index: BookIndex(2),
                outcome: same_name.clone(),
            },
            EventKind::BookFinished {
                index: BookIndex(4),
                outcome: same_name,
            },
        ]
    );
    let first = BookIndex(1);
    for book in [BookIndex(2), BookIndex(4)] {
        assert!(
            traces
                .borrow()
                .contains(&Trace::Core(CoreTrace::SameName { book, first }))
        );
    }
}
