// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! One `StartSend`, from preparing its books to the report: the listener and the discovery
//! socket live exactly as long as this future.

use core::net::Ipv4Addr;
use std::io;
use std::net::{TcpListener, UdpSocket};

use async_channel::{Receiver, Sender};
use async_io::Async;
use calibre_files_protocol::{Authentication, Confirmation, EndReason, Fate, Millis, OutgoingBook};

use crate::Core;
use crate::abort::Abort;
use crate::api::{
    Admission, BookFile, BookOutcome, BookReport, Deadline, ExtendError, IoKind, ReportReason,
    SendOptions, SessionId, SessionReport, StartFailure, StartSendError, Stopped,
};
use crate::control::{Control, respond};
use crate::drive::{self, Ended};
use crate::helper::Helper;
use crate::hooks::Hooks;
use crate::prepare::Prepared;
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

    let unstarted = |prepared, extensions, failure| {
        not_started(core, id, &books, prepared, &control, extensions, failure)
    };
    let (authentication, confirmation) =
        admission(&options.admission).map_err(|failure| unstarted(None, Vec::new(), failure))?;
    let helper = core
        .helper()
        .map_err(|error| unstarted(None, Vec::new(), helper_failed(core, &error)))?;
    let prepared = prepared(core, &helper, &books).await;
    let ready: Vec<(usize, OutgoingBook)> = prepared
        .iter()
        .enumerate()
        .filter_map(|(index, book)| book.book.as_ref().ok().map(|ready| (index, ready.clone())))
        .collect();
    let Early {
        cancels: early,
        extensions,
    } = early(core, &control);
    let plan_books = match Books::new(ready.iter().map(|(_, book)| book.clone()).collect()) {
        Some(plan_books) if early.is_empty() => plan_books,
        unsent => {
            refuse_extensions(core, extensions);
            let reason = if early.is_empty() && unsent.is_none() {
                ReportReason::NothingToSend
            } else {
                ReportReason::Cancelled
            };
            let ended = Ended {
                cancels: early.into_boxed_slice(),
                ..Ended::stopped_before_listening(reason)
            };
            return Ok(closed(
                core,
                &control,
                report(id, &prepared, &[], ended.clone()),
                &ended,
            ));
        }
    };
    let Listening {
        listener,
        port,
        discovery,
    } = match listen(core, id, &options) {
        Ok(listening) => listening,
        Err(failure) => return Err(unstarted(Some(&prepared), extensions, failure)),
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
        control: &control,
        abort,
        helper: &helper,
        start: Instant::now(),
    })
    .await;
    helper.run(|| ()).await;
    drop(helper);
    Ok(closed(
        core,
        &control,
        report(id, &prepared, &ready, ended.clone()),
        &ended,
    ))
}

/// The session is over: every pending Cancel hears how it ended, every request still queued is
/// refused, and observers get the report.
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

/// Every book read, hashed and named on the helper, one after another, with their traces out.
async fn prepared<H: Hooks>(core: &Core<H>, helper: &Helper, books: &[BookFile]) -> Vec<Prepared> {
    use futures_lite::{StreamExt, stream};

    use crate::prepare::prepare;

    let prepared: Vec<Prepared> = stream::iter(books.iter().cloned())
        .then(|book| async {
            let prepared = prepare(helper, book).await;
            core.hooks().prepared();
            prepared
        })
        .collect()
        .await;
    prepared
        .iter()
        .flat_map(|book| book.traces.iter())
        .for_each(|trace| core.trace(trace));
    prepared
}

/// A session that couldn't start ends like any other: what was asked early is refused, a
/// pending Cancel hears why, and observers get the report, before the error goes back.
fn not_started<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    books: &[BookFile],
    prepared: Option<&[Prepared]>,
    control: &Receiver<Control>,
    extensions: Vec<Extension>,
    failure: StartFailure,
) -> StartSendError {
    refuse_extensions(core, extensions);
    let ended = Ended::stopped_before_listening(ReportReason::NotStarted(failure.clone()));
    closed(
        core,
        control,
        match prepared {
            Some(prepared) => report(id, prepared, &[], ended.clone()),
            None => unprepared(id, books, ended.reason.clone()),
        },
        &ended,
    );
    StartSendError::NotStarted(failure)
}

