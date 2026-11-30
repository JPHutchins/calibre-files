// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The loopback gate: runs a server and `scripted-reader`, the binary beside it, against each
//! other on this machine's loopback, with discovery, on the default port. The server is
//! `oracle-server`, beside it too, or with `--server shipped <calibre-files>` the shipped
//! binary's `send --yes`, whose console isn't read: the reader keeps looking until it answers.
//! Stdout is the reader's and the server's lines, the same on every OS; stderr reports whether
//! the port rebinds at once after the session.

use core::net::Ipv4Addr;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Lines};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, ExitCode, Stdio};

use calibre_files_test_support::DEFAULT_PORT;
use serde::Serialize;

const BOOK_NAME: &str = "Gate Book - Ann Author.txt";
const BOOK: &[u8] = b"A book the loopback gate sends to its scripted reader.\n";
/// How long the shipped send waits for a reader: well past the scripted reader's own search for
/// a server, so a server that came up late fails in the reader, with its error, not by timeout.
const SHIPPED_TIMEOUT_SECS: &str = "60";

/// The server the scripted reader is sent to.
enum Server {
    /// `oracle-server`: the core, driven with a scenario.
    Core,
    /// The shipped binary at this path, as `send --yes <book>`.
    Shipped(PathBuf),
}

fn main() -> ExitCode {
    let Some(server) = server(&std::env::args_os().skip(1).collect::<Vec<_>>()) else {
        eprintln!("usage: loopback-gate [--server shipped <calibre-files>]");
        return ExitCode::from(2);
    };
    match gate(&server) {
        Ok([received, verdict]) => {
            println!("{received}\n{verdict}");
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("loopback-gate: {failure}");
            ExitCode::FAILURE
        }
    }
}

fn server(args: &[OsString]) -> Option<Server> {
    match args {
        [] => Some(Server::Core),
        [flag, kind, binary] if flag == "--server" && kind == "shipped" => {
            Some(Server::Shipped(binary.into()))
        }
        _ => None,
    }
}

fn gate(server: &Server) -> Result<[String; 2], String> {
    let directory =
        std::env::temp_dir().join(format!("calibre-files-gate-{id}", id = std::process::id()));
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let book = directory.join(BOOK_NAME);
    std::fs::write(&book, BOOK).map_err(|error| error.to_string())?;
    let mut running = Running(
        command(server, &directory, &book)?
            .stdout(match server {
                Server::Core => Stdio::piped(),
                Server::Shipped(_) => Stdio::null(),
            })
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("the server didn't start: {error}"))?,
    );
    let mut lines = running
        .0
        .stdout
        .take()
        .map(|stdout| BufReader::new(stdout).lines());
    if let (Server::Core, Some(lines)) = (server, lines.as_mut()) {
        line_starting(lines, "listening ")?;
    }
    let reader = Command::new(sibling("scripted-reader"))
        .arg(&book)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|error| format!("scripted-reader didn't start: {error}"))?;
    let verdict = match (server, lines.as_mut()) {
        (Server::Core, Some(lines)) => Some(line_starting(lines, "verdict ")?),
        (Server::Core, None) => return Err("oracle-server has no stdout".to_owned()),
        (Server::Shipped(_), _) => None,
    };
    let server_status = running.0.wait().map_err(|error| error.to_string())?;
    let verdict = verdict.unwrap_or_else(|| {
        format!(
            "calibre-files exit {code}",
            code = server_status
                .code()
                .map_or_else(|| "by signal".to_owned(), |code| code.to_string())
        )
    });
    eprintln!(
        "loopback-gate: rebinding TCP {DEFAULT_PORT} right after the session: {rebind}",
        rebind = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, DEFAULT_PORT)) {
            Ok(_) => "ok".to_owned(),
            Err(error) => format!("{kind:?}", kind = error.kind()),
        }
    );
    drop(std::fs::remove_dir_all(&directory));
    let received = String::from_utf8_lossy(&reader.stdout)
        .trim_end()
        .to_owned();
    match (reader.status.success(), server_status.success()) {
        (true, true) => Ok([received, verdict]),
        (reader_ok, server_ok) => Err(format!(
            "scripted-reader succeeded: {reader_ok}, the server succeeded: {server_ok}; {received}; {verdict}"
        )),
    }
}

/// The server, killed and reaped if the gate gives up before it ends by itself, so it never
/// holds the gate's ports past the gate.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            drop(self.0.kill());
            drop(self.0.wait());
        }
    }
}

/// The server's command line: `oracle-server` on the gate's scenario, or the shipped binary's
/// `send --yes` with a settings folder of its own and no session bus, so no stored password.
fn command(server: &Server, directory: &Path, book: &Path) -> Result<Command, String> {
    match server {
        Server::Core => {
            let scenario = directory.join("scenario.json");
            std::fs::write(&scenario, scenario_json(book)?).map_err(|error| error.to_string())?;
            let mut command = Command::new(sibling("oracle-server"));
            command.arg(&scenario);
            Ok(command)
        }
        Server::Shipped(binary) => {
            let settings = directory.join("settings");
            std::fs::create_dir_all(&settings).map_err(|error| error.to_string())?;
            let mut command = Command::new(binary);
            command
                .args(["send", "--yes", "--timeout", SHIPPED_TIMEOUT_SECS])
                .arg(book)
                .env("XDG_CONFIG_HOME", &settings)
                .env("APPDATA", &settings)
                .env(
                    "DBUS_SESSION_BUS_ADDRESS",
                    format!("unix:path={bus}", bus = directory.join("no-bus").display()),
                )
                .stdin(Stdio::null());
            Ok(command)
        }
    }
}

/// A binary built beside this one.
fn sibling(name: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_default()
        .join(format!(
            "{name}{suffix}",
            suffix = std::env::consts::EXE_SUFFIX
        ))
}

fn line_starting(
    lines: &mut Lines<BufReader<ChildStdout>>,
    prefix: &str,
) -> Result<String, String> {
    match lines.next() {
        Some(Ok(line)) if line.starts_with(prefix) => Ok(line),
        Some(Ok(_)) => line_starting(lines, prefix),
        Some(Err(error)) => Err(error.to_string()),
        None => Err(format!(
            "the server ended before a line starting {prefix:?}"
        )),
    }
}

/// The book on the default port, discovery answered, no confirmation, loopback allowed.
fn scenario_json(book: &Path) -> Result<String, String> {
    serde_json::to_string(&GateScenario {
        send: GateSend {
            books: [book.to_str().ok_or("the temporary directory isn't UTF-8")?],
            options: GateOptions {
                port: DEFAULT_PORT,
                connect_timeout: 30_000,
                admission: "Open",
                sources: GateSources {
                    local: true,
                    also: [],
                },
                discovery: "Answer",
            },
        },
        answer: None,
        stop: None,
    })
    .map_err(|error| error.to_string())
}

/// The scenario as `oracle-server` reads it; the shared type only deserializes, since a password
/// never serializes.
#[derive(Serialize)]
struct GateScenario<'a> {
    send: GateSend<'a>,
    answer: Option<()>,
    stop: Option<()>,
}

#[derive(Serialize)]
struct GateSend<'a> {
    books: [&'a str; 1],
    options: GateOptions,
}

#[derive(Serialize)]
struct GateOptions {
    port: u16,
    connect_timeout: u64,
    admission: &'static str,
    sources: GateSources,
    discovery: &'static str,
}

#[derive(Serialize)]
struct GateSources {
    local: bool,
    also: [(); 0],
}
