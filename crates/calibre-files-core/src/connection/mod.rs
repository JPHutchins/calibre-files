// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! One reader's connection: bytes and ticks go into the protocol session, and its outputs come
//! out as frames, book bytes, timers and events. Every protocol rule stays in the session.

use core::future::Future;
use core::net::Ipv4Addr;
use std::fs::File;
use std::io;
use std::net::TcpStream;

use async_io::Async;
use calibre_files_protocol::{
    BookIndex, BookLength, Input, Millis, Output, ProtocolTrace, Session, SessionEnd,
};

use crate::drive::{Fixed, Loop, Next};
use crate::event::EventKind;
use crate::helper::Helper;
use crate::hooks::Hooks;
use crate::trace::CoreTrace;

mod write;

pub(crate) use write::Health;
use write::failed_write;

/// The most of the reader's bytes taken in one read; frames are at most 64 KiB.
const READ_BYTES: usize = 65_536;

pub(crate) struct Connection {
    link: Async<TcpStream>,
    from: Ipv4Addr,
    session: Box<Session>,
    pub(crate) timer: Option<Millis>,
    streaming: Option<Streaming>,
    pub(crate) identified: bool,
    pub(crate) confirming: Option<Millis>,
    /// The reader opened with the reply it owed an earlier connection: this continues it.
    stale: bool,
    heard: Heard,
    pub(crate) health: Health,
}

/// What the reader has sent on this connection, as far as telling a parting reader apart goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heard {
    Nothing,
    OneFrame,
    /// Its only frame was its own `NOOP`.
    OnlyItsNoop,
    More,
}

impl Heard {
    fn after(self, trace: &ProtocolTrace) -> Self {
        match (self, trace) {
            (Self::Nothing, ProtocolTrace::FrameReceived { .. }) => Self::OneFrame,
            (Self::OneFrame, ProtocolTrace::ClientNoop) => Self::OnlyItsNoop,
            (Self::OneFrame | Self::OnlyItsNoop, ProtocolTrace::FrameReceived { .. }) => Self::More,
            (heard, _) => heard,
        }
    }
}

struct Streaming {
    book: BookIndex,
    /// On the executor between reads; on the helper during one. `Err` when it didn't open.
    file: Result<Option<File>, io::ErrorKind>,
    sent: u64,
    length: BookLength,
}

pub(crate) enum Activity {
    Received(io::Result<Box<[u8]>>),
    Chunk(io::Result<usize>),
}

impl Connection {
    /// No longer waiting for the user: given, or overtaken.
    pub(crate) fn confirmed(self) -> Self {
        Self {
            confirming: None,
            ..self
        }
    }
}

impl Connection {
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
            heard: Heard::Nothing,
            health: Health::Sound,
        }
    }

    /// The next chunk of the book being streamed, if one is.
    pub(crate) fn streaming<'a, H: Hooks>(
        &'a mut self,
        helper: &'a Helper,
        hooks: &'a H,
    ) -> Option<impl Future<Output = Activity> + 'a> {
        use write::chunk;

        let Self {
            streaming, link, ..
        } = self;
        streaming.as_mut().map(|streaming| async move {
            Activity::Chunk(chunk(streaming, link, helper, hooks).await)
        })
    }

    pub(crate) async fn read(&self) -> Activity {
        use futures_lite::AsyncReadExt;

        let mut bytes = vec![0_u8; READ_BYTES];
        Activity::Received(
            (&self.link)
                .read(&mut bytes)
                .await
                .map(|read| bytes.get(..read).unwrap_or_default().into()),
        )
    }
}

