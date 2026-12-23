// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::time::Duration;

use calibre_files_core::{
    Admission, AnswerError, AnswerReplacement, BookFile, BookIndex, BookOutcome, Cancel, Core,
    CoreTrace, Deadline, DeadlineKind, Event, EventKind, ExtendTimeout, Fate, LeftOut,
    ListFault as Fault, Milliseconds, Observer, RefusedRequest, Replace, ReplacementAnswer,
    ReplacementQuestion, ReportReason, SendOptions, SessionId, SessionReport, StartSend, Trace,
};
use calibre_files_protocol::{MAX_LISTED, SessionError};
use calibre_files_test_support::{
    Chunked, Heard, ListFault, Listed, ReaderScript, Received, session,
};
use common::{
    TEXT_BOOK, connect, listening, options, outcomes, send_to_reader, until, write_books,
};
use futures_lite::future;
use rstest::rstest;

const SESSION: SessionId = SessionId(1);
const ASK: Replace = Replace::Ask {
    timeout: Milliseconds(60_000),
};
const BROKEN: ReplacementQuestion = ReplacementQuestion::SendAnyway {
    fault: Fault::Broken,
};
const DELIVERED: BookOutcome = BookOutcome::Sent(Fate::Delivered);
const DIFFERENT: BookOutcome = left_out(LeftOut::DifferentOnReader);

const fn left_out(why: LeftOut) -> BookOutcome {
    BookOutcome::Sent(Fate::LeftOut { why })
}

struct Books {
    _dir: tempfile::TempDir,
    files: Box<[BookFile]>,
    same: Listed,
    different: Listed,
}

