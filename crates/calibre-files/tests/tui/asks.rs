// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_test_support::ReaderScript;
use rstest::rstest;

use crate::common::with_another_version;
use crate::sends::{ASKED, CHILD, JOB, Send, TIMEOUT, exited, in_a_shell, reader, send, send_by};

/// The terminal shows it once the console could read it.
#[rstest]
#[case::confirmation(&["--ui", "console"], ReaderScript::default(), 4)]
#[case::replacement(&["--ui", "console", "--yes"], with_another_version("Dune - Herbert.txt"), 1)]
fn a_line_typed_before_a_question_doesnt_answer_it(
    #[case] flags: &[&str],
    #[case] script: ReaderScript,
    #[case] declined: i32,
) {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send(100, flags, &[]);
    terminal.wait_for("Listening");
    terminal.press("yes\n");
    terminal.wait_for("yes\r\n");
    let reader = reader(port, script);
    terminal.wait_for(ASKED);
    terminal.press("n\n");
    assert!(reader.join().unwrap().books.is_empty());
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(declined), "{ended:?}");
}

#[rstest]
#[case::a_shells_job(JOB, &[])]
#[case::under_timeout(TIMEOUT, &[])]
#[case::stderr_in_a_file(r#""$@" 2>errors; exit $?"#, &[])]
#[case::stdin_from_nowhere(r#""$@" </dev/null; exit $?"#, &[])]
#[case::ci(CHILD, &[("CI", "true")])]
fn where_nobody_can_answer_a_different_version_is_left_out_at_once(
    #[case] script: &str,
    #[case] environment: &[(&str, &str)],
) {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send_by(
        |program| in_a_shell(script, &program),
        (24, 80),
        100,
        &["--ui", "console", "--yes"],
        environment,
    );
    let received = reader(port, with_another_version("Dune - Herbert.txt"))
        .join()
        .unwrap();
    assert!(received.books.is_empty());
    let ended = terminal.end();
    assert_eq!(ended.status.code(), Some(1), "{ended:?}");
    assert!(!ended.written.contains(ASKED), "{ended:?}");
    assert!(
        ended.written.contains("--replace sends it anyway."),
        "{ended:?}"
    );
}

/// Unlike the console, it asks on the screen that it draws.
#[test]
fn the_tui_that_was_asked_for_asks_in_ci() {
    let Send {
        terminal,
        port,
        folder: _folder,
    } = send(100, &["--ui", "tui", "--yes"], &[("CI", "true")]);
    let reader = reader(port, with_another_version("Dune - Herbert.txt"));
    terminal.wait_for("Replace");
    terminal.press("q");
    assert!(reader.join().unwrap().books.is_empty());
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}
