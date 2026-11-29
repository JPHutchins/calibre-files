// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! One `StartSend`, from preparing its books to the report: the listener and the discovery
//! socket live exactly as long as this future.

use core::net::Ipv4Addr;
use core::num::NonZeroU16;
use std::io;
use std::net::{TcpListener, UdpSocket};
use std::time::Instant;

use async_channel::Receiver;
use async_io::Async;
use calibre_files_protocol::{
    Authentication, BookIndex, Books, Confirmation, EndReason, Fate, Millis, OutgoingBook,
};
use futures_lite::{StreamExt, stream};

use crate::api::{
    Admission, BookFile, BookOutcome, BookReport, ConnectedDevice, Discovery, IoKind, ReportReason,
    SendOptions, SessionId, SessionReport, StartSendError, Stopped,
};
use crate::control::Control;
use crate::drive::{self, Ended, Fixed};
use crate::event::{DiscoveryStatus, EventKind};
use crate::helper::Helper;
use crate::hooks::ReadHooks;
use crate::prepare::{Prepared, prepare};
use crate::trace::{CoreTrace, Trace};
use crate::{Core, addresses, challenge};

/// The ports a reader broadcasts its `hello` to; calibre binds the first one free, in order.
pub const DISCOVERY_PORTS: [u16; 5] = [54982, 48123, 39001, 44044, 59678];

pub(crate) async fn session<H: ReadHooks>(
    core: &Core<H>,
    id: SessionId,
    books: Box<[BookFile]>,
    options: SendOptions,
    control: Receiver<Control>,
) -> Result<SessionReport, StartSendError> {
    let (authentication, confirmation) = admission(&options.admission)?;
    let helper = Helper::start().map_err(|error| StartSendError::Helper {
        kind: error.kind().into(),
    })?;
    let prepared: Vec<Prepared> = stream::iter(books)
        .then(|book| prepare(&helper, book))
        .collect()
        .await;
    prepared
        .iter()
        .flat_map(|book| book.traces.iter())
        .for_each(crate::trace::forward);
    let ready: Vec<(usize, OutgoingBook)> = prepared
        .iter()
        .enumerate()
        .filter_map(|(index, book)| book.book.as_ref().ok().map(|ready| (index, ready.clone())))
        .collect();
    let Some(plan_books) = Books::new(ready.iter().map(|(_, book)| book.clone()).collect()) else {
        return Ok(core.ended(report(id, &prepared, &[], Ended::nothing_to_send())));
    };
    let listener = bind(options.port)?;
    let port = listener
        .get_ref()
        .local_addr()
        .map_err(|error| StartSendError::Bind {
            port: options.port,
            kind: error.kind().into(),
        })?
        .port();
    let discovery = match options.discovery {
        Discovery::Answer => DISCOVERY_PORTS
            .iter()
            .find_map(|port| bind_discovery(*port)),
        Discovery::Off => None,
    };
    let discovery_status = match (&discovery, options.discovery) {
        (_, Discovery::Off) => DiscoveryStatus::Off,
        (Some((_, port)), Discovery::Answer) => DiscoveryStatus::Answering { port: *port },
        (None, Discovery::Answer) => DiscoveryStatus::Unavailable,
    };
    crate::trace::forward(&Trace::Core(CoreTrace::Listening { port }));
    crate::trace::forward(&Trace::Core(match discovery_status {
        DiscoveryStatus::Answering { port } => CoreTrace::DiscoveryBound { port },
        DiscoveryStatus::Unavailable => CoreTrace::DiscoveryUnavailable,
        DiscoveryStatus::Off => CoreTrace::DiscoveryOff,
    }));
    core.emit(
        id,
        EventKind::Listening {
            port,
            addresses: addresses::addresses(),
            discovery: discovery_status,
        },
    );
    let plan_to_user: Box<[usize]> = ready.iter().map(|(index, _)| *index).collect();
    let files: Box<[BookFile]> = ready
        .iter()
        .filter_map(|(index, _)| prepared.get(*index).map(|book| book.file.clone()))
        .collect();
    let ended = drive::drive(Fixed {
        core,
        id,
        listener,
        discovery: discovery.map(|(socket, _)| socket),
        announcement: NonZeroU16::new(port).map(calibre_files_protocol::announcement),
        sources: options.sources,
        connect_timeout: options.connect_timeout.into(),
        books: plan_books,
        files,
        lpaths: ready.iter().map(|(_, book)| book.lpath.clone()).collect(),
        plan_to_user,
        authentication,
        confirmation,
        control: &control,
        helper: &helper,
        start: Instant::now(),
    })
    .await;
    drop(helper);
    let report = report(id, &prepared, &ready, ended.clone());
    drive::resolve(&ended.cancels, &stopped(&report.reason));
    control.close();
    core::iter::from_fn(|| control.try_recv().ok())
        .for_each(|late| late.refuse(&stopped(&report.reason)));
    Ok(core.ended(report))
}

