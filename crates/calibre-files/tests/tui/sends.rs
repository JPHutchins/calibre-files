// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::thread::{self, JoinHandle};

use calibre_files::tui::keys::KEYS_THREAD;
use calibre_files_core::HELPER_THREAD;
use calibre_files_test_support::{ReaderScript, Received, Trickle, session};
use rstest::rstest;
use tempfile::TempDir;

use crate::common::{self, connect_once_listening};
use crate::pty::{ENTER, Ended, Terminal};

/// The part of the question that is drawn in one piece.
pub const ASKED: &str = "[y/N]";
pub const CTRL_C: &str = "\u{3}";

pub struct Send {
    pub terminal: Terminal,
    pub port: u16,
    pub folder: TempDir,
}

/// A port for this test alone, below those the OS hands out: with this many sends at once, one of
/// those can go to another test's connection before the send listens on it.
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
    .find(|port| std::net::TcpListener::bind((core::net::Ipv4Addr::UNSPECIFIED, *port)).is_ok())
    .unwrap()
}

/// As at a person's terminal, unless `environment` says otherwise.
pub fn send(book_bytes: usize, flags: &[&str], environment: &[(&str, &str)]) -> Send {
    send_in((24, 80), book_bytes, flags, environment)
}

fn send_in(
    size: (u16, u16),
    book_bytes: usize,
    flags: &[&str],
    environment: &[(&str, &str)],
) -> Send {
    send_by(
        core::convert::identity,
        size,
        book_bytes,
        flags,
        environment,
    )
}

pub fn send_by(
    launched: impl FnOnce(Command) -> Command,
    (rows, columns): (u16, u16),
    book_bytes: usize,
    flags: &[&str],
    environment: &[(&str, &str)],
) -> Send {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("Dune - Herbert.txt"),
        "x".repeat(book_bytes),
    )
    .unwrap();
    let port = unused_port();
    let mut command = common::command(folder.path(), None);
    command
        .env("TERM", "xterm-256color")
        .env_remove("CI")
        .env_remove("NO_COLOR")
        .envs(environment.iter().copied())
        .args(["send", "--no-discovery", "--port", &port.to_string()])
        .args(flags)
        .arg("Dune - Herbert.txt");
    Send {
        terminal: Terminal::run_in(launched(command), rows, columns),
        port,
        folder,
    }
}

pub fn reader(port: u16, script: ReaderScript) -> JoinHandle<Received> {
    thread::spawn(move || {
        async_io::block_on(async { session(connect_once_listening(port).await, &script).await })
            .unwrap()
    })
}

fn slowly() -> ReaderScript {
    ReaderScript {
        trickles_on_book: Some(Trickle {
            piece: 4096,
            gap: Duration::from_millis(25),
        }),
        ..ReaderScript::default()
    }
}

pub fn exited(ended: &Ended, code: i32, last_line: &str) {
    assert_eq!(ended.status.code(), Some(code), "{ended:?}");
    assert_eq!(
        ended.after_the_screen().trim_end().lines().last(),
        Some(last_line),
        "{ended:?}"
    );
}

#[rstest]
#[case::asked_for(&["--ui", "tui"], &[("CI", "true")])]
#[case::at_a_terminal(&[], &[("CI", "")])]
#[case::without_colour(&[], &[("NO_COLOR", "1")])]
fn y_sends_the_book_and_the_terminal_is_given_back(
    #[case] flags: &[&str],
    #[case] environment: &[(&str, &str)],
) {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send(100, flags, environment);
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(ASKED);
    assert!(terminal.is_raw());
    terminal.press("y");
    assert_eq!(reader.join().unwrap().books.len(), 1);
    terminal.close_with("q");
    let ended = terminal.end();
    exited(&ended, 0, "Delivered 1 of 1 book(s).");
    let colour = ended.written.contains("\u{1b}[38;5;");
    assert_eq!(
        colour,
        !environment.contains(&("NO_COLOR", "1")),
        "{ended:?}"
    );
}

