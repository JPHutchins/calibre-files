// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used)]

use core::cell::RefCell;
use core::net::Ipv4Addr;
use std::net::TcpStream;

use calibre_files_protocol::Plan;

use super::Connection;
use crate::Hooks;
use crate::trace::Trace;

#[derive(Default)]
struct Traced(RefCell<Vec<Trace>>);

impl Hooks for Traced {
    fn traced(&self, trace: &Trace) {
        self.0.borrow_mut().push(trace.clone());
    }
}

#[test]
fn a_book_and_a_link_that_fail_alike_are_told_apart() {
    use std::io::{Error, ErrorKind};

    use calibre_files_protocol::Input;

    use super::write::{Health, Unsent};
    use crate::Core;
    use crate::api::IoKind;
    use crate::trace::CoreTrace;

    for health in [Health::Sound, Health::Broken, Health::TimedOut] {
        for (unsent, expected) in [
            (
                Unsent::Book as fn(Error) -> Unsent,
                (health, Some(Input::StreamFailed)),
            ),
            (Unsent::Link, (Health::Broken, None)),
        ] {
            let core = Core::with_hooks(Traced::default());
            assert_eq!(
                unsent(ErrorKind::BrokenPipe.into()).told(&core, health),
                expected
            );
            assert_eq!(
                core.hooks().0.take(),
                [Trace::Core(CoreTrace::Io {
                    kind: IoKind::BrokenPipe
                })]
            );
        }
    }
}

fn plan() -> Plan {
    use calibre_files_protocol::{
        AfterBooks, Authentication, Authors, BookLength, BookUuid, Books, Confirmation, Lpath,
        OutgoingBook, Replacement, Timestamp, WireMetadata, WireText,
    };

    let text = |text| WireText::new(text).unwrap();
    Plan {
        books: Some(
            Books::new(Box::new([OutgoingBook {
                lpath: Lpath::new("Book - Ann.txt").unwrap(),
                length: BookLength::new(3).unwrap(),
                metadata: WireMetadata {
                    uuid: BookUuid::from_bytes([0; 16]),
                    title: text("Book"),
                    authors: Authors::new(Box::new([text("Ann")])).unwrap(),
                    author_sort: text("Ann"),
                    last_modified: Timestamp::from_unix_seconds(0).unwrap(),
                    series: None,
                },
            }]))
            .unwrap(),
        ),
        authentication: Authentication::Open,
        confirmation: Confirmation::Skip,
        replacement: Replacement::Always,
        after: AfterBooks::Eject,
    }
}

fn connection(link: TcpStream) -> (Connection, Vec<Trace>) {
    use async_io::Async;
    use calibre_files_protocol::{Millis, Session};

    use crate::Core;

    let core = Core::with_hooks(Traced::default());
    let (session, _) = Session::start(plan(), Millis(0));
    let made = Connection::new(
        &core,
        Async::new(link).unwrap(),
        Ipv4Addr::LOCALHOST,
        session,
    );
    (made, core.hooks().0.take())
}

#[test]
fn a_connection_sends_small_messages_without_delay() {
    use std::net::TcpListener;

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let _reader = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (accepted, _) = listener.accept().unwrap();
    assert!(!accepted.nodelay().unwrap());
    let (made, traces) = connection(accepted);
    assert!(made.link.get_ref().nodelay().unwrap());
    assert_eq!(traces, []);
}

/// A UDP socket has no such option.
#[cfg(target_os = "linux")]
#[test]
fn a_link_that_refuses_the_option_is_traced_and_still_used() {
    use core::time::Duration;
    use std::net::UdpSocket;
    use std::os::fd::OwnedFd;

    use super::write::written;
    use crate::api::IoKind;
    use crate::trace::CoreTrace;

    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let reader = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    socket.connect(reader.local_addr().unwrap()).unwrap();
    let (made, traces) = connection(TcpStream::from(OwnedFd::from(socket)));
    assert_eq!(
        traces,
        [Trace::Core(CoreTrace::Io {
            kind: IoKind::Other
        })]
    );
    async_io::block_on(written(&made.link, b"hello", Duration::from_secs(5))).unwrap();
    let mut received = [0_u8; 8];
    let length = reader.recv(&mut received).unwrap();
    assert_eq!(received.get(..length), Some(b"hello".as_slice()));
}
