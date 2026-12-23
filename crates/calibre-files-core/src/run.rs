// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The listener and the discovery socket live exactly as long as this future.

use core::net::Ipv4Addr;
use std::io;
use std::net::{TcpListener, UdpSocket};

use async_channel::Receiver;
use async_io::Async;
use calibre_files_protocol::{Authentication, Confirmation, EndReason, Fate, Millis, OutgoingBook};

use crate::Core;
use crate::abort::Abort;
use crate::api::{
    Admission, BookFile, BookOutcome, BookReport, IoKind, ReportReason, SendOptions, SessionId,
    SessionReport, StartFailure, StartSendError, Stopped,
};
use crate::control::Control;
use crate::drive::{self, Ended};
use crate::hooks::Hooks;
use crate::prepare::Prepared;
use crate::reading::{Extension, Reading, SoFar, extended, read, refuse_extensions};
use crate::trace::CoreTrace;

/// The ports a reader broadcasts its `hello` to; calibre binds the first one free, in order.
pub const DISCOVERY_PORTS: [u16; 5] = [54982, 48123, 39001, 44044, 59678];

pub(crate) async fn session<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    books: Box<[BookFile]>,
    options: SendOptions,
    control: Receiver<Control>,
    abort: &Abort,
) -> Result<SessionReport, StartSendError> {
    use core::num::NonZeroU16;
    use std::time::Instant;

    use calibre_files_protocol::Books;

    use crate::drive::Fixed;
    use crate::event::EventKind;

    core.emit(id, EventKind::SessionCreated { books: books.len() });
    let unstarted = |prepared, extensions, failure| {
        not_started(core, id, &books, prepared, &control, extensions, failure)
    };
    let (authentication, confirmation) =
        admission(&options.admission).map_err(|failure| unstarted(&[], Vec::new(), failure))?;
    let helper = core
        .helper()
        .map_err(|error| unstarted(&[], Vec::new(), helper_failed(core, &error)))?;
    let SoFar {
        prepared,
        extensions,
    } = match read(core, id, &helper, &books, &control).await {
        Reading::Finished(all) => all,
        Reading::Stopped { so_far, cancel } => {
            helper.retire();
            refuse_extensions(core, so_far.extensions);
            let ended = Ended {
                cancels: Box::new([cancel]),
                ..Ended::stopped_before_listening(ReportReason::Cancelled)
            };
            return Ok(closed(
                core,
                &control,
                report(id, &books, &so_far.prepared, &[], ended.clone()),
                &ended,
            ));
        }
    };
    let ready: Vec<(usize, OutgoingBook)> = prepared
        .iter()
        .enumerate()
        .filter_map(|(index, book)| book.book.as_ref().ok().map(|ready| (index, ready.clone())))
        .collect();
    let Some(plan_books) = Books::new(ready.iter().map(|(_, book)| book.clone()).collect()) else {
        refuse_extensions(core, extensions);
        let ended = Ended::stopped_before_listening(ReportReason::NothingToSend);
        return Ok(closed(
            core,
            &control,
            report(id, &books, &prepared, &[], ended.clone()),
            &ended,
        ));
    };
    let Listening {
        listener,
        port,
        discovery,
    } = match listen(core, id, &options) {
        Ok(listening) => listening,
        Err(failure) => return Err(unstarted(&prepared, extensions, failure)),
    };
    let connect_timeout = extended(Millis::from(options.connect_timeout), extensions);
    let plan_to_user: Box<[usize]> = ready.iter().map(|(index, _)| *index).collect();
    let files: Box<[BookFile]> = ready
        .iter()
        .filter_map(|(index, _)| prepared.get(*index).map(|book| book.file.clone()))
        .collect();
    let ended = drive::drive(Fixed {
        core,
        id,
        listener,
        discovery,
        announcement: NonZeroU16::new(port).map(calibre_files_protocol::announcement),
        sources: options.sources,
        connect_timeout,
        books: plan_books,
        files,
        lpaths: ready.iter().map(|(_, book)| book.lpath.clone()).collect(),
        plan_to_user,
        authentication,
        confirmation,
        replacement: options.replace.into(),
        control: &control,
        abort,
        helper: &helper,
        start: Instant::now(),
    })
    .await;
    helper.settled(abort).await;
    Ok(closed(
        core,
        &control,
        report(id, &books, &prepared, &ready, ended.clone()),
        &ended,
    ))
}

