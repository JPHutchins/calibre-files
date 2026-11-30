// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The shipped binary as a child process, in a folder of its own, against the scripted reader.

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

pub mod mirror;

use core::net::Ipv4Addr;
use core::time::Duration;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};

use async_io::Async;
use calibre_files_test_support::{ReaderScript, Received, session};

/// How long a child may take to start listening.
const LISTENING_WITHIN: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);

/// A finished `calibre-files` run.
#[derive(Debug)]
pub struct Child {
    pub code: Option<i32>,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

impl From<Output> for Child {
    fn from(output: Output) -> Self {
        let lines = |bytes: &[u8]| -> Vec<String> {
            String::from_utf8_lossy(bytes)
                .lines()
                .map(str::to_owned)
                .collect()
        };
        Self {
            code: output.status.code(),
            stdout: lines(&output.stdout),
            stderr: lines(&output.stderr),
        }
    }
}

impl Child {
    /// `calibre-files <args>` in a fresh folder, with stdin closed and no config.toml.
    pub fn run(args: &[&str], config: Option<&str>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        command(folder.path(), config)
            .args(args)
            .output()
            .unwrap()
            .into()
    }
}

/// The binary under test, run in `folder` with its config folder inside it, so the user's own
/// settings never apply, and a session bus address whose socket doesn't exist, so no stored
/// password does either; `config` is written as its config.toml.
pub fn command(folder: &Path, config: Option<&str>) -> Command {
    let settings = folder.join("settings");
    let ours = settings.join("calibre-files");
    std::fs::create_dir_all(&ours).unwrap();
    if let Some(text) = config {
        std::fs::write(ours.join("config.toml"), text).unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_calibre-files"));
    command
        .current_dir(folder)
        .env("XDG_CONFIG_HOME", &settings)
        .env("APPDATA", &settings)
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={bus}", bus = folder.join("no-bus").display()),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// `send --no-discovery --port <free> <flags> <books>`, each book a small text file, with one
/// scripted reader connecting once the send listens.
pub fn sent_to_reader(flags: &[&str], books: &[&str], script: &ReaderScript) -> (Child, Received) {
    sent(flags, books, None, script)
}

/// One book sent with `config` as config.toml.
pub fn sent_with_config(flags: &[&str], config: &str, script: &ReaderScript) -> (Child, Received) {
    sent(flags, &["Hobbit - Tolkien.txt"], Some(config), script)
}

fn sent(
    flags: &[&str],
    books: &[&str],
    config: Option<&str>,
    script: &ReaderScript,
) -> (Child, Received) {
    sent_in(
        tempfile::tempdir().unwrap().path(),
        flags,
        books,
        config,
        script,
    )
}

/// [`sent_to_reader`] in `folder`, which the caller may have prepared.
pub fn sent_in(
    folder: &Path,
    flags: &[&str],
    books: &[&str],
    config: Option<&str>,
    script: &ReaderScript,
) -> (Child, Received) {
    for book in books {
        std::fs::write(folder.join(book), format!("The text of {book}.\n")).unwrap();
    }
    let port = free_port();
    let child = command(folder, config)
        .args(["send", "--no-discovery", "--port", &port.to_string()])
        .args(flags)
        .args(books)
        .spawn()
        .unwrap();
    let received =
        async_io::block_on(async { session(connect_once_listening(port).await, script).await })
            .unwrap();
    (child.wait_with_output().unwrap().into(), received)
}

/// A port nothing listens on, as the OS hands one out.
pub fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Connect to `port` as soon as the child listens on it.
pub async fn connect_once_listening(port: u16) -> Async<TcpStream> {
    use core::convert::identity;

    use futures_lite::{StreamExt, stream};

    let attempts = LISTENING_WITHIN
        .as_millis()
        .checked_div(POLL.as_millis())
        .unwrap();
    core::pin::pin!(stream::iter(0..attempts).then(|_| async move {
        let link = Async::<TcpStream>::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .ok();
        if link.is_none() {
            async_io::Timer::after(POLL).await;
        }
        link
    }))
    .find_map(identity)
    .await
    .unwrap_or_else(|| panic!("nothing listened on {port} within {LISTENING_WITHIN:?}"))
}
