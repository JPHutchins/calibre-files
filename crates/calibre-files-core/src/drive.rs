// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The session's one task: it waits on requests, the listener, discovery, its timer and the
//! reader's link at once, and hands each wake to the protocol session or the listener's rules.

use core::convert::identity;
use core::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::io;
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_io::{Async, Timer};
use calibre_files_protocol::{
    Authentication, BookIndex, Books, Confirmation, Decision, DeviceIdentity, HELLO_MAX_BYTES,
    Input, Lpath, Millis, Plan, Session, parse_hello,
};
use futures_lite::{FutureExt, StreamExt, future, stream};

use crate::api::{
    BookFile, ConfirmError, Confirmation as Confirmed, Deadline, DeadlineKind, ExtendError,
    ReportReason, SessionId, Stopped,
};
use crate::books::BookSource;
use crate::connection::{self, Connection};
use crate::control::{Control, respond};
use crate::event::EventKind;
use crate::run::io_kind;
use crate::trace::{CoreTrace, DropReason};
use crate::{Core, SourcePolicy};

/// At most this many connections may fail their handshake before the session gives up.
pub(crate) const MAX_ATTEMPTS: u8 = 10;
/// Discovery sources remembered for `DeviceDiscovered`; later ones are traced only.
const MAX_DISCOVERED: usize = 64;

/// What stays the same for the whole session.
pub(crate) struct Fixed<'a, S> {
    pub(crate) core: &'a Core<S>,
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

pub(crate) struct Loop<R> {
    pub(crate) connection: Option<Connection<R>>,
    pub(crate) attempts: u8,
    pub(crate) connect_deadline: Millis,
    pub(crate) discovered: Box<[Ipv4Addr]>,
    pub(crate) cancels: Box<[Sender<Stopped>]>,
    pub(crate) device: Option<(Ipv4Addr, DeviceIdentity)>,
}

pub(crate) enum Next<R> {
    Continue(Loop<R>),
    Done(Ended),
}

enum Wake {
    Control(Control),
    Accepted(io::Result<(Async<TcpStream>, SocketAddr)>),
    Datagram(io::Result<(Box<[u8]>, SocketAddr)>),
    Tick,
    Link(connection::Activity),
}

