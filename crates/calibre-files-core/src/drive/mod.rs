// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cell::{OnceCell, RefCell};
use core::net::{Ipv4Addr, SocketAddr};
use std::io;
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::rc::Rc;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use async_io::{Async, Timer};
use calibre_files_protocol::{
    Authentication, BookIndex, Confirmation, DeviceIdentity, Input, Millis, Password, Plan,
    Replacement,
};
use futures_lite::{FutureExt, StreamExt, future, stream};

use crate::abort::Abort;
use crate::api::{ReportReason, SessionId, Stopped};
use crate::connection::{self, Connection};
use crate::control::{Control, respond};
use crate::event::EventKind;
use crate::helper::Lease;
use crate::hooks::Hooks;
use crate::marking::{Looked, Marking};
use crate::picked::Picked;
use crate::prepare::Prepared;
use crate::reading::Extension;
use crate::ready::Ready;
use crate::trace::CoreTrace;
use crate::{Core, SourcePolicy};

mod accept;
mod chosen;
mod control;
mod discover;
mod marks;

use accept::{accepted, refused};
use control::on_control;
use discover::{discovered, receive};

/// At most this many connections may fail their handshake before the session gives up.
pub(crate) const MAX_ATTEMPTS: u8 = 10;

pub(crate) struct Fixed<'a, H: Hooks> {
    pub(crate) core: &'a Core<H>,
    pub(crate) id: SessionId,
    pub(crate) listener: Async<TcpListener>,
    pub(crate) discovery: Option<Async<UdpSocket>>,
    pub(crate) announcement: Option<Box<[u8]>>,
    pub(crate) sources: SourcePolicy,
    pub(crate) connect_timeout: Millis,
    /// Set once, when the books are read.
    pub(crate) ready: &'a OnceCell<Ready>,
    pub(crate) password: Option<Password>,
    pub(crate) confirmation: Confirmation,
    pub(crate) replacement: Replacement,
    pub(crate) control: &'a Receiver<Control>,
    pub(crate) abort: &'a Abort,
    /// Of the latest marks until the books are chosen, then of those.
    pub(crate) helper: RefCell<Rc<Lease<'a, H>>>,
    pub(crate) start: Instant,
}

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
) -> (Ended, Rc<Lease<'_, H>>) {
    use core::convert::identity;

    let first = Loop {
        connect_deadline: picked.is_some().then_some(fixed.connect_timeout),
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

impl<'a, H: Hooks> Fixed<'a, H> {
    pub(crate) fn now(&self) -> Millis {
        Millis(u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX))
    }

    pub(crate) fn instant(&self, at: Millis) -> Instant {
        self.start
            .checked_add(Duration::from_millis(at.0))
            .unwrap_or(self.start)
    }

    pub(crate) fn remaining(&self, until: Millis) -> crate::api::Milliseconds {
        crate::api::Milliseconds(until.0.saturating_sub(self.now().0))
    }

    /// Every chosen book was read, and none can be sent.
    pub(crate) fn nothing_to_send(&self, state: &Loop) -> bool {
        self.ready.get().is_none() && state.picked.as_ref().is_some_and(Picked::all_read)
    }

    pub(crate) fn connect_deadline(&self) -> Millis {
        Millis(self.now().0.saturating_add(self.connect_timeout.0))
    }

    pub(crate) fn helper(&self) -> Rc<Lease<'a, H>> {
        Rc::clone(&self.helper.borrow())
    }

    /// `false` when no thread could be started: the helper is then the one from before.
    fn renew_helper(&self) -> bool {
        self.core
            .helper()
            .inspect_err(|error| {
                self.core.trace_core(CoreTrace::HelperFailed {
                    kind: error.kind().into(),
                });
            })
            .map(|helper| self.helper.replace(Rc::new(helper)))
            .is_ok()
    }

    /// With a challenge of its own, so that the answer to an earlier one can't be repeated. `None`
    /// without randomness for it.
    fn plan(&self) -> Option<Plan> {
        use crate::challenge::challenge;

        Some(Plan {
            books: self.ready.get().map(|ready| ready.books.clone()),
            authentication: match &self.password {
                None => Authentication::Open,
                Some(password) => Authentication::Password {
                    password: password.clone(),
                    challenge: challenge()?,
                },
            },
            confirmation: self.confirmation,
            replacement: self.replacement,
            after: calibre_files_protocol::AfterBooks::Eject,
        })
    }

    pub(crate) fn emit(&self, kind: EventKind) {
        self.core.emit(self.id, kind);
    }

    pub(crate) fn user_index(&self, book: BookIndex) -> BookIndex {
        self.ready
            .get()
            .map_or(book, |ready| ready.user_index(book))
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