fn admission(admission: &Admission) -> Result<(Authentication, Confirmation), StartSendError> {
    Ok(match admission {
        Admission::Confirm { timeout } => (
            Authentication::Open,
            Confirmation::Ask {
                timeout: Millis::from(*timeout),
            },
        ),
        Admission::Password(password) => (
            Authentication::Password {
                password: password.clone(),
                challenge: challenge::challenge().ok_or(StartSendError::Entropy)?,
            },
            Confirmation::Skip,
        ),
        Admission::Open => (Authentication::Open, Confirmation::Skip),
    })
}

/// The session's TCP listener on every IPv4 interface, with std's defaults: on Unix that is
/// `SO_REUSEADDR`, so the port rebinds through `TIME_WAIT`; on Windows no option, so another
/// user's process can't take the port over.
fn bind(port: u16) -> Result<Async<TcpListener>, StartSendError> {
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        .and_then(Async::new)
        .map_err(|error| match error.kind() {
            io::ErrorKind::AddrInUse => StartSendError::PortInUse { port },
            kind => StartSendError::Bind {
                port,
                kind: kind.into(),
            },
        })
}

fn bind_discovery(port: u16) -> Option<(Async<UdpSocket>, u16)> {
    UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))
        .and_then(Async::new)
        .ok()
        .map(|socket| (socket, port))
}

fn stopped(reason: &ReportReason) -> Stopped {
    match reason {
        ReportReason::Cancelled => Stopped::Cancelled,
        ReportReason::Aborted => Stopped::Aborted,
        other => Stopped::Ended(other.clone()),
    }
}

/// Every book in the user's order: its own outcome when it couldn't be prepared, else the
/// session's, else not sent.
fn report(
    id: SessionId,
    prepared: &[Prepared],
    ready: &[(usize, OutgoingBook)],
    ended: Ended,
) -> SessionReport {
    SessionReport {
        session: id,
        reason: ended.reason,
        books: prepared
            .iter()
            .enumerate()
            .map(|(index, book)| BookReport {
                book: book.file.clone(),
                lpath: book.book.as_ref().ok().map(|ready| ready.lpath.clone()),
                outcome: match &book.book {
                    Err(outcome) => outcome.clone(),
                    Ok(_) => BookOutcome::Sent(
                        ready
                            .iter()
                            .position(|(user, _)| *user == index)
                            .and_then(|planned| {
                                ended.outcomes.iter().find(|outcome| {
                                    outcome.book
                                        == BookIndex(u32::try_from(planned).unwrap_or(u32::MAX))
                                })
                            })
                            .map_or(Fate::NotSent, |outcome| outcome.fate.clone()),
                    ),
                },
            })
            .collect(),
        device: ended
            .device
            .map(|(from, identity)| ConnectedDevice { from, identity }),
        attempts: ended.attempts,
    }
}

/// The report's reason for a session the protocol ended.
pub(crate) fn reason(end: &EndReason) -> ReportReason {
    match end {
        EndReason::Completed => ReportReason::Completed,
        EndReason::Declined(reason) => ReportReason::Declined(*reason),
        EndReason::Cancelled => ReportReason::Cancelled,
        EndReason::Aborted => ReportReason::Aborted,
        EndReason::Failed(error) => ReportReason::Failed(error.clone()),
        EndReason::HandshakeFailed(_) => ReportReason::AttemptsExhausted,
    }
}

pub(crate) fn io_kind(error: &io::Error) -> IoKind {
    error.kind().into()
}
