// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::fs::{self, File};
use std::process::Command;
use std::time::{Duration, SystemTime};

use calibre_files_test_support::ReaderScript;
use rstest::rstest;
use tempfile::TempDir;

use crate::common::{self, unused_port};
use crate::pty::{ENTER, Ended, Terminal, hung_up_after};
use crate::sends::{CTRL_C, exited, reader};

const DOWN: &str = "\u{1b}[B";
const RIGHT: &str = "\u{1b}[C";
const LEFT: &str = "\u{1b}[D";
const HOME: &str = "\u{1b}[H";

fn home() -> TempDir {
    let home = tempfile::tempdir().unwrap();
    let downloads = home.path().join("Downloads");
    fs::create_dir_all(downloads.join("Novels")).unwrap();
    fs::write(downloads.join("Dune.txt"), "x").unwrap();
    fs::write(downloads.join("Walden.txt"), "xx").unwrap();
    fs::write(downloads.join("Novels/Middlemarch.txt"), "xxx").unwrap();
    File::options()
        .write(true)
        .open(downloads.join("Walden.txt"))
        .unwrap()
        .set_modified(
            SystemTime::now()
                .checked_sub(Duration::from_secs(60))
                .unwrap(),
        )
        .unwrap();
    home
}

fn program(home: &TempDir, arguments: &[&str]) -> Command {
    let mut command = common::command(home.path(), None);
    command
        .env("HOME", home.path())
        .env("TERM", "xterm-256color")
        .env_remove("CI")
        .args(arguments);
    command
}

