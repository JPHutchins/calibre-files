// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::{Ipv4Addr, SocketAddr};
use std::io;
use std::net::TcpStream;
use std::rc::Rc;

use async_channel::Sender;
use async_io::{Async, Timer};
use calibre_files_protocol::{DeviceIdentity, Input, Millis};
use futures_lite::{FutureExt, StreamExt, future, stream};

use crate::Core;
use crate::api::{ReportReason, Stopped};
use crate::connection::{self, Connection};
use crate::control::{Control, respond};
use crate::helper::Lease;
use crate::hooks::Hooks;
use crate::marking::{Looked, Marking};
use crate::picked::Picked;
use crate::prepare::Prepared;
use crate::reading::Extension;
use crate::trace::CoreTrace;

mod accept;
mod chosen;
mod control;
mod discover;
mod fixed;
mod marks;
pub(crate) mod sent;

use accept::{accepted, refused};
use control::on_control;
use discover::{discovered, receive};
pub(crate) use fixed::Fixed;

/// At most this many connections may fail their handshake before the session gives up.
pub(crate) const MAX_ATTEMPTS: u8 = 10;

pub(crate) struct Ended {
    /// `None` when they weren't chosen.
    pub(crate) picked: Option<Picked>,
    pub(crate) reason: ReportReason,
    pub(crate) outcomes: Box<[calibre_files_protocol::BookOutcome]>,
    pub(crate) device: Option<(Ipv4Addr, DeviceIdentity)>,
    pub(crate) attempts: u8,
    pub(crate) cancels: Box<[Sender<Stopped>]>,
}

pub(crate) struct Loop {
    /// `None` until they are chosen.
    pub(crate) picked: Option<Picked>,
    pub(crate) marking: Option<Box<Marking>>,
    pub(crate) connection: Option<Connection>,
    pub(crate) attempts: u8,
    /// `None` until the books are read.
    pub(crate) connect_deadline: Option<Millis>,
    pub(crate) discovered: Box<[Ipv4Addr]>,
    /// Asked for while the chosen books are read, and settled once they are.
    pub(crate) extensions: Vec<Extension>,
    pub(crate) cancels: Box<[Sender<Stopped>]>,
    pub(crate) device: Option<(Ipv4Addr, DeviceIdentity)>,
    pub(crate) accept_failures: u8,
    pub(crate) accepts_from: Option<Millis>,
}

pub(crate) enum Next {
    Continue(Loop),
    Done(Ended),
}

enum Wake {
    Control(Control),
    Accepted(io::Result<(Async<TcpStream>, SocketAddr)>),
    Datagram(io::Result<(Box<[u8]>, SocketAddr)>),
    Tick,
    Read(Prepared),
    Looked(Looked),
    Link(connection::Activity),
}

/// Gives back the helper of the books to be sent.
pub(crate) async fn drive<H: Hooks>(
    fixed: Fixed<'_, H>,
    picked: Option<Picked>,
    connect_deadline: Option<Millis>,
) -> (Ended, Rc<Lease<'_, H>>) {
    use core::convert::identity;

    let first = Loop {
        connect_deadline,
        picked,
        marking: None,
        connection: None,
        attempts: 0,
        discovered: Box::new([]),
        extensions: Vec::new(),
        cancels: Box::new([]),
        device: None,
        accept_failures: 0,
        accepts_from: None,
    };
    let ended = stream::unfold(Some(first), |state| {
        let fixed = &fixed;
        async move {
            Some(match step(fixed, state?).await {
                Next::Continue(next) => (None, Some(next)),
                Next::Done(ended) => (Some(ended), None),
            })
        }
    })
    .boxed_local()
    .filter_map(identity)
    .next()
    .await
    .unwrap_or_else(|| Ended::stopped_before_listening(None, ReportReason::NothingToSend));
    (ended, fixed.helper.into_inner())
}

async fn step<H: Hooks>(fixed: &Fixed<'_, H>, mut state: Loop) -> Next {
    let wake = wake(fixed, &mut state).await;
    match wake {
        Wake::Control(control) => on_control(fixed, state, control).await,
        Wake::Accepted(Ok((link, address))) => accepted(fixed, state, link, address).await,
        Wake::Accepted(Err(error)) => refused(fixed, state, &error),
        Wake::Datagram(Ok((datagram, SocketAddr::V4(source)))) => {
            discovered(fixed, state, &datagram, *source.ip(), source.port()).await
        }
        Wake::Datagram(Err(error)) => {
            fixed.core.trace_core(CoreTrace::Io {
                kind: crate::run::io_kind(&error),
            });
            Next::Continue(state)
        }
        Wake::Datagram(Ok(_)) => Next::Continue(state),
        Wake::Tick => tick(fixed, state).await,
        Wake::Read(book) => chosen::read(fixed, state, book).await,
        Wake::Looked(looked) => marks::looked(fixed, state, looked),
        Wake::Link(activity) => connection::on_activity(fixed, state, activity).await,
    }
}

