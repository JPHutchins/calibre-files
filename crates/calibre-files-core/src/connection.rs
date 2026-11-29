// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! One reader's connection: bytes and ticks go into the protocol session, and its outputs come
//! out as frames, book bytes, timers and events. Every protocol rule stays in the session.

use core::future::Future;
use core::net::Ipv4Addr;
use std::io;
use std::net::TcpStream;

use async_io::Async;
use calibre_files_protocol::{
    BookIndex, BookLength, EndReason, Input, Millis, Output, ProtocolTrace, Session, SessionEnd,
};
use futures_lite::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::api::{BookOutcome, ReportReason};
use crate::books::BookSource;
use crate::drive::{Ended, Fixed, Loop, MAX_ATTEMPTS, Next};
use crate::event::{AttemptFailure, EventKind};
use crate::run::{self, io_kind};
use crate::trace::{CoreTrace, Trace};

/// The most book bytes read and written in one step.
const CHUNK_BYTES: u64 = 65_536;
/// The most of the reader's bytes taken in one read; frames are at most 64 KiB.
const READ_BYTES: usize = 65_536;

pub(crate) struct Connection<R> {
    link: Async<TcpStream>,
    from: Ipv4Addr,
    session: Box<Session>,
    pub(crate) timer: Option<Millis>,
    streaming: Option<Streaming<R>>,
    pub(crate) identified: bool,
    pub(crate) confirming: Option<Millis>,
    /// The reader opened with the reply it owed an earlier connection: this continues it.
    stale: bool,
    /// Frames the reader sent, and whether one of them was its own `NOOP`.
    frames: u32,
    noop: bool,
}

struct Streaming<R> {
    book: BookIndex,
    reader: Result<R, io::ErrorKind>,
    sent: u64,
    length: BookLength,
}

pub(crate) enum Activity {
    Received(io::Result<Box<[u8]>>),
    Chunk(io::Result<usize>),
}

impl<R> Connection<R> {
    /// No longer waiting for the user: given, or overtaken.
    pub(crate) fn confirmed(self) -> Self {
        Self {
            confirming: None,
            ..self
        }
    }
}

impl<R: AsyncRead + Unpin> Connection<R> {
    pub(crate) fn new(link: Async<TcpStream>, from: Ipv4Addr, session: Session) -> Self {
        Self {
            link,
            from,
            session: Box::new(session),
            timer: None,
            streaming: None,
            identified: false,
            confirming: None,
            stale: false,
            frames: 0,
            noop: false,
        }
    }

    /// The next chunk of the book being streamed, if one is.
    pub(crate) fn streaming(&mut self) -> Option<impl Future<Output = Activity> + '_> {
        let Self {
            streaming, link, ..
        } = self;
        streaming
            .as_mut()
            .map(|streaming| async move { Activity::Chunk(chunk(streaming, link).await) })
    }

    pub(crate) async fn read(&self) -> Activity {
        let mut bytes = vec![0_u8; READ_BYTES];
        Activity::Received(
            (&self.link)
                .read(&mut bytes)
                .await
                .map(|read| bytes.get(..read).unwrap_or_default().into()),
        )
    }
}

/// Read one chunk of the book and write all of it to the reader.
async fn chunk<R: AsyncRead + Unpin>(
    streaming: &mut Streaming<R>,
    link: &Async<TcpStream>,
) -> io::Result<usize> {
    let remaining = streaming.length.get().saturating_sub(streaming.sent);
    let reader = streaming
        .reader
        .as_mut()
        .map_err(|kind| io::Error::from(*kind))?;
    let mut bytes = vec![0_u8; usize::try_from(remaining.min(CHUNK_BYTES)).unwrap_or(0)];
    let read = reader.read(&mut bytes).await?;
    let written = bytes.get(..read).filter(|written| !written.is_empty());
    let written = written.ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
    (&mut &*link).write_all(written).await?;
    Ok(read)
}

pub(crate) async fn on_activity<S: BookSource>(
    fixed: &Fixed<'_, S>,
    state: Loop<S::Reader>,
    activity: Activity,
) -> Next<S::Reader> {
    match activity {
        Activity::Received(Ok(bytes)) if !bytes.is_empty() => {
            feed(fixed, state, Input::Received(&bytes)).await
        }
        Activity::Received(_) => feed(fixed, state, Input::PeerClosed).await,
        Activity::Chunk(written) => match advanced(fixed, state, written) {
            (state, Some(input)) => feed(fixed, state, input).await,
            (state, None) => Next::Continue(state),
        },
    }
}