pub(crate) async fn drive<S: BookSource>(fixed: Fixed<'_, S>) -> Ended {
    let first = Loop {
        connection: None,
        attempts: 0,
        connect_deadline: fixed.connect_timeout,
        discovered: Box::new([]),
        cancels: Box::new([]),
        device: None,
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

async fn step<S: BookSource>(fixed: &Fixed<'_, S>, mut state: Loop<S::Reader>) -> Next<S::Reader> {
    let wake = wake(fixed, &mut state).await;
    match wake {
        Wake::Control(control) => on_control(fixed, state, control).await,
        Wake::Accepted(Ok((link, address))) => accepted(fixed, state, link, address).await,
        Wake::Accepted(Err(error)) => {
            Next::Done(state.end(ReportReason::Listener(io_kind(&error))))
        }
        Wake::Datagram(Ok((datagram, SocketAddr::V4(source)))) => {
            discovered(fixed, state, &datagram, *source.ip(), source.port()).await
        }
        Wake::Datagram(_) => Next::Continue(state),
        Wake::Tick => tick(fixed, state).await,
        Wake::Link(activity) => connection::on_activity(fixed, state, activity).await,
    }
}

/// The next thing to happen. Requests win ties, so a stop is seen before the next chunk; a chunk
/// in flight is never interrupted, since half a chunk would corrupt the book.
async fn wake<S: BookSource>(fixed: &Fixed<'_, S>, state: &mut Loop<S::Reader>) -> Wake {
    if let Some(streaming) = state.connection.as_mut().and_then(Connection::streaming) {
        return match fixed.control.try_recv() {
            Ok(control) => Wake::Control(control),
            Err(_) => Wake::Link(streaming.await),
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
    let accepts = async { Wake::Accepted(fixed.listener.accept().await) };
    let datagrams = async {
        match &fixed.discovery {
            Some(socket) => Wake::Datagram(receive(socket).await),
            None => future::pending().await,
        }
    };
    requests.or(link).or(ticks).or(accepts).or(datagrams).await
}

async fn receive(socket: &Async<UdpSocket>) -> io::Result<(Box<[u8]>, SocketAddr)> {
    let mut datagram = [0_u8; HELLO_MAX_BYTES + 1];
    let (length, source) = socket.recv_from(&mut datagram).await?;
    Ok((datagram.get(..length).unwrap_or_default().into(), source))
}

async fn on_control<S: BookSource>(
    fixed: &Fixed<'_, S>,
    state: Loop<S::Reader>,
    control: Control,
) -> Next<S::Reader> {
    let confirming = state
        .connection
        .as_ref()
        .and_then(|connection| connection.confirming);
    let identified = state
        .connection
        .as_ref()
        .is_some_and(|connection| connection.identified);
    match control {
        Control::Cancel { reply } if state.connection.is_none() => {
            Next::Done(state.with_cancel(reply).end(ReportReason::Cancelled))
        }
        Control::Cancel { reply } => {
            let input = if state.cancels.is_empty() {
                Input::Cancel
            } else {
                Input::Abort
            };
            connection::feed(fixed, state.with_cancel(reply), input).await
        }
        Control::Confirm { accept, reply } if confirming.is_some() => {
            let next = connection::feed(
                fixed,
                state.confirmed(),
                Input::Confirm(if accept {
                    Decision::Accept
                } else {
                    Decision::Decline
                }),
            )
            .await;
            respond(
                &reply,
                Ok(if accept {
                    Confirmed::Confirmed
                } else {
                    Confirmed::Rejected
                }),
            );
            next
        }
        Control::Confirm { reply, .. } => {
            respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
            Next::Continue(state)
        }
        Control::Extend { by, reply } if !identified => {
            let deadline = state.connect_deadline.0.saturating_add(by.0);
            respond(
                &reply,
                Ok(Deadline {
                    which: DeadlineKind::Connect,
                    remaining: fixed.remaining(Millis(deadline)),
                }),
            );
            Next::Continue(Loop {
                connect_deadline: Millis(deadline),
                ..state
            })
        }
        Control::Extend { by, reply } if confirming.is_some() => {
            let next = connection::feed(fixed, state, Input::ExtendConfirmation { by }).await;
            respond(
                &reply,
                match &next {
                    Next::Continue(Loop {
                        connection:
                            Some(Connection {
                                confirming: Some(until),
                                ..
                            }),
                        ..
                    }) => Ok(Deadline {
                        which: DeadlineKind::Confirmation,
                        remaining: fixed.remaining(*until),
                    }),
                    _ => Err(ExtendError::NothingToExtend),
                },
            );
            next
        }
        Control::Extend { reply, .. } => {
            respond(&reply, Err(ExtendError::NothingToExtend));
            Next::Continue(state)
        }
    }
}

async fn accepted<S: BookSource>(
    fixed: &Fixed<'_, S>,
    state: Loop<S::Reader>,
    link: Async<TcpStream>,
    address: SocketAddr,
) -> Next<S::Reader> {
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
        connection::apply(fixed, state, Connection::new(link, from, session), &outputs).await
    }
}

async fn discovered<S: BookSource>(
    fixed: &Fixed<'_, S>,
    state: Loop<S::Reader>,
    datagram: &[u8],
    from: Ipv4Addr,
    port: u16,
) -> Next<S::Reader> {
    if parse_hello(datagram).is_err() {
        crate::trace::core(CoreTrace::DatagramIgnored {
            from,
            length: datagram.len(),
        });
        return Next::Continue(state);
    }
    let answered = fixed.sources.allows(from);
    match (&fixed.discovery, &fixed.announcement, answered) {
        (Some(socket), Some(announcement), true) => {
            match socket.send_to(announcement, (from, port)).await {
                Ok(_) => crate::trace::core(CoreTrace::Answered { to: from }),
                Err(error) => crate::trace::core(CoreTrace::Io {
                    kind: io_kind(&error),
                }),
            }
        }
        _ => crate::trace::core(CoreTrace::Dropped {
            from,
            reason: DropReason::FilteredSource,
        }),
    }
    let first = !state.discovered.contains(&from) && state.discovered.len() < MAX_DISCOVERED;
    if first {
        fixed.emit(EventKind::DeviceDiscovered { from, answered });
    }
    Next::Continue(Loop {
        discovered: state
            .discovered
            .iter()
            .copied()
            .chain(first.then_some(from))
            .collect(),
        ..state
    })
}

async fn tick<S: BookSource>(fixed: &Fixed<'_, S>, state: Loop<S::Reader>) -> Next<S::Reader> {
    let now = fixed.now();
    match &state.connection {
        None if now >= state.connect_deadline => Next::Done(state.end(ReportReason::NoDevice)),
        None => Next::Continue(state),
        Some(_) => connection::feed(fixed, state, Input::Tick).await,
    }
}

impl<S> Fixed<'_, S> {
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

impl<R> Loop<R> {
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
        Self {
            reason: ReportReason::NothingToSend,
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
