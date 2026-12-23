// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::process::Command;

use rstest::rstest;

use crate::pty::hung_up_after;

/// The system ends a program whose terminal is gone, unless it ignores being told.
const IGNORING: &str = r#"trap "" HUP; exec "$@""#;

fn send(book: &str) -> (Command, tempfile::TempDir) {
    use crate::common;
    use crate::common::unused_port;
    use crate::sends::in_a_shell;

    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Dune - Herbert.txt"), "text").unwrap();
    let mut command = common::command(folder.path(), None);
    command
        .args(["--ui", "tui", "--yes", "--no-discovery", "--port"])
        .args([&unused_port().to_string(), book]);
    (in_a_shell(IGNORING, &command), folder)
}

/// Long before it gives up on the reader. Its stop can't be shown, so the TUI has failed.
///
/// The keys can't be read past one that crossterm doesn't know.
#[rstest]
#[case::untouched("")]
#[case::after_a_key("x")]
#[case::after_an_unknown_key("\u{1b}[E")]
fn a_send_whose_terminal_is_gone_is_stopped(#[case] keys: &str) {
    let (command, _folder) = send("Dune - Herbert.txt");
    let status = hung_up_after("Listening", keys, command);
    assert_eq!(status.code(), Some(5), "{status:?}");
}

/// Nothing is drawn any more, so only looking for a hang-up can tell that nobody can close it.
#[rstest]
#[case::untouched("")]
#[case::after_a_key("x")]
#[case::after_an_unknown_key("\u{1b}[E")]
fn an_end_whose_terminal_is_gone_is_closed(#[case] keys: &str) {
    use crate::pty::CLOSING;

    let (command, _folder) = send("Missing.txt");
    let status = hung_up_after(CLOSING, keys, command);
    assert_eq!(status.code(), Some(2), "{status:?}");
}

/// One at a time, they would take longer than a test may.
#[test]
fn keys_typed_together_are_read_together() {
    use crate::pty::Terminal;
    use crate::sends::exited;

    let (command, _folder) = send("Dune - Herbert.txt");
    let terminal = Terminal::run(command);
    terminal.wait_for("Listening");
    terminal.press(&format!("{idle}q", idle = "x".repeat(400)));
    exited(&terminal.end(), 4, "Delivered 0 of 1 book(s).");
}