#[rstest]
#[case::n("n")]
#[case::esc("\u{1b}")]
#[case::enter("\r")]
fn a_no_declines(#[case] key: &str) {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send(100, &[], &[]);
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(ASKED);
    terminal.press(key);
    assert!(reader.join().unwrap().books.is_empty());
    terminal.close_with("q");
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}

#[test]
fn a_y_before_the_question_doesnt_answer_it() {
    let flags = ["--log", "calibre_files=debug", "--log-file", "tui.log"];
    let Send {
        terminal,
        port,
        folder,
    } = send(100, &flags, &[]);
    terminal.wait_for("Listening");
    terminal.press("y");
    let heard = (0..500).any(|_| {
        thread::sleep(Duration::from_millis(10));
        logged(folder.path()).contains("Answer(Yes)")
    });
    assert!(heard, "{log}", log = logged(folder.path()));
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(ASKED);
    terminal.press("y");
    assert_eq!(reader.join().unwrap().books.len(), 1);
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
}

#[rstest]
#[case::ctrl_c(CTRL_C)]
#[case::q("q")]
fn a_key_stops_the_wait(#[case] key: &str) {
    let Send {
        terminal,
        folder: _folder,
        ..
    } = send(100, &[], &[]);
    terminal.wait_for("Listening");
    terminal.press(key);
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}

/// The words are waited for one at a time, since the space between them isn't drawn.
#[rstest]
#[case::ctrl_c(CTRL_C)]
#[case::q("q")]
fn a_key_stops_the_reading(#[case] key: &str) {
    let folder = tempfile::tempdir().unwrap();
    common::write_endless(&folder.path().join("Long - Ann.txt"));
    let mut command = common::command(folder.path(), None);
    command
        .args(["--ui", "tui", "--no-discovery", "--port"])
        .args([&unused_port().to_string(), "Long - Ann.txt"]);
    let terminal = Terminal::run(command);
    for word in ["Reading", "the", "books…"] {
        terminal.wait_for(word);
    }
    thread::sleep(Duration::from_millis(200));
    terminal.press(key);
    let ended = terminal.end();
    exited(&ended, 4, "Delivered 0 of 1 book(s).");
    assert!(!ended.written.contains("Listening"), "{ended:?}");
}

#[test]
fn a_real_interrupt_stops_the_wait() {
    use rustix::process::{Pid, Signal, kill_process};

    let Send {
        terminal,
        folder: _folder,
        ..
    } = send(100, &[], &[]);
    terminal.wait_for("Listening");
    let pid = Pid::from_raw(i32::try_from(terminal.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::INT).unwrap();
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}

#[test]
fn stopping_twice_while_sending_stops_at_once() {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send(512 * 1024, &["--yes"], &[]);
    let reader = thread::spawn(move || {
        async_io::block_on(async { session(connect_once_listening(port).await, &slowly()).await })
    });
    terminal.wait_for("░");
    terminal.press(CTRL_C);
    terminal.wait_for("stopping;");
    terminal.press(CTRL_C);
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(5), "{ended:?}");
    assert!(
        ended.after_the_screen().contains("Stopped at once."),
        "{ended:?}"
    );
    drop(reader.join().unwrap());
}

#[test]
fn a_resized_window_is_drawn_again() {
    let Send {
        terminal,
        folder: _folder,
        ..
    } = send(100, &[], &[]);
    terminal.wait_for("Listening");
    let titles = || terminal.written().matches("Notices").count();
    assert_eq!(titles(), 1);
    terminal.resize(12, 50);
    let drawn_again = (0..500).any(|_| {
        thread::sleep(Duration::from_millis(10));
        titles() == 2
    });
    assert!(drawn_again, "{written:?}", written = terminal.written());
    terminal.press("q");
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}

