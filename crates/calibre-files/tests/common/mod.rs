// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

pub mod mirror;

use core::net::Ipv4Addr;
use core::time::Duration;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};

use async_io::Async;
use calibre_files_test_support::{Listed, ReaderScript, Received, session};

const LISTENING_WITHIN: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);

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
    pub fn run(args: &[&str], config: Option<&str>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        command(folder.path(), config)
            .args(args)
            .output()
            .unwrap()
            .into()
    }
}

/// The config folder is inside `folder`, so the user's own settings never apply, and so is the one
/// for right-clicked books, so none comes from another test or the user, and the session
/// bus address names a socket that doesn't exist, so no stored password does either.
pub fn command(folder: &Path, config: Option<&str>) -> Command {
    command_of(env!("CARGO_BIN_EXE_calibre-files"), folder, config)
}

pub fn command_of(program: &str, folder: &Path, config: Option<&str>) -> Command {
    let settings = folder.join("settings");
    let ours = settings.join("calibre-files");
    std::fs::create_dir_all(&ours).unwrap();
    if let Some(text) = config {
        std::fs::write(ours.join("config.toml"), text).unwrap();
    }
    let mut command = Command::new(program);
    command
        .current_dir(folder)
        .env("XDG_CONFIG_HOME", &settings)
        .env("APPDATA", &settings)
        .env("XDG_RUNTIME_DIR", folder.join("runtime"))
        .env("LOCALAPPDATA", folder.join("runtime"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={bus}", bus = folder.join("no-bus").display()),
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Reading it takes hours, and it takes up no space.
pub fn write_endless(path: &Path) {
    const TERABYTE: u64 = 1 << 40;

    std::fs::File::create(path)
        .unwrap()
        .set_len(TERABYTE)
        .unwrap();
}

pub fn sent_to_reader(flags: &[&str], books: &[&str], script: &ReaderScript) -> (Child, Received) {
    sent(flags, books, None, script)
}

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
    let port = unused_port();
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

/// No book has the UUID that the reader lists `lpath` with.
pub fn with_another_version(lpath: &str) -> ReaderScript {
    ReaderScript {
        listed: Box::new([Listed {
            uuid: "00000000-0000-0000-0000-000000000001".into(),
            lpath: lpath.into(),
        }]),
        ..ReaderScript::default()
    }
}

/// Below the ports that the OS hands out: with this many sends at once, one of those can go to
/// another test's connection before the send listens on it. No two calls in one process get the same
/// one until all were handed out. Two processes still can, though seldom.
pub fn unused_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};

    static TAKEN: AtomicU32 = AtomicU32::new(0);
    const PORTS: core::ops::Range<u32> = 10_000..32_000;

    core::iter::repeat_with(|| {
        std::process::id()
            .wrapping_mul(64)
            .wrapping_add(TAKEN.fetch_add(1, Ordering::Relaxed))
            .checked_rem(u32::try_from(PORTS.len()).unwrap())
            .and_then(|offset| PORTS.start.checked_add(offset))
            .and_then(|port| u16::try_from(port).ok())
            .unwrap()
    })
    .find(|port| TcpListener::bind((Ipv4Addr::UNSPECIFIED, *port)).is_ok())
    .unwrap()
}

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
