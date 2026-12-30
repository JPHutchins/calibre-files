// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;

use calibre_files_test_support::ReaderScript;
use rstest::rstest;

use crate::pty::{RESULT, Terminal};
use crate::sends::{ASKED, CTRL_C, Send, exited, reader, send};

/// Longer than Enter and Esc must wait after the end.
const READ: Duration = Duration::from_millis(1_300);
const A_MOMENT: Duration = Duration::from_millis(300);

/// Nothing that the session needed is left.
fn stays_open(terminal: &mut Terminal, port: u16) {
    use std::collections::BTreeSet;

    use calibre_files::tui::keys::KEYS_THREAD;

    use crate::sends::threads;

    terminal.wait_for(RESULT);
    assert!(
        terminal.runs_for(A_MOMENT),
        "{written:?}",
        written = terminal.written()
    );
    assert!(
        std::net::TcpListener::bind((core::net::Ipv4Addr::UNSPECIFIED, port)).is_ok(),
        "still listening"
    );
    assert_eq!(
        threads(terminal.pid()).into_iter().collect::<BTreeSet<_>>(),
        ["async-io", KEYS_THREAD].map(str::to_owned).into()
    );
}

#[rstest]
#[case::q("q")]
#[case::ctrl_c(CTRL_C)]
fn a_delivery_stays_open_and_a_key_that_quits_lets_the_reader_go(#[case] key: &str) {
    use calibre_files_test_support::Ending;

    let Send {
        mut terminal,
        port,
        folder: _folder,
    } = send(100, &["--yes"], &[]);
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(RESULT);
    terminal.press("yn x");
    assert!(terminal.runs_for(READ));
    assert!(!reader.is_finished());
    terminal.press(key);
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
    let received = reader.join().unwrap();
    assert_eq!(received.books.len(), 1);
    assert_eq!(received.ending, Ending::Ejected);
}

#[rstest]
#[case::enter("\r")]
#[case::esc("\u{1b}")]
fn a_no_pressed_twice_declines_and_stays_open(#[case] key: &str) {
    let Send {
        mut terminal,
        port,
        folder: _folder,
    } = send(100, &[], &[]);
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(ASKED);
    terminal.press(key);
    std::thread::sleep(Duration::from_millis(50));
    terminal.press(key);
    assert!(reader.join().unwrap().books.is_empty());
    stays_open(&mut terminal, port);
    terminal.press("q");
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}

#[test]
fn a_question_that_nobody_answered_stays_open() {
    let Send {
        mut terminal,
        port,
        folder: _folder,
    } = send(100, &["--confirmation-timeout", "1"], &[]);
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(ASKED);
    stays_open(&mut terminal, port);
    assert!(reader.join().unwrap().books.is_empty());
    terminal.press("q");
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}

#[test]
fn a_send_that_no_reader_came_for_stays_open() {
    let Send {
        mut terminal,
        port,
        folder: _folder,
    } = send(100, &["--timeout", "1"], &[]);
    stays_open(&mut terminal, port);
    terminal.press("q");
    exited(&terminal.end(), 3, "Delivered 0 of 1 book(s).");
}

#[test]
fn a_book_that_the_reader_refused_stays_open() {
    let Send {
        mut terminal,
        port,
        folder: _folder,
    } = send(100, &["--yes"], &[]);
    let refusing = ReaderScript {
        accepted_extensions: Box::new(["epub".into()]),
        ..ReaderScript::default()
    };
    let reader = reader(port, refusing);
    terminal.wait_for(RESULT);
    assert!(terminal.runs_for(A_MOMENT));
    terminal.press("q");
    exited(&terminal.end(), 1, "Delivered 0 of 1 book(s).");
    assert!(reader.join().unwrap().books.is_empty());
}

fn send_to(port: u16, book: &str) -> (Terminal, tempfile::TempDir) {
    use crate::common;

    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Dune - Herbert.txt"), "text").unwrap();
    let mut command = common::command(folder.path(), None);
    command
        .args(["--ui", "tui", "--yes", "--no-discovery", "--port"])
        .args([&port.to_string(), book]);
    (Terminal::run(command), folder)
}

#[test]
fn a_send_that_couldnt_start_stays_open() {
    let held = std::net::TcpListener::bind((core::net::Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let (mut terminal, _folder) = send_to(held.local_addr().unwrap().port(), "Dune - Herbert.txt");
    terminal.wait_for(RESULT);
    assert!(terminal.runs_for(A_MOMENT));
    terminal.press("q");
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(6), "{ended:?}");
    assert!(ended.after_the_screen().contains("is in use"), "{ended:?}");
}

fn missing_book() -> (Terminal, tempfile::TempDir) {
    use crate::common::unused_port;

    let port = unused_port();
    let (mut terminal, folder) = send_to(port, "Missing.txt");
    stays_open(&mut terminal, port);
    (terminal, folder)
}

fn exited_for_the_missing_book(terminal: Terminal) {
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(2), "{ended:?}");
    assert!(ended.after_the_screen().contains("not found"), "{ended:?}");
}

#[test]
fn a_book_that_isnt_there_stays_open() {
    let (terminal, _folder) = missing_book();
    terminal.press("q");
    exited_for_the_missing_book(terminal);
}

#[test]
fn a_real_interrupt_closes_the_end_with_its_own_exit_code() {
    use rustix::process::{Pid, Signal, kill_process};

    let (terminal, _folder) = missing_book();
    let pid = Pid::from_raw(i32::try_from(terminal.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::INT).unwrap();
    exited_for_the_missing_book(terminal);
}

#[test]
fn the_end_is_drawn_again_in_a_resized_window() {
    let (mut terminal, _folder) = missing_book();
    let titles = |terminal: &Terminal| terminal.written().matches("Notices").count();
    assert_eq!(titles(&terminal), 1);
    terminal.resize(12, 50);
    assert!(terminal.runs_for(READ));
    assert_eq!(titles(&terminal), 2);
    terminal.press("q");
    exited_for_the_missing_book(terminal);
}