#[test]
fn books_without_a_command_are_sent() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Dune - Herbert.txt"), "text").unwrap();
    let port = unused_port();
    let mut command = common::command(folder.path(), None);
    command.args(["--ui", "tui", "--no-discovery", "--yes", "--port"]);
    command.args([&port.to_string(), "Dune - Herbert.txt"]);
    let terminal = Terminal::run(command);
    let received = reader(port, ReaderScript::default()).join().unwrap();
    assert_eq!(received.books.len(), 1);
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
}

/// One that hasn't named itself yet still has the main one's name.
pub fn threads(pid: u32) -> Vec<String> {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .into_iter()
        .flatten()
        .filter_map(|task| {
            let path = task.ok()?.path();
            (path.file_name()?.to_str()? != pid.to_string())
                .then(|| std::fs::read_to_string(path.join("comm")).ok())?
        })
        .map(|name| name.trim().to_owned())
        .collect()
}

#[test]
fn a_send_adds_one_thread_for_the_keys_and_none_for_the_question() {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send(64 * 1024, &[], &[]);
    let pid = terminal.pid();
    let reader = reader(port, slowly());
    let asking = {
        terminal.wait_for(ASKED);
        threads(pid)
    };
    terminal.press("y");
    let sending: Vec<Vec<String>> = core::iter::from_fn(|| {
        thread::sleep(Duration::from_millis(5));
        (!reader.is_finished()).then(|| threads(pid))
    })
    .collect();
    assert_eq!(reader.join().unwrap().books.len(), 1);
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
    let budget = BTreeSet::from(["async-io", HELPER_THREAD, KEYS_THREAD]);
    for sample in sending.iter().chain([&asking]) {
        assert!(sample.len() <= budget.len(), "over budget: {sample:?}");
        assert!(
            sample
                .iter()
                .all(|name| budget.contains(name.as_str()) || name == "calibre-files"),
            "a thread outside the budget: {sample:?}"
        );
    }
    assert!(
        sending.iter().any(|sample| budget
            .iter()
            .all(|name| sample.iter().any(|seen| seen == name))),
        "{sending:?}"
    );
}

#[test]
fn the_log_goes_to_its_file_and_never_to_the_screen() {
    let flags = ["--log", "debug", "--log-file", "tui.log"];
    let Send {
        terminal, folder, ..
    } = send(100, &flags, &[]);
    terminal.wait_for("Listening");
    terminal.press("q");
    let ended = terminal.end();
    exited(&ended, 4, "Delivered 0 of 1 book(s).");
    assert!(!ended.written.contains("DEBUG"), "{ended:?}");
    let log = logged(folder.path());
    for line in [
        "DEBUG calibre_files: chose the frontend ui=Tui",
        "INFO calibre_files::core: trace=Core(CancelReceived)",
    ] {
        assert!(log.contains(line), "{log}");
    }

    let Send {
        terminal, folder, ..
    } = send(100, &["--log", "debug"], &[]);
    terminal.wait_for("Listening");
    terminal.press("q");
    let ended = terminal.end();
    assert!(!ended.written.contains("DEBUG"), "{ended:?}");
    assert!(!folder.path().join("tui.log").exists());
}

fn logged(folder: &Path) -> String {
    std::fs::read_to_string(folder.join("tui.log")).unwrap()
}

#[rstest]
#[case::filter(&["--log", "["], "--log \"[\" isn't a log filter")]
#[case::log_file(&["--log-file", "missing/tui.log"], "can't be opened for appending")]
#[case::json(&["--ui", "tui", "--format", "json"], "--ui tui can't print --format json")]
fn a_refusal_comes_before_the_screen(#[case] flags: &[&str], #[case] message: &str) {
    let Send {
        terminal,
        folder: _folder,
        ..
    } = send(100, flags, &[]);
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(2), "{ended:?}");
    assert!(ended.written.contains(message), "{ended:?}");
    assert!(!ended.written.contains(ENTER), "{ended:?}");
}