/// The stream after one chunk, and what to tell the session once the book is through or broken.
fn advanced<S: BookSource>(
    fixed: &Fixed<'_, S>,
    state: Loop<S::Reader>,
    written: io::Result<usize>,
) -> (Loop<S::Reader>, Option<Input<'static>>) {
    match (state.connection, written) {
        (Some(connection), Ok(bytes)) => match connection.streaming {
            Some(streaming) => {
                let sent = streaming
                    .sent
                    .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
                let index = fixed.user_index(streaming.book);
                crate::trace::core(CoreTrace::ChunkWritten { index, bytes });
                fixed.emit(EventKind::Progress {
                    index,
                    sent,
                    length: streaming.length,
                });
                let through = sent >= streaming.length.get();
                (
                    Loop {
                        connection: Some(Connection {
                            streaming: (!through).then_some(Streaming { sent, ..streaming }),
                            ..connection
                        }),
                        ..state
                    },
                    through.then_some(Input::BookStreamed),
                )
            }
            None => (
                Loop {
                    connection: Some(Connection {
                        streaming: None,
                        ..connection
                    }),
                    ..state
                },
                None,
            ),
        },
        (Some(connection), Err(error)) => {
            crate::trace::core(CoreTrace::Io {
                kind: io_kind(&error),
            });
            (
                Loop {
                    connection: Some(Connection {
                        streaming: None,
                        ..connection
                    }),
                    ..state
                },
                Some(Input::StreamFailed),
            )
        }
        (None, _) => (
            Loop {
                connection: None,
                ..state
            },
            None,
        ),
    }
}

/// Hand `input` to the session, then carry out what it asks.
pub(crate) async fn feed<S: BookSource>(
    fixed: &Fixed<'_, S>,
    state: Loop<S::Reader>,
    input: Input<'_>,
) -> Next<S::Reader> {
    match state.connection {
        None => Next::Continue(Loop {
            connection: None,
            ..state
        }),
        Some(connection) => {
            let now = fixed.now();
            let (session, outputs) = (*connection.session).handle(now, input);
            let spent = matches!(input, Input::Tick)
                .then_some(connection.timer)
                .flatten();
            let next = apply(
                fixed,
                Loop {
                    connection: None,
                    ..state
                },
                Connection {
                    session: Box::new(session),
                    ..connection
                },
                &outputs,
            )
            .await;
            forget_spent_timer(next, spent, now)
        }
    }
}

/// A tick the session didn't replace with a new timer has been spent; waking on it again would
/// spin.
fn forget_spent_timer<R>(next: Next<R>, spent: Option<Millis>, now: Millis) -> Next<R> {
    match next {
        Next::Continue(Loop {
            connection: Some(connection),
            attempts,
            connect_deadline,
            discovered,
            cancels,
            device,
        }) if spent.is_some_and(|at| at <= now) && connection.timer == spent => {
            Next::Continue(Loop {
                connection: Some(Connection {
                    timer: None,
                    ..connection
                }),
                attempts,
                connect_deadline,
                discovered,
                cancels,
                device,
            })
        }
        other => other,
    }
}

/// The session's outputs, in order: frames are written together, a book starts streaming after
/// them, and an end hands the connection back to the listener's rules.
pub(crate) async fn apply<S: BookSource>(
    fixed: &Fixed<'_, S>,
    state: Loop<S::Reader>,
    connection: Connection<S::Reader>,
    outputs: &[Output],
) -> Next<S::Reader> {
    let applied = outputs.iter().fold(
        Applied {
            connection,
            device: state.device.clone(),
            wire: Vec::new(),
            stream: None,
            end: None,
        },
        |applied, output| applied.with(fixed, output),
    );
    if !applied.wire.is_empty()
        && let Err(error) = (&mut &applied.connection.link)
            .write_all(&applied.wire)
            .await
    {
        crate::trace::core(CoreTrace::Io {
            kind: io_kind(&error),
        });
    }
    let connection = match applied.stream {
        Some((book, length)) => Connection {
            streaming: Some(start_streaming(fixed, book, length).await),
            ..applied.connection
        },
        None => applied.connection,
    };
    let state = Loop {
        device: applied.device,
        ..state
    };
    match applied.end {
        Some(end) => ended(fixed, state, &connection, end),
        None => Next::Continue(Loop {
            connection: Some(connection),
            ..state
        }),
    }
}

