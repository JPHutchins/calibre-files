// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The scripted reader for the Windows gate: `scripted-reader <book>` discovers a server on
//! loopback, takes one session, and prints `received <json>`. It fails unless exactly that book
//! arrived, byte for byte, and the server ejected it.

use core::net::Ipv4Addr;
use core::time::Duration;
use std::net::TcpStream;
use std::process::ExitCode;

use async_io::Async;
use calibre_files_core::DISCOVERY_PORTS;
use calibre_files_test_support::{Ending, ReaderScript, Received, announce, discover, session};
use serde::Serialize;
use sha2::{Digest, Sha256};

/// What arrived, without anything that varies between runs.
#[derive(Serialize)]
struct Summary {
    ejected: bool,
    books: Box<[SummaryBook]>,
}

#[derive(Serialize)]
struct SummaryBook {
    lpath: Box<str>,
    length: u64,
    sha256: Box<str>,
    title: Box<str>,
}

fn main() -> ExitCode {
    let Some(expected) = std::env::args_os()
        .nth(1)
        .and_then(|path| std::fs::read(path).ok())
    else {
        eprintln!("usage: scripted-reader <book>");
        return ExitCode::from(2);
    };
    let received = async_io::block_on(async {
        let port = discovered().await?;
        let link = Async::<TcpStream>::connect((Ipv4Addr::LOCALHOST, port)).await?;
        session(link, &ReaderScript::default()).await
    });
    match received {
        Ok(received) => {
            let summary = summary(&received);
            announce(&format!(
                "received {json}",
                json = serde_json::to_string(&summary).unwrap_or_default()
            ));
            let exact = summary.ejected
                && received.books.len() == 1
                && received.books.first().map(|book| book.sha256)
                    == Some(Sha256::digest(&expected).into());
            if exact {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            eprintln!("scripted-reader: {error:?}");
            ExitCode::FAILURE
        }
    }
}

/// How many times the reader asks for a server, and how long each attempt takes at least, unless
/// a server answers.
const DISCOVERY_ATTEMPTS: u32 = 30;
const EACH_ANSWER_WITHIN: Duration = Duration::from_secs(1);

/// The port a server on loopback announces, asking again until one answers, so a server that is
/// still starting is found once it listens.
async fn discovered() -> Result<u16, calibre_files_test_support::ReaderError> {
    use core::convert::identity;
    use std::io;

    use async_io::Timer;
    use futures_lite::{FutureExt, StreamExt, stream};

    core::pin::pin!(stream::iter(0..DISCOVERY_ATTEMPTS).then(|_| async {
        async {
            let found = discover(Ipv4Addr::LOCALHOST, &DISCOVERY_PORTS).await.ok();
            if found.is_none() {
                Timer::after(EACH_ANSWER_WITHIN).await;
            }
            found
        }
        .or(async {
            Timer::after(EACH_ANSWER_WITHIN).await;
            None
        })
        .await
    }))
    .find_map(identity)
    .await
    .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut).into())
}

fn summary(received: &Received) -> Summary {
    Summary {
        ejected: received.ending == Ending::Ejected,
        books: received
            .books
            .iter()
            .map(|book| SummaryBook {
                lpath: book.metadata.lpath.clone(),
                length: book.length,
                sha256: book
                    .sha256
                    .iter()
                    .fold(String::new(), |hex, byte| hex + &format!("{byte:02x}"))
                    .into(),
                title: book.metadata.title.clone(),
            })
            .collect(),
    }
}
