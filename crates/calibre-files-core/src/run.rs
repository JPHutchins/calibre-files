// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The listener and the discovery socket live exactly as long as this future.

use core::net::Ipv4Addr;
use std::io;
use std::net::{TcpListener, UdpSocket};

use async_channel::Receiver;
use async_io::Async;
use calibre_files_protocol::{Authentication, Confirmation, Millis};

use crate::Core;
use crate::abort::Abort;
use crate::api::{
    Admission, BookFile, IoKind, ReportReason, SendOptions, SessionId, SessionReport, StartFailure,
    StartSendError,
};
use crate::control::Control;
use crate::drive::{self, Ended};
use crate::hooks::Hooks;
use crate::reading::{Reading, SoFar, extended, read, refuse_extensions};
use crate::ready::Ready;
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

    use crate::drive::Fixed;
    use crate::event::EventKind;
    use crate::report::{closed, not_started, report};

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
    let Some(ready) = Ready::of(&prepared) else {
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
    let ended = drive::drive(Fixed {
        core,
        id,
        listener,
        discovery,
        announcement: NonZeroU16::new(port).map(calibre_files_protocol::announcement),
        sources: options.sources,
        connect_timeout,
        ready: &ready,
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
        report(id, &books, &prepared, &ready.plan_to_user, ended.clone()),
        &ended,
    ))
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

pub(crate) fn io_kind(error: &io::Error) -> IoKind {
    error.kind().into()
}
