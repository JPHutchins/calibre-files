// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Discovery answering a reader's hello, unavailable with every port taken, and off. The ports
//! are fixed, so the cases run one after another in this binary of their own. Another program
//! may hold some of them, as the oracle's calibre does beside the local gate, so a case speaks
//! only to the port the session reports.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use core::net::Ipv4Addr;
use std::io;
use std::net::UdpSocket;

use calibre_files_core::{
    Admission, Cancel, Core, DISCOVERY_PORTS, Discovery, DiscoveryStatus, EventKind, ReportReason,
    SendOptions, SessionId, StartSend,
};
use calibre_files_test_support::discover;
use common::{TEXT_BOOK, options, until, write_books};
use futures_lite::future;

const SESSION: SessionId = SessionId(1);

#[test]
fn discovery_answers_or_is_unavailable_or_off() {
    a_hello_is_answered_with_the_session_port_and_reported();
    with_every_port_taken_discovery_is_unavailable();
    off_is_off();
}

/// The session's port and discovery status, once it listens.
fn listening_with(kind: &EventKind) -> Option<(u16, DiscoveryStatus)> {
    match kind {
        EventKind::Listening {
            port, discovery, ..
        } => Some((*port, *discovery)),
        _ => None,
    }
}

/// Run a session with `discovery` until `user` is done with it, then cancel it.
fn with_session<T>(
    discovery: Discovery,
    user: impl AsyncFnOnce(&Core, u16, DiscoveryStatus) -> T,
) -> T {
    let dir = tempfile::tempdir().unwrap();
    let books = write_books(dir.path(), &[("Found - Ann.txt", TEXT_BOOK)]);
    let core = Core::new();
    let observer = core.observe();
    let (report, found) = async_io::block_on(future::zip(
        core.request(StartSend {
            books,
            options: SendOptions {
                discovery,
                ..options(Admission::Open)
            },
        }),
        async {
            let (port, status) = until(&observer, listening_with).await;
            let found = user(&core, port, status).await;
            drop(core.request(Cancel { session: SESSION }).await);
            found
        },
    ));
    assert_eq!(report.unwrap().reason, ReportReason::Cancelled);
    found
}

fn a_hello_is_answered_with_the_session_port_and_reported() {
    with_session(Discovery::Answer, async |core, port, status| {
        let DiscoveryStatus::Answering { port: discovery } = status else {
            panic!("expected discovery to answer, got {status:?}");
        };
        assert!(DISCOVERY_PORTS.contains(&discovery));
        let observer = core.observe();
        assert_eq!(
            discover(Ipv4Addr::LOCALHOST, &[discovery]).await,
            Ok(port),
            "the answer announces the session's port"
        );
        assert_eq!(
            until(&observer, |kind| match kind {
                EventKind::DeviceDiscovered { from, answered } => Some((*from, *answered)),
                _ => None,
            })
            .await,
            (Ipv4Addr::LOCALHOST, true)
        );
    });
}

/// Every discovery port is held, by this test or by another program.
fn hold_every_port() -> Vec<UdpSocket> {
    DISCOVERY_PORTS
        .iter()
        .filter_map(
            |port| match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, *port)) {
                Ok(socket) => Some(socket),
                Err(error) if error.kind() == io::ErrorKind::AddrInUse => None,
                Err(error) => panic!("port {port}: {error}"),
            },
        )
        .collect()
}

fn with_every_port_taken_discovery_is_unavailable() {
    let statuses: Vec<DiscoveryStatus> = (0..5)
        .map(|_| {
            let held = hold_every_port();
            let status = with_session(Discovery::Answer, async |_, _, status| status);
            drop(held);
            status
        })
        .take_while(|status| *status != DiscoveryStatus::Unavailable)
        .collect();
    assert!(
        statuses.len() < 5,
        "another program freed a port between the hold and the bind every time: {statuses:?}"
    );
}

fn off_is_off() {
    assert_eq!(
        with_session(Discovery::Off, async |_, _, status| status),
        DiscoveryStatus::Off
    );
}
