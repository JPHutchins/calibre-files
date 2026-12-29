// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Every protocol rule stays in the session.

use core::future::Future;
use core::net::Ipv4Addr;
use std::fs::File;
use std::io;
use std::net::TcpStream;

use async_io::Async;
use calibre_files_protocol::{
    BookIndex, BookLength, Input, Listed, Lpath, Millis, Output, ProtocolTrace,
    ReplacementQuestion, Session,
};

use crate::Core;
use crate::api::DeadlineKind;
use crate::drive::{Fixed, Loop, Next};
use crate::event::EventKind;
use crate::helper::{Held, Lease};
use crate::hooks::Hooks;
use crate::trace::CoreTrace;

mod applied;
mod ended;
mod write;

use applied::Applied;
use ended::ended;
pub(crate) use write::Health;
use write::Unsent;

/// The most of the reader's bytes taken in one read; frames are at most 64 KiB.
const READ_BYTES: usize = 65_536;

pub(crate) struct Connection {
    link: Async<TcpStream>,
    from: Ipv4Addr,
    session: Box<Session>,
    pub(crate) timer: Option<Millis>,
    streaming: Option<Streaming>,
    pub(crate) identified: bool,
    /// The reader's list, while the books are being chosen.
    pub(crate) has_list: bool,
    pub(crate) confirming: Option<Asked>,
    /// About the reader's list; answered, overtaken or timed out, it is `None` again.
    pub(crate) asking: Option<(ReplacementQuestion, Millis)>,
    /// The reader opened with the reply it owed an earlier connection: this continues it.
    stale: bool,
    heard: Heard,
    pub(crate) health: Health,
}

/// Whether to send to this reader.
pub(crate) struct Asked {
    /// `None` while the books are being chosen.
    until: Option<Millis>,
}

/// Only enough to tell a parting reader apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heard {
    Nothing,
    OneFrame,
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
    file: Result<Option<Held<File>>, io::ErrorKind>,
    sent: u64,
    length: BookLength,
}

pub(crate) enum Activity {
    Received(io::Result<Box<[u8]>>),
    Chunk(Result<usize, Unsent>),
}

impl Connection {
    /// The user's confirmation was given, or overtaken.
    pub(crate) fn confirmed(self) -> Self {
        Self {
            confirming: None,
            ..self
        }
    }

    pub(crate) fn settled(self) -> Self {
        Self {
            asking: None,
            ..self
        }
    }

    pub(crate) fn listed(&self, lpath: &Lpath) -> Option<Listed> {
        self.session.listed(lpath).copied()
    }

    /// The deadline that an extension moves.
    pub(crate) fn asked_until(&self) -> Option<(DeadlineKind, Millis)> {
        self.asking
            .map(|(_, until)| (DeadlineKind::Replacement, until))
            .or(self
                .confirming
                .as_ref()
                .and_then(|asked| asked.until)
                .map(|until| (DeadlineKind::Confirmation, until)))
    }
}

impl Connection {
    pub(crate) fn new<H: Hooks>(
        core: &Core<H>,
        link: Async<TcpStream>,
        from: Ipv4Addr,
        session: Session,
    ) -> Self {
        write::without_delay(core, &link);
        Self {
            link,
            from,
            session: Box::new(session),
            timer: None,
            streaming: None,
            identified: false,
            has_list: false,
            confirming: None,
            asking: None,
            stale: false,
            heard: Heard::Nothing,
            health: Health::Sound,
        }
    }

    pub(crate) fn streaming<'a, H: Hooks>(
        &'a mut self,
        helper: &'a Lease<'_, H>,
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

fn advanced<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    written: Result<usize, Unsent>,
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
        (Some(connection), Err(unsent)) => {
            let (health, input) = unsent.told(fixed.core, connection.health);
            (
                Loop {
                    connection: Some(Connection {
                        streaming: None,
                        health,
                        ..connection
                    }),
                    ..state
                },
                input,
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

/// Frames are written together, and a book starts streaming after them.
pub(crate) async fn apply<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    connection: Connection,
    outputs: &[Output],
) -> Next {
    use futures_lite::FutureExt;
    use write::{AbortRaised, failed_write, is, written};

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
            streaming: start_streaming(fixed, book, length).await,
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

/// `None` when an abort comes before the file is open.
async fn start_streaming<H: Hooks>(
    fixed: &Fixed<'_, H>,
    book: BookIndex,
    length: BookLength,
) -> Option<Streaming> {
    use futures_lite::FutureExt;

    let planned = usize::try_from(book.0).ok();
    let file = async { Some(opened(fixed, planned).await) }
        .or(async {
            fixed.abort.raised().await;
            None
        })
        .await;
    if let Some(lpath) = fixed
        .ready
        .get()
        .zip(planned)
        .and_then(|(ready, planned)| ready.lpaths.get(planned))
    {
        fixed.emit(EventKind::BookStarted {
            index: fixed.user_index(book),
            lpath: lpath.clone(),
            length,
        });
    }
    file.map(|file| Streaming {
        book,
        file,
        sent: 0,
        length,
    })
}

async fn opened<H: Hooks>(
    fixed: &Fixed<'_, H>,
    planned: Option<usize>,
) -> Result<Option<Held<File>>, io::ErrorKind> {
    use std::path::PathBuf;

    match fixed
        .ready
        .get()
        .zip(planned)
        .and_then(|(ready, planned)| ready.files.get(planned))
    {
        Some(book) => {
            let path = PathBuf::from(&*book.0);
            fixed
                .helper()
                .open(move || File::open(path))
                .await
                .unwrap_or_else(|| Err(io::ErrorKind::BrokenPipe.into()))
                .map(Some)
                .map_err(|error| error.kind())
        }
        None => Err(io::ErrorKind::NotFound),
    }
}

#[cfg(test)]
mod tests;
