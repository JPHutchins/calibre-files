// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use core::future::Future;
use std::path::PathBuf;
use std::sync::mpsc;

use calibre_files::send::confirm::Asker;
use calibre_files_core::{Event, EventKind};
use calibre_files_frontend::{Answer, Frontend, Output, View};
use calibre_files_test_support::Fifo;

struct Silent;

impl Asker for Silent {
    fn answer(&self) -> impl Future<Output = Answer> {
        core::future::pending()
    }
}

struct FailsMidBook {
    book: PathBuf,
    stuck: Option<Fifo>,
    listens: mpsc::Sender<u16>,
}

impl Frontend for FailsMidBook {
    type Error = &'static str;

    fn setup(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn present(&mut self, outputs: &[Output], _: &View) -> Result<(), Self::Error> {
        outputs.iter().try_for_each(|output| match output {
            Output::Observed(Event {
                kind: EventKind::Listening { port, .. },
                ..
            }) => {
                std::fs::remove_file(&self.book).unwrap();
                self.stuck = Some(Fifo::stops_after(&self.book, b"Plain").unwrap());
                self.listens.send(*port).unwrap();
                Ok(())
            }
            Output::Observed(Event {
                kind: EventKind::Progress { .. },
                ..
            }) => Err("mid-book"),
            _ => Ok(()),
        })
    }

    fn teardown(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// On a thread of its own, so that a run that waits for the file fails instead.
#[test]
fn a_frontend_that_fails_while_a_read_is_stuck_ends_the_run() {
    use core::net::Ipv4Addr;
    use core::time::Duration;
    use std::net::TcpStream;

    use async_io::Async;
    use calibre_files::send::run::{Failed, run_with};
    use calibre_files_core::{
        Admission, AfterSend, BookFile, Core, Discovery, Milliseconds, Replace, SendOptions,
        SourcePolicy,
    };
    use calibre_files_test_support::{ReaderScript, session};

    let (listens, listening) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        async_io::block_on(async {
            let link =
                Async::<TcpStream>::connect((Ipv4Addr::LOCALHOST, listening.recv().unwrap()))
                    .await
                    .unwrap();
            session(link, &ReaderScript::default()).await
        })
    });
    let (sent, ended) = mpsc::channel();
    let running = std::thread::spawn(move || {
        let folder = tempfile::tempdir().unwrap();
        let book = folder.path().join("Stuck - Cid.txt");
        std::fs::write(&book, b"Plain text, standing in for a book.\n").unwrap();
        let mut frontend = FailsMidBook {
            book: book.clone(),
            stuck: None,
            listens,
        };
        let returned = run_with(
            &Core::new(),
            Box::new([BookFile(book.to_str().unwrap().into())]),
            SendOptions {
                port: 0,
                connect_timeout: Milliseconds(10_000),
                admission: Admission::Open,
                sources: SourcePolicy::default(),
                discovery: Discovery::Off,
                replace: Replace::Always,
                after: AfterSend::End,
            },
            &Silent,
            &mut frontend,
            Duration::from_secs(10),
        );
        sent.send(returned).unwrap();
    });
    assert_eq!(
        ended.recv_timeout(Duration::from_secs(20)),
        Ok(Err(Failed::Showing("mid-book")))
    );
    running.join().unwrap();
    assert!(reader.join().unwrap().is_err(), "the book was cut short");
}
