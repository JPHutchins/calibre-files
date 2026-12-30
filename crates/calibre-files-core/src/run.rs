// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The listener and the discovery socket live exactly as long as this future.

use core::cell::RefCell;
use core::net::Ipv4Addr;
use std::io;
use std::net::{TcpListener, UdpSocket};
use std::rc::Rc;

use async_channel::Receiver;
use async_io::Async;
use calibre_files_protocol::{Confirmation, Millis, Password};

use crate::Core;
use crate::abort::Abort;
use crate::api::{
    BookFile, IoKind, ReportReason, SessionId, SessionReport, StartFailure, StartSendError,
};
use crate::control::Control;
use crate::drive::{self, Ended};
use crate::helper::Lease;
use crate::hooks::Hooks;
use crate::options::{Admission, SendOptions};
use crate::picked::Picked;
use crate::reading::{Extension, Reading, extended, read, refuse_extensions};
use crate::ready::Ready;
use crate::trace::CoreTrace;

/// The ports a reader broadcasts its `hello` to; calibre binds the first one free, in order.
pub const DISCOVERY_PORTS: [u16; 5] = [54982, 48123, 39001, 44044, 59678];

/// `books` are `None` when they are still being chosen.
pub(crate) async fn session<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    books: Option<Box<[BookFile]>>,
    options: SendOptions,
    control: Receiver<Control>,
    abort: &Abort,
) -> Result<SessionReport, StartSendError> {
    use core::num::NonZeroU16;
    use std::time::Instant;

    use crate::drive::Fixed;
    use crate::event::EventKind;
    use crate::report::{closed, not_started, report};

    core.emit(
        id,
        EventKind::SessionCreated {
            books: books.as_ref().map_or(0, |books| books.len()),
        },
    );
    let picked = books.map(|books| Picked::read_so_far(books, Vec::new()));
    let started = admission(&options.admission).and_then(|admission| {
        Ok((
            admission,
            core.helper()
                .map(Rc::new)
                .map_err(|error| helper_failed(core, &error))?,
        ))
    });
    let ((password, confirmation), helper) = match started {
        Ok(started) => started,
        Err(failure) => return Err(not_started(core, id, picked, &control, Vec::new(), failure)),
    };
    let ready = RefCell::new(None);
    let (ended, helper) = match read_first(core, id, picked, &ready, &helper, &control).await {
        Err(ended) => (*ended, helper),
        Ok((picked, extensions)) => {
            let Listening {
                listener,
                port,
                discovery,
            } = match listen(core, id, &options) {
                Ok(listening) => listening,
                Err(failure) => {
                    return Err(not_started(core, id, picked, &control, extensions, failure));
                }
            };
            let connect_timeout = Millis::from(options.connect_timeout);
            let connect_deadline = picked
                .is_some()
                .then(|| extended(connect_timeout, extensions));
            drive::drive(
                Fixed {
                    core,
                    id,
                    listener,
                    discovery,
                    announcement: NonZeroU16::new(port).map(calibre_files_protocol::announcement),
                    sources: options.sources,
                    connect_timeout,
                    ready: &ready,
                    password,
                    confirmation,
                    replacement: options.replace.into(),
                    after: options.after,
                    control: &control,
                    abort,
                    helper: RefCell::new(helper),
                    start: Instant::now(),
                },
                picked,
                connect_deadline,
            )
            .await
        }
    };
    match Rc::into_inner(helper).zip(ended.picked.as_ref()) {
        Some((helper, picked)) if picked.all_read() => helper.settled(abort).await,
        Some((helper, _)) => helper.retire(),
        None => {}
    }
    let ready = ready.into_inner();
    let plan_to_user = ready.as_ref().map_or(&[][..], |ready| &ready.plan_to_user);
    Ok(closed(
        core,
        &control,
        report(id, &ended, plan_to_user),
        &ended,
    ))
}

/// The books that were given at the start, before anything listens.
async fn read_first<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    picked: Option<Picked>,
    ready: &RefCell<Option<Rc<Ready>>>,
    helper: &Lease<'_, H>,
    control: &Receiver<Control>,
) -> Result<(Option<Picked>, Vec<Extension>), Box<Ended>> {
    let Some(Picked { files, .. }) = picked else {
        return Ok((None, Vec::new()));
    };
    match read(core, id, helper, &files, control).await {
        Reading::Stopped { so_far, cancel } => {
            refuse_extensions(core, so_far.extensions);
            Err(Box::new(Ended {
                cancels: Box::new([cancel]),
                ..Ended::stopped_before_listening(
                    Some(Picked::read_so_far(files, so_far.prepared)),
                    ReportReason::Cancelled,
                )
            }))
        }
        Reading::Finished(all) => {
            let picked = Some(Picked::read_so_far(files, all.prepared));
            if let Some(found) = picked
                .as_ref()
                .and_then(|picked| Ready::of(&picked.prepared))
            {
                ready.replace(Some(Rc::new(found)));
                Ok((picked, all.extensions))
            } else {
                refuse_extensions(core, all.extensions);
                Err(Box::new(Ended::stopped_before_listening(
                    picked,
                    ReportReason::NothingToSend,
                )))
            }
        }
    }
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
    use crate::event::{DiscoveryStatus, EventKind};
    use crate::options::Discovery;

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

fn admission(admission: &Admission) -> Result<(Option<Password>, Confirmation), StartFailure> {
    use crate::challenge;

    Ok(match admission {
        Admission::Confirm { timeout } => (
            None,
            Confirmation::Ask {
                timeout: Millis::from(*timeout),
            },
        ),
        Admission::Password(password) => (
            challenge::challenge()
                .map(|_| Some(password.clone()))
                .ok_or(StartFailure::Entropy)?,
            Confirmation::Skip,
        ),
        Admission::Open => (None, Confirmation::Skip),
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

pub(crate) fn io_kind(error: &io::Error) -> IoKind {
    error.kind().into()
}
