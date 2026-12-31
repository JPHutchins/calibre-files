// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use calibre_files::cli::RIGHT_CLICKED;
use calibre_files::hand_over::{Meeting, Waits, hand_over};
use calibre_files_test_support::{Ending, ReaderScript};
use tempfile::TempDir;

use crate::common::unused_port;
use crate::picks::{home, program};
use crate::pty::{ENTER, Ended, RESULT, Terminal};
use crate::sends::{exited, reader};

const BELL: &str = "\u{7}";
const CLOSE: &str = "Press Enter to close this window.";

/// Right-clicks these in the folder with books, and gives back each window opened for them. A program
/// that another test is just starting can keep a copy of the lock, so it is tried until none waits.
fn right_click(home: &TempDir, names: &[&str]) -> Vec<Terminal> {
    let folder = home.path().join("runtime/calibre-files/right-click");
    let meeting = Meeting::in_folder(folder.clone()).unwrap();
    let windows = RefCell::new(Vec::new());
    let hand = |files: &[PathBuf]| {
        hand_over(&meeting, files, &Waits::default(), &|| {
            windows
                .borrow_mut()
                .push(Terminal::run(program(home, &[RIGHT_CLICKED])));
            Ok(())
        })
        .unwrap();
    };
    let one_waits = || {
        fs::read_dir(&folder).unwrap().any(|file| {
            let name = file.unwrap().file_name();
            name.to_string_lossy().starts_with("click-")
        })
    };
    let files: Vec<PathBuf> = names
        .iter()
        .map(|name| home.path().join("Downloads").join(name))
        .collect();
    hand(&files);
    while one_waits() {
        hand(&[]);
    }
    windows.into_inner()
}

fn configured(home: &TempDir, config: &str) {
    let folder = home.path().join("settings/calibre-files");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("config.toml"), format!("version = 1\n{config}")).unwrap();
}

fn waited_for_enter(terminal: Terminal) -> Ended {
    terminal.wait_for(CLOSE);
    terminal.press("\r");
    terminal.end()
}

#[test]
fn an_open_window_sends_what_is_right_clicked_and_rings_once_for_each_time() {
    let (home, port) = (home(), unused_port());
    let terminal = Terminal::run(program(
        &home,
        &["--yes", "--no-discovery", "--port", &port.to_string()],
    ));
    terminal.wait_for("Dune.txt");
    let reader = reader(port, ReaderScript::default());
    for (sends, name) in [(1, "Dune.txt"), (2, "Walden.txt")] {
        assert!(right_click(&home, &[name]).is_empty());
        terminal.wait_for_times(sends, RESULT);
        assert_eq!(terminal.written().matches(BELL).count(), sends);
    }
    terminal.press("q");
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
    let received = reader.join().unwrap();
    assert_eq!(received.books.len(), 2);
    assert_eq!(received.ending, Ending::Ejected);
}

#[test]
fn a_window_opened_for_books_sends_them_without_ringing_and_takes_more() {
    let (home, port) = (home(), unused_port());
    configured(
        &home,
        &format!("port = {port}\ndiscovery = false\nconfirm = false\n"),
    );
    let mut windows = right_click(&home, &["Walden.txt", "Dune.txt"]);
    let terminal = windows.pop().unwrap();
    assert!(windows.is_empty());
    terminal.wait_for("Walden.txt");
    assert!(!terminal.written().contains(BELL));
    assert!(right_click(&home, &["Novels/Middlemarch.txt"]).is_empty());
    assert_eq!(terminal.written().matches(BELL).count(), 1);
    let reader = reader(port, ReaderScript::default());
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 3 of 3 book(s).");
    let lengths: Vec<_> = reader
        .join()
        .unwrap()
        .books
        .iter()
        .map(|book| book.length)
        .collect();
    assert_eq!(lengths, [1, 2, 3]);
}

#[test]
fn a_busy_window_doesnt_ring_and_another_names_the_books() {
    let (home, port) = (home(), unused_port());
    let terminal = Terminal::run(program(
        &home,
        &[
            "--no-discovery",
            "--port",
            &port.to_string(),
            "Downloads/Dune.txt",
        ],
    ));
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(crate::sends::ASKED);
    let told = right_click(&home, &["Walden.txt"]).pop().unwrap();
    let ended = waited_for_enter(told);
    assert!(
        ended.written.contains("window is busy with another send")
            && ended.written.contains("Walden.txt"),
        "{ended:?}"
    );
    assert!(!ended.written.contains(ENTER), "{ended:?}");
    assert!(!terminal.written().contains(BELL));
    std::thread::sleep(crate::again::READ);
    terminal.press("y");
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
    assert_eq!(reader.join().unwrap().books.len(), 1);
}

#[test]
fn a_window_that_cant_start_waits_until_its_reason_is_read() {
    let home = home();
    configured(&home, "port = 0");
    let window = right_click(&home, &["Dune.txt"]).pop().unwrap();
    let ended = waited_for_enter(window);
    assert_eq!(ended.status.code(), Some(2), "{ended:?}");
    assert!(ended.written.contains("config.toml"), "{ended:?}");
}

#[test]
fn a_window_whose_send_was_refused_closes_with_q() {
    let window = right_click(&home(), &["Gone.txt"]).pop().unwrap();
    window.close_with("q");
    let ended = window.end();
    assert_eq!(ended.status.code(), Some(2), "{ended:?}");
    assert!(!ended.written.contains(CLOSE), "{ended:?}");
}

#[test]
fn a_window_that_comes_too_late_closes_at_once() {
    let ended = Terminal::run(program(&home(), &[RIGHT_CLICKED])).end();
    assert_eq!(ended.status.code(), Some(0), "{ended:?}");
    assert_eq!(ended.written, "");
}