/// The first can't be sent, so that the core's own indices differ from the user's; then one that
/// the reader has, one of which it has another version, and one it doesn't have.
fn books() -> Books {
    let dir = tempfile::tempdir().unwrap();
    let files = write_books(
        dir.path(),
        &[
            ("No Extension", TEXT_BOOK),
            ("Same - Ann.txt", b"same"),
            ("Different - Bea.txt", b"ours"),
            ("New - Cy.txt", b"new"),
        ],
    );
    let (_, received) = send_to_reader(
        &Core::new(),
        request(&files, Replace::Always),
        &ReaderScript::default(),
    );
    let [same, different, _] = received
        .unwrap()
        .books
        .iter()
        .map(|book| Listed {
            uuid: book.metadata.uuid.clone(),
            lpath: book.metadata.lpath.clone(),
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap();
    Books {
        _dir: dir,
        files,
        same,
        different: Listed {
            uuid: "00000000-0000-0000-0000-000000000001".into(),
            ..different
        },
    }
}

fn request(files: &[BookFile], replace: Replace) -> StartSend {
    StartSend {
        books: files.into(),
        options: SendOptions {
            replace,
            ..options(Admission::Open)
        },
    }
}

fn reader(books: &Books, list_fault: Option<ListFault>) -> ReaderScript {
    ReaderScript {
        listed: Box::new([books.same.clone(), books.different.clone()]),
        list_fault,
        ..ReaderScript::default()
    }
}

fn asked(kind: &EventKind) -> Option<ReplacementQuestion> {
    match kind {
        EventKind::ReplacementRequested { question, .. } => Some(*question),
        _ => None,
    }
}

fn settled(kind: &EventKind) -> Option<ReplacementAnswer> {
    match kind {
        EventKind::ReplacementSettled { answer } => Some(*answer),
        _ => None,
    }
}

/// Fails when the session ends first.
async fn seen<T>(observer: &Observer<Event>, wanted: impl Fn(&EventKind) -> Option<T>) -> T {
    until(observer, |kind| match kind {
        EventKind::SessionEnded { report } => panic!("ended first: {report:?}"),
        kind => wanted(kind),
    })
    .await
}

fn answer(question: ReplacementQuestion, accept: bool) -> AnswerReplacement {
    AnswerReplacement {
        session: SESSION,
        question,
        accept,
    }
}

/// `user` runs beside the session, from its start.
fn send_with_user<T>(
    books: &Books,
    replace: Replace,
    script: &ReaderScript,
    user: impl AsyncFnOnce(&Core, &Observer<Event>) -> T,
) -> (SessionReport, Received, T) {
    let core = Core::new();
    let observer = core.observe();
    let (report, (received, said)) = async_io::block_on(future::zip(
        core.request(request(&books.files, replace)),
        async {
            let port = listening(&observer).await;
            future::zip(session(connect(port).await, script), user(&core, &observer)).await
        },
    ));
    (report.unwrap(), received.unwrap(), said)
}

#[test]
fn always_replacing_sends_every_book_without_asking_for_the_list() {
    let books = books();
    let (report, received) = send_to_reader(
        &Core::new(),
        request(&books.files, Replace::Always),
        &reader(&books, None),
    );
    assert_eq!(
        outcomes(&report.unwrap()),
        [BookOutcome::NoExtension, DELIVERED, DELIVERED, DELIVERED]
    );
    assert!(!received.unwrap().heard.contains(&Heard::BookCount));
}

#[test]
fn never_replacing_leaves_out_the_different_version_and_sends_the_rest() {
    let books = books();
    let (report, received, (same, different)) = send_with_user(
        &books,
        Replace::Never,
        &reader(&books, None),
        async |_, observer| {
            seen(observer, |kind| match kind {
                EventKind::BooksCompared { same, different } => {
                    Some((same.clone(), different.clone()))
                }
                _ => None,
            })
            .await
        },
    );
    assert_eq!(*same, [BookIndex(1)]);
    assert_eq!(*different, [BookIndex(2)]);
    assert_eq!(
        outcomes(&report),
        [BookOutcome::NoExtension, DELIVERED, DIFFERENT, DELIVERED]
    );
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(received.books.len(), 2);
}

#[rstest]
#[case::yes(true, ReplacementAnswer::Accepted, DELIVERED)]
#[case::no(false, ReplacementAnswer::Declined, DIFFERENT)]
fn the_answer_decides_about_the_different_version(
    #[case] accept: bool,
    #[case] settled_as: ReplacementAnswer,
    #[case] expected: BookOutcome,
) {
    let books = books();
    let (report, _, (question, answered, event)) = send_with_user(
        &books,
        ASK,
        &reader(&books, None),
        async |core, observer| {
            let question = seen(observer, asked).await;
            let answered = core.request(answer(question, accept)).await;
            (question, answered, seen(observer, settled).await)
        },
    );
    assert_eq!(question, ReplacementQuestion::Replace);
    assert_eq!((answered, event), (Ok(settled_as), settled_as));
    assert_eq!(
        outcomes(&report),
        [BookOutcome::NoExtension, DELIVERED, expected, DELIVERED]
    );
}

#[test]
fn nothing_is_asked_when_the_reader_has_no_different_version() {
    let books = books();
    let (report, _, first) = send_with_user(
        &books,
        ASK,
        &ReaderScript {
            listed: Box::new([books.same.clone()]),
            ..ReaderScript::default()
        },
        async |_, observer| {
            seen(observer, |kind| match kind {
                EventKind::ReplacementRequested { .. } => Some("asked"),
                EventKind::BookStarted { .. } => Some("sending"),
                _ => None,
            })
            .await
        },
    );
    assert_eq!(first, "sending");
    assert_eq!(
        outcomes(&report),
        [BookOutcome::NoExtension, DELIVERED, DELIVERED, DELIVERED]
    );
}

#[test]
fn an_unanswered_question_settles_itself_and_leaves_the_different_version_out() {
    let books = books();
    let (report, _, event) = send_with_user(
        &books,
        Replace::Ask {
            timeout: Milliseconds(200),
        },
        &reader(&books, None),
        async |_, observer| seen(observer, settled).await,
    );
    assert_eq!(event, ReplacementAnswer::Unanswered);
    assert_eq!(
        outcomes(&report),
        [BookOutcome::NoExtension, DELIVERED, DIFFERENT, DELIVERED]
    );
}

#[rstest]
#[case::too_long(ListFault::CountsTo(u64::from(MAX_LISTED) + 1), Fault::TooLong)]
#[case::broken(ListFault::OpensWithError, Fault::Broken)]
#[case::late(ListFault::Pauses(Duration::from_millis(10_500)), Fault::Late)]
fn an_unread_list_leaves_every_book_out_when_nobody_is_asked(
    #[case] list_fault: ListFault,
    #[case] fault: Fault,
) {
    let books = books();
    let (report, received) = send_to_reader(
        &Core::new(),
        request(&books.files, Replace::Never),
        &reader(&books, Some(list_fault)),
    );
    let report = report.unwrap();
    let unread = left_out(LeftOut::ListUnread(fault));
    assert_eq!(
        outcomes(&report),
        [
            BookOutcome::NoExtension,
            unread.clone(),
            unread.clone(),
            unread
        ]
    );
    assert_eq!(report.reason, ReportReason::Completed);
    let heard = received.unwrap().heard;
    assert!(heard.ends_with(&[Heard::BookCount, Heard::Noop, Heard::Eject]));
}

#[rstest]
#[case::yes(true, DELIVERED)]
#[case::no(false, left_out(LeftOut::ListUnread(Fault::Broken)))]
fn the_answer_to_send_anyway_decides_about_every_book(
    #[case] accept: bool,
    #[case] expected: BookOutcome,
) {
    let books = books();
    let (report, _, question) = send_with_user(
        &books,
        ASK,
        &reader(&books, Some(ListFault::OpensWithError)),
        async |core, observer| {
            let question = seen(observer, asked).await;
            core.request(answer(question, accept)).await.unwrap();
            question
        },
    );
    assert_eq!(question, BROKEN);
    assert_eq!(
        outcomes(&report),
        [
            BookOutcome::NoExtension,
            expected.clone(),
            expected.clone(),
            expected
        ]
    );
}

#[test]
fn an_answer_that_names_no_open_question_is_refused_and_settles_nothing() {
    let books = books();
    let (report, _, refused) = send_with_user(
        &books,
        ASK,
        &reader(&books, None),
        async |core, observer| {
            let early = core
                .request(answer(ReplacementQuestion::Replace, true))
                .await;
            let question = seen(observer, asked).await;
            let other = core.request(answer(BROKEN, true)).await;
            let session = core
                .request(AnswerReplacement {
                    session: SessionId(2),
                    ..answer(question, true)
                })
                .await;
            core.request(answer(question, false)).await.unwrap();
            let late = core.request(answer(question, true)).await;
            (early, other, session, late)
        },
    );
    assert_eq!(
        refused,
        (
            Err(AnswerError::NotAsked),
            Err(AnswerError::NotAsked),
            Err(AnswerError::UnknownSession),
            Err(AnswerError::NotAsked)
        )
    );
    assert_eq!(
        outcomes(&report),
        [BookOutcome::NoExtension, DELIVERED, DIFFERENT, DELIVERED]
    );
}

#[test]
fn an_answer_queued_while_the_books_are_read_is_refused_and_traced() {
    let books = books();
    let chunked = Chunked::new(calibre_files_core::CHUNK_BYTES);
    let traces = chunked.traces();
    let core = Core::with_hooks(chunked);
    let started = core.request(request(&books.files, ASK));
    let answered = core.request(answer(ReplacementQuestion::Replace, true));
    let (_, (answered, _)) = async_io::block_on(future::zip(started, async {
        let answered = answered.await;
        (answered, core.request(Cancel { session: SESSION }).await)
    }));
    assert_eq!(answered, Err(AnswerError::NotAsked));
    assert!(
        traces
            .borrow()
            .contains(&Trace::Core(CoreTrace::RequestRefused {
                request: RefusedRequest::AnswerReplacement,
            }))
    );
}

#[test]
fn an_answer_queued_behind_the_stop_that_ends_the_session_is_refused() {
    let books = books();
    let core = Core::new();
    let observer = core.observe();
    let (report, answered) = async_io::block_on(future::zip(
        core.request(request(&books.files, ASK)),
        async {
            listening(&observer).await;
            let cancelled = core.request(Cancel { session: SESSION });
            let answered = core.request(answer(ReplacementQuestion::Replace, true));
            drop(cancelled.await);
            answered.await
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    assert_eq!(answered, Err(AnswerError::NotAsked));
}

#[test]
fn an_extension_moves_the_open_questions_deadline() {
    let books = books();
    let (_, _, extended) = send_with_user(
        &books,
        ASK,
        &reader(&books, None),
        async |core, observer| {
            let question = seen(observer, asked).await;
            let extended = core
                .request(ExtendTimeout {
                    session: SESSION,
                    by: Milliseconds(60_000),
                })
                .await;
            core.request(answer(question, false)).await.unwrap();
            extended
        },
    );
    assert!(
        matches!(
            extended,
            Ok(Deadline {
                which: DeadlineKind::Replacement,
                remaining: Milliseconds(60_001..=120_000),
            })
        ),
        "{extended:?}"
    );
}

#[test]
fn a_stop_while_asked_sends_nothing_and_closes_the_question() {
    let books = books();
    let (report, received, late) = send_with_user(
        &books,
        ASK,
        &reader(&books, None),
        async |core, observer| {
            let question = seen(observer, asked).await;
            let cancel = core.request(Cancel { session: SESSION });
            let late = core.request(answer(question, true)).await;
            drop(cancel.await);
            late
        },
    );
    assert_eq!(late, Err(AnswerError::NotAsked));
    assert_eq!(report.reason, ReportReason::Cancelled);
    assert!(received.books.is_empty());
    assert_eq!(received.heard.last(), Some(&Heard::Eject));
}

#[test]
fn a_reader_that_leaves_while_the_user_is_asked_fails_the_session() {
    let books = books();
    let core = Core::new();
    let observer = core.observe();
    let (report, ()) = async_io::block_on(future::zip(
        core.request(request(&books.files, ASK)),
        async {
            use futures_lite::FutureExt;

            let link = connect(listening(&observer).await).await;
            let script = reader(&books, None);
            async { drop(session(link, &script).await) }
                .or(async {
                    seen(&observer, asked).await;
                })
                .await;
        },
    ));
    assert!(matches!(
        report.unwrap().reason,
        ReportReason::Failed(SessionError::PeerClosed { .. })
    ));
}
