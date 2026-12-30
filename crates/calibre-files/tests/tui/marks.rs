// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;
use std::net::TcpListener;
use std::thread::{self, JoinHandle};

use calibre_files_test_support::{Ending, ReaderScript, session};
use rstest::rstest;
use tempfile::TempDir;

use crate::common::{connect_once_listening, unused_port, with_another_version, write_endless};
use crate::picks::{DOWN, home, program, quit};
use crate::pty::Terminal;
use crate::sends::{ASKED, exited, reader};

/// Longer than a key meant for what was on the screen before is ignored.
const READ: Duration = Duration::from_secs(2);

fn opened() -> (TempDir, u16, Terminal) {
    let (home, port) = (home(), unused_port());
    let terminal = choosing(&home, port);
    (home, port, terminal)
}

fn choosing(home: &TempDir, port: u16) -> Terminal {
    let terminal = Terminal::run(program(
        home,
        &["--no-discovery", "--port", &port.to_string()],
    ));
    terminal.wait_for("Walden.txt");
    terminal
}

fn accept(terminal: &Terminal) {
    terminal.wait_for(ASKED);
    thread::sleep(READ);
    terminal.press("y");
    thread::sleep(READ);
}

/// What the reader received, or a failure when it is still connected after 20 seconds.
fn finished<T>(reader: JoinHandle<T>) -> T {
    assert!(
        (0..200).any(|_| {
            thread::sleep(Duration::from_millis(100));
            reader.is_finished()
        }),
        "the reader is still connected"
    );
    reader.join().unwrap()
}

#[test]
fn a_reader_accepted_over_the_list_shows_its_marks_and_gets_the_books() {
    let (_home, port, terminal) = opened();
    let reader = reader(port, with_another_version("Dune - Unknown.txt"));
    accept(&terminal);
    terminal.wait_for("version");
    terminal.press(&format!("{DOWN}{DOWN}\r"));
    assert_eq!(finished(reader).books.len(), 1);
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
}

#[test]
fn a_book_that_takes_hours_to_compare_holds_up_neither_the_keys_nor_another_book() {
    let home = home();
    write_endless(&home.path().join("Downloads/Endless.txt"));
    let port = unused_port();
    let terminal = choosing(&home, port);
    let reader = reader(port, with_another_version("Endless - Unknown.txt"));
    accept(&terminal);
    terminal.press(&format!("{DOWN}{DOWN}{DOWN} "));
    terminal.wait_for("\u{1b}[7mx");
    terminal.press("\r");
    assert_eq!(finished(reader).books.len(), 1);
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
}

#[test]
fn with_its_port_taken_the_list_says_so_and_enter_tries_again() {
    let taken = TcpListener::bind((core::net::Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let home = home();
    let terminal = choosing(&home, port);
    terminal.wait_for("marks:");
    terminal.press(&format!("{DOWN}\r"));
    terminal.wait_for("perhaps");
    terminal.close_with("q");
    exited(
        &terminal.end(),
        6,
        &format!(
            "calibre-files: port {port} is in use, perhaps by calibre: close it, or choose another with --port"
        ),
    );
}

#[test]
fn quitting_lets_the_reader_go() {
    let (_home, port, terminal) = opened();
    let reader = reader(port, ReaderScript::default());
    accept(&terminal);
    terminal.press("q");
    assert_eq!(finished(reader).ending, Ending::Ejected);
    quit(&terminal.end());
}

/// As a key that is held down repeats it.
#[rstest]
#[case::over_the_list(false)]
#[case::right_after_the_choice(true)]
fn an_enter_that_repeats_doesnt_answer_a_question_that_just_opened(#[case] chosen: bool) {
    let (_home, port, terminal) = opened();
    let choose = || {
        terminal.press(&format!("{DOWN}\r"));
        terminal.wait_for("Notices");
    };
    if chosen {
        choose();
    }
    let reader = reader(port, ReaderScript::default());
    if !chosen {
        terminal.wait_for(ASKED);
    }
    for _ in 0..20 {
        terminal.press("\r");
        thread::sleep(Duration::from_millis(100));
    }
    accept(&terminal);
    if !chosen {
        choose();
    }
    assert_eq!(finished(reader).books.len(), 1);
    terminal.close_with("q");
    exited(&terminal.end(), 0, "Delivered 1 of 1 book(s).");
}

#[rstest]
#[case::whose_reader_left(true, "", "left:")]
#[case::answered_with_the_same_key(false, "\r", "away:")]
fn an_enter_for_a_question_doesnt_choose_a_book(
    #[case] leaves: bool,
    #[case] answer: &str,
    #[case] says: &str,
) {
    use futures_lite::FutureExt;

    let (_home, port, mut terminal) = opened();
    terminal.press(DOWN);
    terminal.wait_for("send");
    let (leave, leaving) = async_channel::bounded::<()>(1);
    let reader = thread::spawn(move || {
        async_io::block_on(async {
            let link = connect_once_listening(port).await;
            async { drop(session(link, &ReaderScript::default()).await) }
                .or(async { leaving.recv().await.unwrap_or_default() })
                .await;
        });
    });
    terminal.wait_for(ASKED);
    thread::sleep(READ);
    if leaves {
        leave.try_send(()).unwrap();
        terminal.wait_for(says);
    }
    terminal.press(&format!("{answer}\r"));
    terminal.wait_for(says);
    assert!(terminal.runs_for(READ));
    assert!(!terminal.written().contains("Notices"));
    terminal.press("\r");
    terminal.wait_for("Notices");
    finished(reader);
    terminal.press("q");
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}
