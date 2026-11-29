// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The scripted reader for the Windows gate: `scripted-reader <book>` discovers a server on
//! loopback, takes one session, and prints `received <json>`. It fails unless exactly that book
//! arrived, byte for byte, and the server ejected it.

use core::net::Ipv4Addr;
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
        let port = discover(Ipv4Addr::LOCALHOST, &DISCOVERY_PORTS).await?;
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
