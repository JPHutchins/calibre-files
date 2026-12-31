// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;
use std::thread;

use calibre_files_test_support::{Ending, ReaderScript};
use rstest::rstest;

use crate::common::unused_port;
use crate::picks::{DOWN, home, program};
use crate::pty::{RESULT, Terminal};
use crate::sends::{ASKED, exited, reader};

/// Longer than a key meant for what was on the screen before is ignored.
pub const READ: Duration = Duration::from_millis(1_500);

fn once_read(terminal: &Terminal, keys: &str) {
    thread::sleep(READ);
    terminal.press(keys);
}

#[test]
fn two_sends_go_over_one_connection_and_ask_about_the_reader_once() {
    let (home, port) = (home(), unused_port());
    let terminal = Terminal::run(program(
        &home,
        &["--no-discovery", "--port", &port.to_string()],
    ));
    terminal.wait_for("Walden.txt");
    let reader = reader(port, ReaderScript::default());
    terminal.wait_for(ASKED);
    once_read(&terminal, "y");
    once_read(&terminal, &format!("{DOWN}\r"));
    terminal.wait_for(RESULT);
    once_read(&terminal, "\r");
    terminal.wait_for("already");
    once_read(&terminal, &format!("{DOWN}\r"));
    terminal.wait_for_times(2, RESULT);
    terminal.press("q");
    let ended = terminal.end();
    exited(&ended, 0, "Delivered 1 of 1 book(s).");
    assert_eq!(ended.after_the_screen().matches("Delivered").count(), 2);
    assert_eq!(ended.written.matches(ASKED).count(), 1);
    let received = reader.join().unwrap();
    assert_eq!(
        received
            .books
            .iter()
            .map(|book| book.length)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(received.ending, Ending::Ejected);
}

#[rstest]
#[case::enter("\r")]
#[case::esc("\u{1b}")]
fn after_a_named_book_that_nobody_came_for_the_list_sends_it(#[case] key: &str) {
    let (home, port) = (home(), unused_port());
    let terminal = Terminal::run(program(
        &home,
        &[
            "--yes",
            "--no-discovery",
            "--timeout",
            "1",
            "--port",
            &port.to_string(),
            "Downloads/Walden.txt",
        ],
    ));
    terminal.wait_for(RESULT);
    once_read(&terminal, key);
    terminal.wait_for("[x]");
    let reader = reader(port, ReaderScript::default());
    once_read(&terminal, "\r");
    terminal.wait_for_times(2, RESULT);
    terminal.press("q");
    exited(&terminal.end(), 3, "Delivered 1 of 1 book(s).");
    assert_eq!(reader.join().unwrap().books.len(), 1);
}
