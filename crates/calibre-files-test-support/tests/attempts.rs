// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::net::TcpStream;

use async_io::Async;
use calibre_files_core::{
    Admission, AttemptFailure, BookFile, BookIndex, BookOutcome, Core, Event, EventKind, Fate,
    HandshakeFailure, Observer, ReportReason, SessionReport,
};
use calibre_files_protocol::Opcode;
use common::{connect, until};
use futures_lite::{StreamExt, stream};

const PASSWORD: &str = "oracle-password";
const INITIALIZATION_INFO: &str = r#"[0,{"appName":"KOReader","acceptedExtensions":["txt"],"cacheUsesLpaths":true,"canAcceptLibraryInfo":true,"canDeleteMultipleBooks":true,"canReceiveBookBinary":true,"canSendOkToSendbook":true,"canStreamBooks":true,"canStreamMetadata":true,"canUseCachedMetadata":true,"ccVersionNumber":"v2026.07.1","coverHeight":240,"deviceKind":"Linux","deviceName":"KOReader (Linux)","extensionPathLengths":{"txt":37},"passwordHash":"","maxBookContentPacketLen":4096,"useUuidFileNames":false,"versionOK":true}]"#;
const REFUSED: &str = r#"[20,{"message":"busy"}]"#;
const PARTING: &str = "[12,{}]";

fn password() -> Admission {
    use calibre_files_protocol::Password;

    Admission::Password(Password::new(PASSWORD).unwrap())
}

async fn attempt(port: u16, replies: &[&str]) {
    answer(&mut connect(port).await, replies).await;
}

async fn answer(link: &mut Async<TcpStream>, replies: &[&str]) {
    use futures_lite::{AsyncReadExt, AsyncWriteExt};

    for reply in replies {
        assert!(link.read(&mut [0_u8; 4096]).await.unwrap() > 0);
        link.write_all(format!("{length}{reply}", length = reply.len()).as_bytes())
            .await
            .unwrap();
    }
}

fn attempt_ended(kind: &EventKind) -> Option<AttemptFailure> {
    match kind {
        EventKind::AttemptEnded { reason, .. } => Some(reason.clone()),
        _ => None,
    }
}

async fn all(observer: &Observer<Event>) -> Vec<Event> {
    stream::unfold(observer, |observer| async move {
        observer.next().await.map(|event| (event, observer))
    })
    .collect()
    .await
}

/// With every event once the send has ended.
fn sent<T>(
    admission: Admission,
    reader: impl AsyncFnOnce(&Core, u16, &Observer<Event>) -> T,
) -> (Box<[BookFile]>, SessionReport, Vec<Event>, T) {
    use calibre_files_core::StartSend;
    use common::{TEXT_BOOK, listening, options, write_books};
    use futures_lite::future;

    let dir = tempfile::tempdir().unwrap();
    let books = write_books(
        dir.path(),
        &[("One - Ann.txt", TEXT_BOOK), ("Two - Bea.txt", TEXT_BOOK)],
    );
    let core = Core::new();
    let (observer, recorder) = (core.observe(), core.observe());
    let (report, done) = async_io::block_on(future::zip(
        core.request(StartSend {
            books: books.clone(),
            options: options(admission),
        }),
        async { reader(&core, listening(&observer).await, &observer).await },
    ));
    drop((core, observer));
    (
        books,
        report.unwrap(),
        async_io::block_on(all(&recorder)),
        done,
    )
}

fn finished(events: &[Event]) -> Vec<(BookIndex, BookOutcome)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::BookFinished { index, outcome } => Some((*index, outcome.clone())),
            _ => None,
        })
        .collect()
}

fn waiting_after_each_attempt(books: Box<[BookFile]>, events: &[Event]) -> Vec<bool> {
    use calibre_files_frontend::{BookState, Input, Model};

    events
        .iter()
        .scan(Some(Model::new(books)), |model, event| {
            let (next, _) = model.take()?.step(Input::Event(event.clone()));
            let waiting = next
                .view()
                .books
                .iter()
                .all(|book| book.state == BookState::Waiting);
            *model = Some(next);
            Some(attempt_ended(&event.kind).map(|_| waiting))
        })
        .flatten()
        .collect()
}