#[test]
fn books_from_two_folders_are_sent_in_the_order_they_were_ticked() {
    let home = home();
    let port = unused_port();
    let terminal = Terminal::run(program(
        &home,
        &["--yes", "--no-discovery", "--port", &port.to_string()],
    ));
    terminal.wait_for("Walden.txt");
    assert!(
        std::net::TcpListener::bind((core::net::Ipv4Addr::UNSPECIFIED, port)).is_ok(),
        "listening before any book is chosen"
    );
    terminal.press(&format!("{DOWN}{DOWN} {HOME}{RIGHT}"));
    terminal.wait_for("Middlemarch.txt");
    terminal.press(" \r");
    let received = reader(port, ReaderScript::default()).join().unwrap();
    assert_eq!(
        received
            .books
            .iter()
            .map(|book| book.length)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 2 of 2 book(s).");
}

#[test]
fn a_key_struck_right_after_enter_reaches_the_send() {
    let home = home();
    let port = unused_port().to_string();
    let terminal = Terminal::run(program(&home, &["--no-discovery", "--port", &port]));
    terminal.wait_for("Dune.txt");
    terminal.press(&format!("{DOWN}\rq"));
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}

fn quit(ended: &Ended) {
    assert_eq!(ended.status.code(), Some(4), "{ended:?}");
    assert_eq!(ended.after_the_screen(), "", "{ended:?}");
}

#[rstest]
#[case::q("q")]
#[case::ctrl_c(CTRL_C)]
fn quitting_prints_nothing(#[case] key: &str) {
    let terminal = Terminal::run(program(&home(), &[]));
    terminal.wait_for("Choose");
    terminal.press(key);
    quit(&terminal.end());
}

#[test]
fn an_interrupt_quits() {
    use rustix::process::{Pid, Signal, kill_process};

    let home = home();
    let terminal = Terminal::run(program(&home, &[]));
    terminal.wait_for("Dune.txt");
    let pid = Pid::from_raw(i32::try_from(terminal.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::INT).unwrap();
    quit(&terminal.end());
}

#[test]
fn a_terminal_that_is_gone_ends_the_program() {
    use crate::sends::in_a_shell;

    let home = home();
    let ignoring = in_a_shell(r#"trap "" HUP; exec "$@" 2>errors"#, &program(&home, &[]));
    let status = hung_up_after("Dune.txt", "", ignoring);
    assert_eq!(status.code(), Some(5), "{status:?}");
    let errors = fs::read_to_string(home.path().join("errors")).unwrap();
    assert!(errors.contains("so nothing was sent"), "{errors}");
}

#[rstest]
#[case::nothing(&[], "Dune.txt")]
#[case::the_command(&["send"], "Dune.txt")]
#[case::options(&["--yes", "--ui", "tui"], "Dune.txt")]
#[case::a_folder(&["Downloads/Novels"], "Middlemarch.txt")]
#[case::the_command_and_a_folder(&["send", "Downloads/Novels"], "Middlemarch.txt")]
fn the_picker_opens(#[case] arguments: &[&str], #[case] listed: &str) {
    let home = home();
    let terminal = Terminal::run(program(&home, arguments));
    terminal.wait_for("Choose");
    terminal.wait_for(listed);
    terminal.press("q");
    quit(&terminal.end());
}

#[test]
fn the_folder_it_runs_in_can_be_gone_up_from() {
    let home = home();
    let mut command = program(&home, &["."]);
    command.current_dir(home.path().join("Downloads/Novels"));
    let terminal = Terminal::run(command);
    terminal.wait_for("Middlemarch.txt");
    terminal.press(LEFT);
    terminal.wait_for("Dune.txt");
    terminal.press("q");
    quit(&terminal.end());
}

#[test]
fn a_resized_window_is_drawn_again() {
    let home = home();
    let terminal = Terminal::run(program(&home, &[]));
    terminal.wait_for("Dune.txt");
    terminal.resize(8, 41);
    terminal.wait_for("\u{1b}[8;1H└");
    terminal.press("q");
    quit(&terminal.end());
}

fn refused(ended: &Ended, message: &str) {
    assert_eq!(ended.status.code(), Some(2), "{ended:?}");
    assert!(ended.written.contains(message), "{ended:?}");
    assert!(!ended.written.contains(ENTER), "{ended:?}");
}

#[rstest]
#[case::the_console(&["--ui", "console"], &[], "<FILE>...")]
#[case::json(&["send", "--format", "json"], &[], "<FILE>...")]
#[case::a_dumb_terminal(&[], &[("TERM", "dumb")], "Usage: calibre-files [OPTIONS] <FILE>...")]
#[case::ci(&["send"], &[("CI", "true")], "Usage: calibre-files send <FILE>...")]
#[case::a_bad_option(&["--port", "0"], &[], "invalid value '0'")]
fn the_usage_is_printed_where_the_picker_cant_open(
    #[case] arguments: &[&str],
    #[case] environment: &[(&str, &str)],
    #[case] message: &str,
) {
    let home = home();
    let mut command = program(&home, arguments);
    command.envs(environment.iter().copied());
    refused(&Terminal::run(command).end(), message);
}

#[test]
fn a_bad_log_filter_is_refused_before_the_picker_opens() {
    let home = home();
    let terminal = Terminal::run(program(&home, &["--log", "["]));
    refused(&terminal.end(), "isn't a log filter");
}

#[test]
fn bad_settings_are_refused_before_the_picker_opens() {
    let home = home();
    let command = program(&home, &[]);
    fs::write(
        home.path().join("settings/calibre-files/config.toml"),
        "port = 0",
    )
    .unwrap();
    refused(&Terminal::run(command).end(), "config.toml");
}

#[test]
fn a_bad_password_is_refused_before_the_picker_opens() {
    let home = home();
    let terminal = Terminal::run(program(&home, &["--password"]));
    terminal.wait_for("Password for KOReader");
    terminal.press("\r");
    refused(&terminal.end(), "not a usable password");
}

#[rstest]
#[case::among_books(&["Downloads", "Downloads/Dune.txt"])]
#[case::two(&["Downloads", "Downloads/Novels"])]
fn a_folder_that_isnt_alone_is_refused(#[case] arguments: &[&str]) {
    let home = home();
    let terminal = Terminal::run(program(&home, arguments));
    terminal.close_with("q");
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(2), "{ended:?}");
    assert!(!ended.written.contains("Choose"), "{ended:?}");
}

#[test]
fn the_log_names_no_file_or_folder() {
    let home = home();
    let terminal = Terminal::run(program(
        &home,
        &["--log", "trace", "--log-file", "picker.log"],
    ));
    terminal.wait_for("Dune.txt");
    terminal.press(RIGHT);
    terminal.wait_for("Middlemarch.txt");
    terminal.press("q");
    quit(&terminal.end());
    let log = fs::read_to_string(home.path().join("picker.log")).unwrap();
    assert_eq!(log.matches("read a folder").count(), 2, "{log}");
    assert!(log.contains("chosen=InTheHomeFolder"), "{log}");
    assert!(log.contains("action=Open"), "{log}");
    for name in ["Dune", "Novels", "Middlemarch", "Downloads"] {
        assert!(!log.contains(name), "{name} in {log}");
    }
}

#[test]
fn a_folder_below_a_name_that_isnt_utf8_is_refused_by_its_whole_path() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let home = home();
    let below = home.path().join(OsStr::from_bytes(b"caf\xe9"));
    fs::create_dir(&below).unwrap();
    let mut command = program(&home, &["."]);
    command.current_dir(below);
    let ended = Terminal::run(command).end();
    assert_eq!(ended.status.code(), Some(2), "{ended:?}");
    assert!(ended.written.contains("/caf"), "{ended:?}");
}