pub(crate) async fn on_activity<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    activity: Activity,
) -> Next {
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
fn advanced<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    written: io::Result<usize>,
) -> (Loop, Option<Input<'static>>) {
    match (state.connection, written) {
        (Some(connection), Ok(bytes)) => match connection.streaming {
            Some(streaming) => {
                let sent = streaming
                    .sent
                    .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
                let index = fixed.user_index(streaming.book);
                fixed
                    .core
                    .trace_core(CoreTrace::ChunkWritten { index, bytes });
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
            let health = failed_write(fixed.core, &error);
            (
                Loop {
                    connection: Some(Connection {
                        streaming: None,
                        health: if health == Health::TimedOut {
                            health
                        } else {
                            connection.health
                        },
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
pub(crate) async fn feed<H: Hooks>(fixed: &Fixed<'_, H>, state: Loop, input: Input<'_>) -> Next {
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
fn forget_spent_timer(next: Next, spent: Option<Millis>, now: Millis) -> Next {
    match next {
        Next::Continue(state)
            if spent.is_some_and(|at| at <= now)
                && state
                    .connection
                    .as_ref()
                    .is_some_and(|connection| connection.timer == spent) =>
        {
            Next::Continue(Loop {
                connection: state.connection.map(|connection| Connection {
                    timer: None,
                    ..connection
                }),
                ..state
            })
        }
        other => other,
    }
}

/// The session's outputs, in order: frames are written together, a book starts streaming after
/// them, and an end hands the connection back to the listener's rules.
pub(crate) async fn apply<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    connection: Connection,
    outputs: &[Output],
) -> Next {
    use futures_lite::FutureExt;
    use write::{AbortRaised, is, written};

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
    let applied = match written(
        &applied.connection.link,
        &applied.wire,
        fixed.core.hooks().write_deadline(),
    )
    .or(async {
        fixed.abort.raised().await;
        Err(io::Error::other(AbortRaised))
    })
    .await
    {
        Ok(()) => applied,
        Err(error) if is::<AbortRaised>(&error) => Applied {
            stream: None,
            ..applied
        },
        Err(error) => Applied {
            stream: None,
            connection: Connection {
                health: failed_write(fixed.core, &error),
                ..applied.connection
            },
            ..applied
        },
    };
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

async fn start_streaming<H: Hooks>(
    fixed: &Fixed<'_, H>,
    book: BookIndex,
    length: BookLength,
) -> Streaming {
    use std::path::PathBuf;

    let planned = usize::try_from(book.0).ok();
    let file = match planned.and_then(|planned| fixed.files.get(planned)) {
        Some(book) => {
            let path = PathBuf::from(&*book.0);
            fixed
                .helper
                .run(move || File::open(path).map(Some).map_err(|error| error.kind()))
                .await
                .unwrap_or(Err(io::ErrorKind::BrokenPipe))
        }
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
        file,
        sent: 0,
        length,
    }
}

/// The listener's rules once a connection's session has ended.
fn ended<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    connection: &Connection,
    end: SessionEnd,
) -> Next {
    use calibre_files_protocol::EndReason;

    use crate::api::ReportReason;
    use crate::drive::{Ended, MAX_ATTEMPTS};
    use crate::event::AttemptFailure;
    use crate::run;

    fixed.core.trace_core(CoreTrace::ConnectionClosed);
    match end.reason {
        EndReason::HandshakeFailed(reason) => {
            fixed.emit(EventKind::AttemptEnded {
                from: connection.from,
                reason: if connection.heard == Heard::OnlyItsNoop {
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
                fixed.core.trace_core(CoreTrace::AttemptsExhausted {
                    attempts: state.attempts,
                });
                Next::Done(state.end(ReportReason::AttemptsExhausted))
            } else if fixed.now() >= state.connect_deadline {
                fixed.core.trace_core(CoreTrace::ConnectDeadlinePassed);
                Next::Done(state.end(ReportReason::NoDevice))
            } else {
                Next::Continue(state)
            }
        }
        reason => Next::Done(Ended {
            reason: match (&reason, connection.health) {
                (EndReason::Failed(_), Health::TimedOut) => ReportReason::WriteTimedOut,
                _ => run::reason(&reason),
            },
            outcomes: end.outcomes,
            device: state.device,
            attempts: state.attempts,
            cancels: state.cancels,
        }),
    }
}

/// The session's outputs taken in, before the frames are written.
struct Applied {
    connection: Connection,
    device: Option<(Ipv4Addr, calibre_files_protocol::DeviceIdentity)>,
    wire: Vec<u8>,
    stream: Option<(BookIndex, BookLength)>,
    end: Option<SessionEnd>,
}

impl Applied {
    fn with<H: Hooks>(self, fixed: &Fixed<'_, H>, output: &Output) -> Self {
        use crate::api::BookOutcome;
        use crate::trace::Trace;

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
                fixed.core.trace(&Trace::Protocol(trace.clone()));
                Self {
                    connection: Connection {
                        stale: self.connection.stale
                            || *trace == ProtocolTrace::StaleReplyDiscarded,
                        heard: self.connection.heard.after(trace),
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