fn refused() -> AttemptFailure {
    use calibre_files_core::DeviceText;
    use calibre_files_protocol::PeerText;

    AttemptFailure::Handshake(HandshakeFailure::Refused {
        message: DeviceText::from(&PeerText::from("busy")),
    })
}

fn left(awaiting: Opcode) -> AttemptFailure {
    use calibre_files_protocol::SessionError;

    AttemptFailure::Handshake(HandshakeFailure::Protocol(SessionError::PeerClosed {
        awaiting: Some(awaiting),
    }))
}

#[rstest::rstest]
#[case::the_wrong_password(password(), &[INITIALIZATION_INFO], AttemptFailure::Handshake(HandshakeFailure::PasswordMismatch))]
#[case::refused_at_the_first_request(Admission::Open, &[REFUSED], refused())]
#[case::refused_at_the_second_request(Admission::Open, &[INITIALIZATION_INFO, REFUSED], refused())]
#[case::only_a_parting_noop(Admission::Open, &[PARTING], AttemptFailure::ReaderLeft)]
#[case::left_at_the_first_request(Admission::Open, &[], left(Opcode::GetInitializationInfo))]
#[case::left_at_the_second_request(Admission::Open, &[INITIALIZATION_INFO], left(Opcode::GetDeviceInformation))]
fn after_a_failed_attempt_every_book_waits_until_it_is_sent(
    #[case] admission: Admission,
    #[case] replies: &'static [&'static str],
    #[case] expected: AttemptFailure,
) {
    use calibre_files_test_support::{ReaderScript, session};

    let (books, report, events, reason) = sent(admission, async |_, port, observer| {
        attempt(port, replies).await;
        let reason = until(observer, attempt_ended).await;
        session(
            connect(port).await,
            &ReaderScript {
                password: Some(PASSWORD.into()),
                ..ReaderScript::default()
            },
        )
        .await
        .unwrap();
        reason
    });
    assert_eq!(reason, expected);
    assert_eq!(report.reason, ReportReason::Completed);
    assert_eq!(waiting_after_each_attempt(books, &events), [true]);
    assert_eq!(
        finished(&events),
        [0, 1].map(|index| (BookIndex(index), BookOutcome::Sent(Fate::Delivered)))
    );
}

fn is_left_to_the_report(report: &SessionReport, events: &[Event]) {
    use common::outcomes;

    assert_eq!(finished(events), []);
    assert_eq!(
        outcomes(report),
        [Fate::NotSent, Fate::NotSent].map(BookOutcome::Sent)
    );
}

#[test]
fn ten_failed_attempts_leave_the_books_to_the_report() {
    let (books, report, events, ()) = sent(password(), async |_, port, observer| {
        stream::iter(0..10)
            .then(|_| async {
                attempt(port, &[INITIALIZATION_INFO]).await;
                until(observer, attempt_ended).await;
            })
            .collect::<Vec<()>>()
            .await;
    });
    assert_eq!(report.reason, ReportReason::AttemptsExhausted);
    assert_eq!(waiting_after_each_attempt(books, &events), [true; 10]);
    is_left_to_the_report(&report, &events);
}

#[rstest::rstest]
#[case::and_the_reader_leaves(&[])]
#[case::and_the_reader_answers(&[INITIALIZATION_INFO, "[0,{}]"])]
fn a_stop_during_a_handshake_leaves_the_books_to_the_report(#[case] replies: &'static [&str]) {
    use calibre_files_core::{Cancel, SessionId};

    let (_, report, events, ()) = sent(Admission::Open, async |core, port, _| {
        let mut link = connect(port).await;
        link.readable().await.unwrap();
        drop(core.request(Cancel {
            session: SessionId(1),
        }));
        answer(&mut link, replies).await;
    });
    assert_eq!(report.reason, ReportReason::Cancelled);
    is_left_to_the_report(&report, &events);
}
