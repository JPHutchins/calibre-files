// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The loopback gate: runs `oracle-server` and `scripted-reader`, the binaries beside it, against
//! each other on this machine's loopback, with discovery, on the default port. Stdout is the
//! reader's and the server's lines, the same on every OS; stderr reports whether the port rebinds
//! at once after the session.

use core::net::Ipv4Addr;
use std::io::{BufRead, BufReader, Lines};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, ExitCode, Stdio};

use calibre_files_test_support::DEFAULT_PORT;
use serde::Serialize;

const BOOK_NAME: &str = "Gate Book - Ann Author.txt";
const BOOK: &[u8] = b"A book the loopback gate sends to its scripted reader.\n";

fn main() -> ExitCode {
    match gate() {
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

fn gate() -> Result<[String; 2], String> {
    let directory =
        std::env::temp_dir().join(format!("calibre-files-gate-{id}", id = std::process::id()));
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let book = directory.join(BOOK_NAME);
    std::fs::write(&book, BOOK).map_err(|error| error.to_string())?;
    let scenario = directory.join("scenario.json");
    std::fs::write(&scenario, scenario_json(&book)?).map_err(|error| error.to_string())?;
    let mut server = Command::new(sibling("oracle-server"))
        .arg(&scenario)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|error| format!("oracle-server didn't start: {error}"))?;
    let mut lines = server
        .stdout
        .take()
        .map(|stdout| BufReader::new(stdout).lines())
        .ok_or("oracle-server has no stdout")?;
    line_starting(&mut lines, "listening ")?;
    let reader = Command::new(sibling("scripted-reader"))
        .arg(&book)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|error| format!("scripted-reader didn't start: {error}"))?;
    let verdict = line_starting(&mut lines, "verdict ")?;
    let server_status = server.wait().map_err(|error| error.to_string())?;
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
            "scripted-reader succeeded: {reader_ok}, oracle-server succeeded: {server_ok}; {received}; {verdict}"
        )),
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
            "oracle-server ended before a line starting {prefix:?}"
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
