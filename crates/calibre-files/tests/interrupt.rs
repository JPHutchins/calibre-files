// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The only test in its process, since it interrupts the whole of it.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

mod common;

use core::future::Future;
use core::time::Duration;

use calibre_files::send::confirm::{Asker, Press};
use calibre_files_frontend::{Answer, Frontend, Output, View};
use futures_lite::{Stream, future};

/// Presses nothing, but interrupts the process once the check has had time to begin.
struct Interrupting;

impl Asker for Interrupting {
    fn answer(&self) -> impl Future<Output = Answer> {
        future::pending()
    }

    fn presses(&self) -> impl Stream<Item = Press> {
        use futures_lite::stream;
        use rustix::process::{Signal, getpid, kill_process};

        stream::unfold((), |()| async {
            async_io::Timer::after(Duration::from_millis(200)).await;
            kill_process(getpid(), Signal::INT).unwrap();
            None
        })
    }
}

struct Unseen;

impl Frontend for Unseen {
    type Error = core::convert::Infallible;

    fn setup(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }

    fn present(&mut self, _: &[Output], _: &View) -> Result<(), Self::Error> {
        Ok(())
    }

    fn teardown(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// The check waits its turn behind a read that takes hours. On a thread of its own, so that a run
/// that waits for the check fails instead.
#[test]
fn an_interrupt_ends_the_run_while_its_files_are_still_checked() {
    use std::sync::mpsc;

    use calibre_files::exit::Exit;
    use calibre_files::send::run::run_with;
    use calibre_files_core::{
        Admission, AfterSend, BookFile, Core, Discovery, Milliseconds, Replace, SendOptions,
        SourcePolicy, StartSend,
    };

    let (sent, ended) = mpsc::channel();
    let running = std::thread::spawn(move || {
        let folder = tempfile::tempdir().unwrap();
        let long = folder.path().join("Long - Ann.txt");
        common::write_endless(&long);
        let books: Box<[BookFile]> = Box::new([BookFile(long.to_str().unwrap().into())]);
        let options = SendOptions {
            port: 0,
            connect_timeout: Milliseconds(10_000),
            admission: Admission::Open,
            sources: SourcePolicy::default(),
            discovery: Discovery::Off,
            replace: Replace::Always,
            after: AfterSend::End,
        };
        let core = Core::new();
        let mut reading = core.request(StartSend {
            books: books.clone(),
            options: options.clone(),
        });
        assert!(async_io::block_on(future::poll_once(&mut reading)).is_none());
        let returned = run_with(
            &core,
            books,
            options,
            &Interrupting,
            &mut Unseen,
            Duration::from_secs(10),
        );
        sent.send(returned.ok()).unwrap();
    });
    assert_eq!(
        ended.recv_timeout(Duration::from_secs(20)),
        Ok(Some(Exit::Stopped))
    );
    running.join().unwrap();
}