#[test]
fn the_tui_without_a_terminal_is_refused_before_listening() {
    let child = common::Child::run(
        &["send", "--yes", "--ui", "tui", "--port", "9", "Dune.txt"],
        None,
    );
    assert_eq!(child.code, Some(2), "{child:?}");
    assert_eq!(
        child.stderr,
        ["calibre-files: --ui tui needs a terminal for both its input and its output"]
    );
}

#[test]
fn the_console_runs_in_ci() {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send(100, &["--yes"], &[("CI", "true")]);
    let received = reader(port, ReaderScript::default()).join().unwrap();
    assert_eq!(received.books.len(), 1);
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(0), "{ended:?}");
    assert!(!ended.written.contains(ENTER), "{ended:?}");
}

/// As on a serial line, or in a pseudo-terminal that a script opened.
#[rstest]
#[case::neither(0, 0)]
#[case::no_rows(0, 80)]
#[case::no_columns(24, 0)]
fn the_console_runs_in_a_terminal_without_a_size(#[case] rows: u16, #[case] columns: u16) {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send_in((rows, columns), 100, &[], &[]);
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(ASKED);
    terminal.press("y\n");
    assert_eq!(reader.join().unwrap().books.len(), 1);
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(0), "{ended:?}");
    assert!(!ended.written.contains(ENTER), "{ended:?}");
}

/// Some openers set the size only once the program is running.
#[test]
fn the_tui_that_was_asked_for_is_drawn_once_the_terminal_has_a_size() {
    let Send {
        terminal,
        folder: _folder,
        ..
    } = send_in((0, 0), 100, &["--ui", "tui"], &[]);
    terminal.wait_for(ENTER);
    terminal.resize(24, 80);
    terminal.wait_for("Notices");
    terminal.press("q");
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}

/// A shell with job control starts a job of its own, and waits for it.
pub const JOB: &str = r#"set -m; "$@" & wait $!"#;
/// `timeout` moves to a process group of its own; the shell keeps the terminal's foreground.
pub const TIMEOUT: &str = r#"timeout 60 "$@"; exit $?"#;
/// The shell's own process group, which is the foreground one.
pub const CHILD: &str = r#""$@"; exit $?"#;

pub fn in_a_shell(script: &str, program: &Command) -> Command {
    let mut shell = Command::new("bash");
    shell
        .args(["-c", script, "bash"])
        .arg(program.get_program())
        .args(program.get_args())
        .current_dir(program.get_current_dir().unwrap());
    for (name, value) in program.get_envs() {
        match value {
            Some(value) => shell.env(name, value),
            None => shell.env_remove(name),
        };
    }
    shell
}

#[rstest]
#[case::a_shells_job(JOB)]
#[case::under_timeout(TIMEOUT)]
fn the_console_runs_in_the_background(#[case] script: &str) {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send_by(
        |program| in_a_shell(script, &program),
        (24, 80),
        100,
        &["--yes"],
        &[],
    );
    let received = reader(port, ReaderScript::default()).join().unwrap();
    assert_eq!(received.books.len(), 1);
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(0), "{ended:?}");
    assert!(!ended.written.contains(ENTER), "{ended:?}");
}

#[rstest]
#[case::a_shells_job(JOB)]
#[case::under_timeout(TIMEOUT)]
fn the_tui_in_the_background_is_refused_before_listening(#[case] script: &str) {
    let Send {
        terminal,
        folder: _folder,
        ..
    } = send_by(
        |program| in_a_shell(script, &program),
        (24, 80),
        100,
        &["--ui", "tui"],
        &[],
    );
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(2), "{ended:?}");
    assert!(
        ended
            .written
            .contains("--ui tui needs to run in the terminal's foreground"),
        "{ended:?}"
    );
    assert!(!ended.written.contains(ENTER), "{ended:?}");
}

#[test]
fn the_tui_runs_in_a_foreground_that_a_shell_leads() {
    let Send {
        terminal,
        folder: _folder,
        ..
    } = send_by(
        |program| in_a_shell(CHILD, &program),
        (24, 80),
        100,
        &[],
        &[],
    );
    terminal.wait_for("Notices");
    terminal.press("q");
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}