async fn start_streaming<S: BookSource>(
    fixed: &Fixed<'_, S>,
    book: BookIndex,
    length: BookLength,
) -> Streaming<S::Reader> {
    let planned = usize::try_from(book.0).ok();
    let reader = match planned.and_then(|planned| fixed.files.get(planned)) {
        Some(file) => fixed
            .core
            .books()
            .open(file)
            .await
            .map_err(|error| error.kind()),
        None => Err(io::ErrorKind::NotFound),
    };
    if let Some(lpath) = planned.and_then(|planned| fixed.lpaths.get(planned)) {
        fixed.emit(EventKind::BookStarted {
            index: fixed.user_index(book),
            lpath: lpath.clone(),
            length,
        });
    }
    Streaming {
        book,
        reader,
        sent: 0,
        length,
    }
}

/// The listener's rules once a connection's session has ended.
fn ended<S: BookSource>(
    fixed: &Fixed<'_, S>,
    state: Loop<S::Reader>,
    connection: &Connection<S::Reader>,
    end: SessionEnd,
) -> Next<S::Reader> {
    crate::trace::core(CoreTrace::ConnectionClosed);
    match end.reason {
        EndReason::HandshakeFailed(reason) => {
            fixed.emit(EventKind::AttemptEnded {
                from: connection.from,
                reason: if connection.frames == 1 && connection.noop {
                    AttemptFailure::ReaderLeft
                } else {
                    AttemptFailure::Handshake(reason)
                },
            });
            let state = Loop {
                connection: None,
                attempts: state.attempts.saturating_add(u8::from(!connection.stale)),
                ..state
            };
            if !state.cancels.is_empty() {
                Next::Done(state.end(ReportReason::Cancelled))
            } else if state.attempts >= MAX_ATTEMPTS {
                Next::Done(state.end(ReportReason::AttemptsExhausted))
            } else if fixed.now() >= state.connect_deadline {
                Next::Done(state.end(ReportReason::NoDevice))
            } else {
                Next::Continue(state)
            }
        }
        reason => Next::Done(Ended {
            reason: run::reason(&reason),
            outcomes: end.outcomes,
            device: state.device,
            attempts: state.attempts,
            cancels: state.cancels,
        }),
    }
}

/// The session's outputs taken in, before the frames are written.
struct Applied<R> {
    connection: Connection<R>,
    device: Option<(Ipv4Addr, calibre_files_protocol::DeviceIdentity)>,
    wire: Vec<u8>,
    stream: Option<(BookIndex, BookLength)>,
    end: Option<SessionEnd>,
}

impl<R> Applied<R> {
    fn with<S>(self, fixed: &Fixed<'_, S>, output: &Output) -> Self {
        match output {
            Output::Send(frame) => Self {
                wire: self.wire.into_iter().chain(frame.wire()).collect(),
                ..self
            },
            Output::Stream { book, length } => Self {
                stream: Some((*book, *length)),
                ..self
            },
            Output::Timer(at) => Self {
                connection: Connection {
                    timer: Some(*at),
                    ..self.connection
                },
                ..self
            },
            Output::Device(identity) => {
                fixed.emit(EventKind::DeviceConnected {
                    from: self.connection.from,
                    identity: identity.clone(),
                });
                Self {
                    device: Some((self.connection.from, identity.clone())),
                    connection: Connection {
                        identified: true,
                        ..self.connection
                    },
                    ..self
                }
            }
            Output::AwaitingConfirmation { until } => {
                fixed.emit(EventKind::ConfirmationRequested {
                    remaining: crate::api::Milliseconds(until.0.saturating_sub(fixed.now().0)),
                });
                Self {
                    connection: Connection {
                        confirming: Some(*until),
                        ..self.connection
                    },
                    ..self
                }
            }
            Output::Outcome(outcome) => {
                fixed.emit(EventKind::BookFinished {
                    index: fixed.user_index(outcome.book),
                    outcome: BookOutcome::Sent(outcome.fate.clone()),
                });
                self
            }
            Output::Trace(trace) => {
                crate::trace::forward(&Trace::Protocol(trace.clone()));
                Self {
                    connection: Connection {
                        stale: self.connection.stale
                            || *trace == ProtocolTrace::StaleReplyDiscarded,
                        frames: self.connection.frames.saturating_add(u32::from(matches!(
                            trace,
                            ProtocolTrace::FrameReceived { .. }
                        ))),
                        noop: self.connection.noop || *trace == ProtocolTrace::ClientNoop,
                        ..self.connection
                    },
                    ..self
                }
            }
            Output::End(end) => Self {
                end: Some(end.clone()),
                ..self
            },
        }
    }
}