fn closed<H: Hooks>(
    core: &Core<H>,
    control: &Receiver<Control>,
    report: SessionReport,
    ended: &Ended,
) -> SessionReport {
    drive::resolve(&ended.cancels, &stopped(&report.reason));
    control.close();
    core::iter::from_fn(|| control.try_recv().ok())
        .for_each(|late| core.trace_core(late.refuse(&stopped(&report.reason))));
    core.ended(report)
}

/// A session that couldn't start ends like any other, before the error goes back.
fn not_started<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    books: &[BookFile],
    prepared: &[Prepared],
    control: &Receiver<Control>,
    extensions: Vec<Extension>,
    failure: StartFailure,
) -> StartSendError {
    refuse_extensions(core, extensions);
    let ended = Ended::stopped_before_listening(ReportReason::NotStarted(failure.clone()));
    closed(
        core,
        control,
        report(id, books, prepared, &[], ended.clone()),
        &ended,
    );
    StartSendError::NotStarted(failure)
}

fn helper_failed<H: Hooks>(core: &Core<H>, error: &io::Error) -> StartFailure {
    core.trace_core(CoreTrace::HelperFailed {
        kind: io_kind(error),
    });
    StartFailure::Helper {
        kind: io_kind(error),
    }
}

fn listen<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    options: &SendOptions,
) -> Result<Listening, StartFailure> {
    use crate::addresses;
    use crate::api::Discovery;
    use crate::event::{DiscoveryStatus, EventKind};

    let listener = bind(options.port)?;
    let port = listener
        .get_ref()
        .local_addr()
        .map_err(|error| StartFailure::Bind {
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
    core.trace_core(CoreTrace::Listening { port });
    core.trace_core(match discovery_status {
        DiscoveryStatus::Answering { port } => CoreTrace::DiscoveryBound { port },
        DiscoveryStatus::Unavailable => CoreTrace::DiscoveryUnavailable,
        DiscoveryStatus::Off => CoreTrace::DiscoveryOff,
    });
    core.emit(
        id,
        EventKind::Listening {
            port,
            addresses: addresses::addresses(),
            discovery: discovery_status,
        },
    );
    Ok(Listening {
        listener,
        port,
        discovery: discovery.map(|(socket, _)| socket),
    })
}

struct Listening {
    listener: Async<TcpListener>,
    port: u16,
    discovery: Option<Async<UdpSocket>>,
}

fn admission(admission: &Admission) -> Result<(Authentication, Confirmation), StartFailure> {
    use crate::challenge;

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
                challenge: challenge::challenge().ok_or(StartFailure::Entropy)?,
            },
            Confirmation::Skip,
        ),
        Admission::Open => (Authentication::Open, Confirmation::Skip),
    })
}

/// std's defaults: on Unix that is `SO_REUSEADDR`, so the port rebinds through `TIME_WAIT`; on
/// Windows no option, so another user's process can't take the port over.
fn bind(port: u16) -> Result<Async<TcpListener>, StartFailure> {
    TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        .and_then(Async::new)
        .map_err(|error| match error.kind() {
            io::ErrorKind::AddrInUse => StartFailure::PortInUse { port },
            kind => StartFailure::Bind {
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

/// Books past the end of `prepared` were never read, or not to their end.
fn report(
    id: SessionId,
    books: &[BookFile],
    prepared: &[Prepared],
    ready: &[(usize, OutgoingBook)],
    ended: Ended,
) -> SessionReport {
    use calibre_files_protocol::BookIndex;

    use crate::api::ConnectedDevice;

    SessionReport {
        session: id,
        reason: ended.reason,
        books: books
            .iter()
            .zip(
                prepared
                    .iter()
                    .map(|book| Some(&book.book))
                    .chain(core::iter::repeat(None)),
            )
            .enumerate()
            .map(|(index, (file, read))| BookReport {
                book: file.clone(),
                lpath: read
                    .and_then(|book| book.as_ref().ok())
                    .map(|ready| ready.lpath.clone()),
                outcome: match read {
                    None => BookOutcome::Sent(Fate::NotSent),
                    Some(Err(outcome)) => outcome.clone(),
                    Some(Ok(_)) => BookOutcome::Sent(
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
