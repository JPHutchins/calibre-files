// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The core against the scripted reader, in one process, on one thread.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

use core::net::Ipv4Addr;
use std::net::TcpStream;
use std::path::Path;

use async_io::Async;
use calibre_files_core::{
    Admission, BookFile, BookSource, Core, Discovery, Event, EventKind, Milliseconds, Observer,
    SendOptions, SessionReport, SourcePolicy, StartSend, StartSendError,
};
use calibre_files_test_support::{ReaderError, ReaderScript, Received, session};
use futures_lite::future;

pub const TEXT_BOOK: &[u8] = b"Plain text, standing in for a book.\n";

pub fn write_books(dir: &Path, books: &[(&str, &[u8])]) -> Box<[BookFile]> {
    books
        .iter()
        .map(|(name, bytes)| {
            std::fs::write(dir.join(name), bytes).unwrap();
            BookFile(dir.join(name).to_str().unwrap().into())
        })
        .collect()
}

pub fn options(admission: Admission) -> SendOptions {
    SendOptions {
        port: 0,
        connect_timeout: Milliseconds(10_000),
        admission,
        sources: SourcePolicy::default(),
        discovery: Discovery::Off,
    }
}

/// The port the session listens on, from its first event.
pub async fn listening(observer: &Observer<Event>) -> u16 {
    match observer.next().await.map(|event| event.kind) {
        Some(EventKind::Listening { port, .. }) => port,
        other => panic!("expected Listening first, got {other:?}"),
    }
}

/// Every event until the session ends.
pub async fn events(observer: &Observer<Event>) -> Vec<EventKind> {
    let kind = observer.next().await.map(|event| event.kind);
    match kind {
        None => Vec::new(),
        Some(ended @ EventKind::SessionEnded { .. }) => vec![ended],
        Some(kind) => [kind]
            .into_iter()
            .chain(Box::pin(events(observer)).await)
            .collect(),
    }
}

pub async fn connect(port: u16) -> Async<TcpStream> {
    Async::<TcpStream>::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap()
}

/// Send `books` to one scripted reader that connects once the core listens.
pub fn send_to_reader<S: BookSource>(
    core: &Core<S>,
    request: StartSend,
    script: &ReaderScript,
) -> (
    Result<SessionReport, StartSendError>,
    Result<Received, ReaderError>,
) {
    let observer = core.observe();
    async_io::block_on(future::zip(core.request(request), async {
        session(connect(listening(&observer).await).await, script).await
    }))
}

/// The first event `wanted` picks out, skipping the rest.
pub async fn until<T>(observer: &Observer<Event>, wanted: impl Fn(&EventKind) -> Option<T>) -> T {
    let kind = observer.next().await.map(|event| event.kind);
    match kind.as_ref().and_then(&wanted) {
        Some(found) => found,
        None if kind.is_none() => panic!("the events ended first"),
        None => Box::pin(until(observer, wanted)).await,
    }
}
