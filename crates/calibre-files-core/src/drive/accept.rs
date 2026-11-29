// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Accepting a reader, and what a failed accept means for the listener.

use core::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::io;
use std::net::TcpStream;

use async_io::Async;
use calibre_files_protocol::{Millis, Session};

use crate::api::ReportReason;
use crate::connection::{self, Connection};
use crate::hooks::Hooks;
use crate::run::io_kind;
use crate::trace::{CoreTrace, DropReason};

use super::{Fixed, Loop, Next};

/// How long accepting pauses after a failure that wasn't one peer giving up.
const ACCEPT_BACKOFF: Millis = Millis(100);
/// Such failures, counted while no reader is in session, before the listener counts as failed.
const MAX_ACCEPT_FAILURES: u8 = 50;

/// A failed accept: one peer giving up is not the listener failing, and a persistent failure must
/// not spin the loop.
pub(super) fn refused<H>(fixed: &Fixed<'_, H>, state: Loop, error: &io::Error) -> Next {
    crate::trace::core(CoreTrace::Io {
        kind: io_kind(error),
    });
    let failures = state.accept_failures.saturating_add(1);
    match error.kind() {
        io::ErrorKind::ConnectionAborted
        | io::ErrorKind::ConnectionReset
        | io::ErrorKind::Interrupted
        | io::ErrorKind::NetworkDown
        | io::ErrorKind::NetworkUnreachable
        | io::ErrorKind::HostUnreachable => Next::Continue(state),
        _ if state.connection.is_some() => Next::Continue(Loop {
            accepts_from: Some(Millis(fixed.now().0.saturating_add(ACCEPT_BACKOFF.0))),
            ..state
        }),
        _ if failures >= MAX_ACCEPT_FAILURES => {
            Next::Done(state.end(ReportReason::Listener(io_kind(error))))
        }
        _ => Next::Continue(Loop {
            accept_failures: failures,
            accepts_from: Some(Millis(fixed.now().0.saturating_add(ACCEPT_BACKOFF.0))),
            ..state
        }),
    }
}

pub(super) async fn accepted<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    link: Async<TcpStream>,
    address: SocketAddr,
) -> Next {
    let from = match address.ip() {
        IpAddr::V4(from) => from,
        IpAddr::V6(_) => Ipv4Addr::UNSPECIFIED,
    };
    let refusal = if !fixed.sources.allows(from) {
        Some(DropReason::FilteredSource)
    } else if state.connection.is_some() {
        Some(DropReason::Busy)
    } else {
        None
    };
    if let Some(reason) = refusal {
        crate::trace::core(CoreTrace::Dropped { from, reason });
        Next::Continue(state)
    } else {
        crate::trace::core(CoreTrace::Accepted { from });
        let (session, outputs) = Session::start(fixed.plan(), fixed.now());
        connection::apply(
            fixed,
            Loop {
                accept_failures: 0,
                ..state
            },
            Connection::new(link, from, session),
            &outputs,
        )
        .await
    }
}
