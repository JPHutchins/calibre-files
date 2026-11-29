// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The session's one task: it waits on requests, the listener, discovery, its timer and the
//! reader's link at once, and hands each wake to the protocol session or the listener's rules.

use core::net::{Ipv4Addr, SocketAddr};
use std::io;
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_io::{Async, Timer};
use calibre_files_protocol::{
    Authentication, BookIndex, Books, Confirmation, DeviceIdentity, Input, Lpath, Millis, Plan,
};
use futures_lite::{FutureExt, StreamExt, future, stream};

use crate::abort::Abort;
use crate::api::{BookFile, ReportReason, SessionId, Stopped};
use crate::connection::{self, Connection};
use crate::control::{Control, respond};
use crate::event::EventKind;
use crate::helper::Helper;
use crate::hooks::Hooks;
use crate::trace::CoreTrace;
use crate::{Core, SourcePolicy};

mod accept;
mod control;
mod discover;

use accept::{accepted, refused};
use control::on_control;
use discover::{discovered, receive};

/// At most this many connections may fail their handshake before the session gives up.
pub(crate) const MAX_ATTEMPTS: u8 = 10;

/// What stays the same for the whole session.
pub(crate) struct Fixed<'a, H> {
    pub(crate) core: &'a Core<H>,
    pub(crate) id: SessionId,
    pub(crate) listener: Async<TcpListener>,
    pub(crate) discovery: Option<Async<UdpSocket>>,
    pub(crate) announcement: Option<Box<[u8]>>,
    pub(crate) sources: SourcePolicy,
    pub(crate) connect_timeout: Millis,
    pub(crate) books: Books,
    pub(crate) files: Box<[BookFile]>,
    pub(crate) lpaths: Box<[Lpath]>,
    pub(crate) plan_to_user: Box<[usize]>,
    pub(crate) authentication: Authentication,
    pub(crate) confirmation: Confirmation,
    pub(crate) control: &'a Receiver<Control>,
    pub(crate) abort: &'a Abort,
    pub(crate) helper: &'a Helper,
    pub(crate) start: Instant,
}

/// How the session ended, and who is waiting to hear it.
#[derive(Clone)]
pub(crate) struct Ended {
    pub(crate) reason: ReportReason,
    pub(crate) outcomes: Box<[calibre_files_protocol::BookOutcome]>,
    pub(crate) device: Option<(Ipv4Addr, DeviceIdentity)>,
    pub(crate) attempts: u8,
    pub(crate) cancels: Box<[Sender<Stopped>]>,
}

pub(crate) struct Loop {
    pub(crate) connection: Option<Connection>,
    pub(crate) attempts: u8,
    pub(crate) connect_deadline: Millis,
    pub(crate) discovered: Box<[Ipv4Addr]>,
    pub(crate) cancels: Box<[Sender<Stopped>]>,
    pub(crate) device: Option<(Ipv4Addr, DeviceIdentity)>,
    /// The accept failures that count toward the listener having failed.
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
    Link(connection::Activity),
}

pub(crate) async fn drive<H: Hooks>(fixed: Fixed<'_, H>) -> Ended {
    use core::convert::identity;

    let first = Loop {
        connection: None,
        attempts: 0,
        connect_deadline: fixed.connect_timeout,
        discovered: Box::new([]),
        cancels: Box::new([]),
        device: None,
        accept_failures: 0,
        accepts_from: None,
    };
    stream::unfold(Some(first), |state| {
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
    .unwrap_or_else(Ended::nothing_to_send)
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
        Wake::Link(activity) => connection::on_activity(fixed, state, activity).await,
    }
}

/// The next thing to happen. Requests win ties, so a stop is seen before the next chunk. A chunk
/// in flight is interrupted only by an Abort, since half a chunk would corrupt a book that goes
/// on; after an Abort the link drops anyway.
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
    if let Some(streaming) = state
        .connection
        .as_mut()
        .and_then(|connection| connection.streaming(fixed.helper, fixed.core.hooks()))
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
        None => Some(state.connect_deadline),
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
    requests.or(link).or(ticks).or(accepts).or(datagrams).await
}

async fn tick<H: Hooks>(fixed: &Fixed<'_, H>, state: Loop) -> Next {
    let now = fixed.now();
    match &state.connection {
        None if now >= state.connect_deadline => {
            fixed.core.trace_core(CoreTrace::ConnectDeadlinePassed);
            Next::Done(state.end(ReportReason::NoDevice))
        }
        None => Next::Continue(state),
        Some(_) => connection::feed(fixed, state, Input::Tick).await,
    }
}

impl<H> Fixed<'_, H> {
    pub(crate) fn now(&self) -> Millis {
        Millis(u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX))
    }

    fn instant(&self, at: Millis) -> Instant {
        self.start
            .checked_add(Duration::from_millis(at.0))
            .unwrap_or(self.start)
    }

    fn remaining(&self, until: Millis) -> crate::api::Milliseconds {
        crate::api::Milliseconds(until.0.saturating_sub(self.now().0))
    }

    fn plan(&self) -> Plan {
        Plan {
            books: self.books.clone(),
            authentication: self.authentication.clone(),
            confirmation: self.confirmation,
        }
    }

    pub(crate) fn emit(&self, kind: EventKind) {
        self.core.emit(self.id, kind);
    }

    /// The user's own index of the plan's book.
    pub(crate) fn user_index(&self, book: BookIndex) -> BookIndex {
        BookIndex(
            usize::try_from(book.0)
                .ok()
                .and_then(|planned| self.plan_to_user.get(planned))
                .and_then(|user| u32::try_from(*user).ok())
                .unwrap_or(book.0),
        )
    }
}

impl Loop {
    fn with_cancel(self, reply: Sender<Stopped>) -> Self {
        Self {
            cancels: self.cancels.iter().cloned().chain([reply]).collect(),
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
            reason,
            outcomes: Box::new([]),
            device: self.device,
            attempts: self.attempts,
            cancels: self.cancels,
        }
    }
}

impl Ended {
    pub(crate) fn nothing_to_send() -> Self {
        Self::stopped_before_listening(ReportReason::NothingToSend)
    }

    /// Ended before anything listened, so no book was sent.
    pub(crate) fn stopped_before_listening(reason: ReportReason) -> Self {
        Self {
            reason,
            outcomes: Box::new([]),
            device: None,
            attempts: 0,
            cancels: Box::new([]),
        }
    }
}

/// Every pending cancel hears how the session ended.
pub(crate) fn resolve(cancels: &[Sender<Stopped>], stopped: &Stopped) {
    for reply in cancels {
        respond(reply, stopped.clone());
    }
}
