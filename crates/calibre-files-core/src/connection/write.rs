// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Writing to the reader: book chunks read on the helper, a deadline on writes that make no
//! progress, and the link's health after a write fails.

use std::io;
use std::net::TcpStream;

use async_io::Async;

use super::Streaming;
use crate::helper::Helper;
use crate::hooks::Hooks;

/// Whether writes to the reader still go through; once not, the next wake reads that as the link
/// closing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Health {
    Sound,
    Broken,
    /// The reader took nothing for the write deadline.
    TimedOut,
}

impl Health {
    fn after(error: &io::Error) -> Self {
        if is::<DeadlinePassed>(error) {
            Self::TimedOut
        } else {
            Self::Broken
        }
    }
}

/// The write deadline passed, as opposed to the OS giving up on the link itself.
#[derive(Debug)]
struct DeadlinePassed;

impl core::fmt::Display for DeadlinePassed {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("the reader took nothing for the write deadline")
    }
}

impl std::error::Error for DeadlinePassed {}

/// An Abort cut a write short; the session ends, so what reached the wire doesn't matter.
#[derive(Debug)]
pub(crate) struct AbortRaised;

impl core::fmt::Display for AbortRaised {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("an abort cut the write short")
    }
}

impl std::error::Error for AbortRaised {}

/// Whether `error` carries one of the core's own markers.
pub(crate) fn is<M: std::error::Error + 'static>(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(<dyn std::error::Error + Send + Sync>::is::<M>)
}

/// Read one chunk of the book on the helper and write all of it to the reader.
pub(crate) async fn chunk<H: Hooks>(
    streaming: &mut Streaming,
    link: &Async<TcpStream>,
    helper: &Helper,
    hooks: &H,
) -> io::Result<usize> {
    use std::io::Read;

    use crate::hooks::CHUNK_BYTES;

    let file = match &mut streaming.file {
        Ok(file) => file.take(),
        Err(kind) => return Err(io::Error::from(*kind)),
    }
    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    let remaining = streaming.length.get().saturating_sub(streaming.sent);
    if remaining == 0 {
        streaming.file = Ok(Some(file));
        return Ok(0);
    }
    let most = usize::try_from(remaining)
        .unwrap_or(usize::MAX)
        .min(hooks.most_per_read().min(CHUNK_BYTES));
    let (file, read) = helper
        .run(move || {
            let mut file = file;
            let mut bytes = vec![0_u8; most];
            let read = file.read(&mut bytes).map(|read| {
                bytes.truncate(read);
                bytes
            });
            (file, read)
        })
        .await
        .ok_or_else(|| io::Error::from(io::ErrorKind::BrokenPipe))?;
    streaming.file = Ok(Some(file));
    let bytes = read?;
    if bytes.is_empty() {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
    }
    hooks.read_completed();
    written(link, &bytes, hooks.write_deadline()).await?;
    Ok(bytes.len())
}

/// Write all of `bytes`, or fail once `deadline` passes with no byte written: a reader that stops
/// reading must not hold the session forever, but a slow one may take its time.
pub(crate) async fn written(
    link: &Async<TcpStream>,
    bytes: &[u8],
    deadline: core::time::Duration,
) -> io::Result<()> {
    use async_io::Timer;
    use futures_lite::{AsyncWriteExt, FutureExt, StreamExt, future, stream};

    core::pin::pin!(stream::unfold(
        (bytes, Timer::after(deadline)),
        |(rest, mut timer)| async move {
            match rest {
                [] => None,
                _ => Some(
                    match (&mut &*link)
                        .write(rest)
                        .or(async {
                            (&mut timer).await;
                            Err(io::Error::other(DeadlinePassed))
                        })
                        .await
                    {
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            future::yield_now().await;
                            match future::poll_once(&mut timer).await {
                                Some(_) => (Err(io::Error::other(DeadlinePassed)), (rest, timer)),
                                None => (Ok(()), (rest, timer)),
                            }
                        }
                        Err(error) => (Err(error), (rest, timer)),
                        Ok(0) => (
                            Err(io::Error::from(io::ErrorKind::WriteZero)),
                            (rest, timer),
                        ),
                        Ok(wrote) => {
                            timer.set_after(deadline);
                            (Ok(()), (rest.get(wrote..).unwrap_or_default(), timer))
                        }
                    },
                ),
            }
        },
    ))
    .try_for_each(core::convert::identity)
    .await
}

/// The link's health after a failed write, traced.
pub(crate) fn failed_write<H: Hooks>(core: &crate::Core<H>, error: &io::Error) -> Health {
    use crate::run::io_kind;
    use crate::trace::CoreTrace;

    core.trace_core(match Health::after(error) {
        Health::TimedOut => CoreTrace::WriteTimedOut,
        Health::Sound | Health::Broken => CoreTrace::Io {
            kind: io_kind(error),
        },
    });
    Health::after(error)
}