/// Requests win ties, so a stop is seen before the next chunk. A chunk in flight is interrupted
/// only by an Abort, since half a chunk would corrupt a book that goes on; after an Abort the link
/// drops anyway.
async fn wake<H: Hooks>(fixed: &Fixed<'_, H>, state: &mut Loop) -> Wake {
    use crate::connection::Health;

    if state
        .connection
        .as_ref()
        .is_some_and(|connection| connection.health != Health::Sound)
    {
        return Wake::Link(connection::Activity::Received(Err(io::Error::from(
            io::ErrorKind::BrokenPipe,
        ))));
    }
    let helper = fixed.helper();
    if let Some(streaming) = state
        .connection
        .as_mut()
        .and_then(|connection| connection.streaming(&helper, fixed.core.hooks()))
    {
        return match fixed.control.try_recv() {
            Ok(control) => Wake::Control(control),
            Err(_) => {
                async { Wake::Link(streaming.await) }
                    .or(async {
                        fixed.abort.raised().await;
                        match fixed.control.recv().await {
                            Ok(control) => Wake::Control(control),
                            Err(_) => future::pending().await,
                        }
                    })
                    .await
            }
        };
    }
    let timer = match &state.connection {
        None => state.connect_deadline,
        Some(connection) => connection.timer,
    };
    let requests = async {
        match fixed.control.recv().await {
            Ok(control) => Wake::Control(control),
            Err(_) => future::pending().await,
        }
    };
    let link = async {
        match state.connection.as_ref() {
            Some(connection) => Wake::Link(connection.read().await),
            None => future::pending().await,
        }
    };
    let ticks = async {
        match timer {
            Some(at) => {
                Timer::at(fixed.instant(at)).await;
                Wake::Tick
            }
            None => future::pending().await,
        }
    };
    let accepts = async {
        if let Some(at) = state.accepts_from {
            Timer::at(fixed.instant(at)).await;
        }
        Wake::Accepted(fixed.listener.accept().await)
    };
    let datagrams = async {
        match &fixed.discovery {
            Some(socket) => Wake::Datagram(receive(socket).await),
            None => future::pending().await,
        }
    };
    let books = async {
        match &state.picked {
            Some(picked) => Wake::Read(picked.next(fixed.core).await),
            None => future::pending().await,
        }
    };
    let marks = async {
        match &state.marking {
            Some(marking) => Wake::Looked(marking.looked(fixed).await),
            None => future::pending().await,
        }
    };
    requests
        .or(link)
        .or(ticks)
        .or(accepts)
        .or(datagrams)
        .or(books)
        .or(marks)
        .await
}

async fn tick<H: Hooks>(fixed: &Fixed<'_, H>, state: Loop) -> Next {
    let now = fixed.now();
    match &state.connection {
        None if state.connect_deadline.is_some_and(|at| now >= at) => {
            fixed.core.trace_core(CoreTrace::ConnectDeadlinePassed);
            Next::Done(state.end(ReportReason::NoDevice))
        }
        None => Next::Continue(state),
        Some(_) => connection::feed(fixed, state, Input::Tick).await,
    }
}

impl Loop {
    fn with_cancel<H: Hooks>(self, core: &Core<H>, reply: Sender<Stopped>) -> Self {
        crate::reading::refuse_extensions(core, self.extensions);
        Self {
            cancels: self.cancels.iter().cloned().chain([reply]).collect(),
            connection: self.connection.map(Connection::settled),
            picked: self.picked.map(Picked::given_up),
            marking: None,
            extensions: Vec::new(),
            ..self
        }
    }

    fn confirmed(self) -> Self {
        Self {
            connection: self.connection.map(Connection::confirmed),
            ..self
        }
    }

    pub(crate) fn end(self, reason: ReportReason) -> Ended {
        Ended {
            picked: self.picked,
            reason,
            outcomes: Box::new([]),
            device: self.device,
            attempts: self.attempts,
            cancels: self.cancels,
        }
    }
}

impl Ended {
    pub(crate) fn stopped_before_listening(picked: Option<Picked>, reason: ReportReason) -> Self {
        Self {
            picked,
            reason,
            outcomes: Box::new([]),
            device: None,
            attempts: 0,
            cancels: Box::new([]),
        }
    }
}

pub(crate) fn resolve(cancels: &[Sender<Stopped>], stopped: &Stopped) {
    for reply in cancels {
        respond(reply, stopped.clone());
    }
}