/// The connect deadline with every early extension added, each answered with the whole of it.
fn extended(asked: Millis, extensions: Vec<Extension>) -> Millis {
    use crate::api::DeadlineKind;

    let timeout = Millis(
        extensions
            .iter()
            .fold(asked.0, |timeout, (by, _)| timeout.saturating_add(by.0)),
    );
    for (_, reply) in extensions {
        respond(
            &reply,
            Ok(Deadline {
                which: DeadlineKind::Connect,
                remaining: timeout.into(),
            }),
        );
    }
    timeout
}

/// Extensions asked early, for a session that won't listen.
fn refuse_extensions<H: Hooks>(core: &Core<H>, extensions: Vec<Extension>) {
    use crate::trace::RefusedRequest;

    for (_, reply) in extensions {
        core.trace_core(CoreTrace::RequestRefused {
            request: RefusedRequest::Extend,
        });
        respond(&reply, Err(ExtendError::NothingToExtend));
    }
}

/// What was asked while the books were being prepared: Cancels, and extensions of the connect
/// deadline. A confirmation is refused, since no reader can be awaiting one yet.
#[derive(Default)]
struct Early {
    cancels: Vec<Sender<Stopped>>,
    extensions: Vec<Extension>,
}

type Extension = (Millis, Sender<Result<Deadline, ExtendError>>);

fn helper_failed<H: Hooks>(core: &Core<H>, error: &io::Error) -> StartFailure {
    core.trace_core(CoreTrace::HelperFailed {
        kind: io_kind(error),
    });
    StartFailure::Helper {
        kind: io_kind(error),
    }
}

fn early<H: Hooks>(core: &Core<H>, control: &Receiver<Control>) -> Early {
    use crate::api::ConfirmError;
    use crate::trace::RefusedRequest;

    core::iter::from_fn(|| control.try_recv().ok()).fold(Early::default(), |early, asked| {
        match asked {
            Control::Cancel { reply } => {
                core.trace_core(CoreTrace::CancelReceived);
                Early {
                    cancels: early.cancels.into_iter().chain([reply]).collect(),
                    ..early
                }
            }
            Control::Extend { by, reply } => Early {
                extensions: early.extensions.into_iter().chain([(by, reply)]).collect(),
                ..early
            },
            Control::Confirm { reply, .. } => {
                core.trace_core(CoreTrace::RequestRefused {
                    request: RefusedRequest::Confirm,
                });
                respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
                early
            }
        }
    })
}

/// Bind the session's TCP port and, when asked, the first free discovery port, then tell the
/// observers where the session listens.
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

/// The session's sockets, bound.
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

/// The session's TCP listener on every IPv4 interface, with std's defaults: on Unix that is
/// `SO_REUSEADDR`, so the port rebinds through `TIME_WAIT`; on Windows no option, so another
/// user's process can't take the port over.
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

/// Every book in the user's order: its own outcome when it couldn't be prepared, else the
/// session's, else not sent.
fn report(
    id: SessionId,
    prepared: &[Prepared],
    ready: &[(usize, OutgoingBook)],
    ended: Ended,
) -> SessionReport {
    use calibre_files_protocol::BookIndex;

    use crate::api::ConnectedDevice;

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

/// Every book not sent, for a session that ended before preparing any.
fn unprepared(id: SessionId, books: &[BookFile], reason: ReportReason) -> SessionReport {
    SessionReport {
        session: id,
        reason,
        books: books
            .iter()
            .map(|book| BookReport {
                book: book.clone(),
                lpath: None,
                outcome: BookOutcome::Sent(Fate::NotSent),
            })
            .collect(),
        device: None,
        attempts: 0,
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
