// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The programs that a right-click really starts. In the place of a terminal is a script that notes
//! what it was asked to run, which then runs in the tests' own.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

use calibre_files_test_support::ReaderScript;
use tempfile::TempDir;

use crate::common::{command_of, unused_port};
use crate::picks::program;
use crate::pty::Terminal;
use crate::sends::{exited, reader};

const WITHIN: Duration = Duration::from_secs(20);

struct Desk {
    home: TempDir,
    port: u16,
}

impl Desk {
    fn new() -> Self {
        let (home, port) = (tempfile::tempdir().unwrap(), unused_port());
        let folder = home.path();
        for made in ["asked", "bin", "settings/calibre-files"] {
            fs::create_dir_all(folder.join(made)).unwrap();
        }
        let terminal = folder.join("bin/xdg-terminal-exec");
        fs::write(
            &terminal,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >\"$ASKED/$$\"\n",
        )
        .unwrap();
        fs::set_permissions(&terminal, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            folder.join("settings/calibre-files/config.toml"),
            format!("version = 1\nport = {port}\ndiscovery = false\nconfirm = false\n"),
        )
        .unwrap();
        Self { home, port }
    }

    fn click(&self, name: &str) -> Child {
        let folder = self.home.path();
        fs::write(folder.join(name), name).unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let found = std::env::split_paths(&path);
        command_of(env!("CARGO_BIN_EXE_calibre-files-send-to"), folder, None)
            .env("ASKED", folder.join("asked"))
            .env(
                "PATH",
                std::env::join_paths([folder.join("bin")].into_iter().chain(found)).unwrap(),
            )
            .arg(name)
            .spawn()
            .unwrap()
    }

    /// What each terminal was asked to run.
    fn asked(&self) -> Vec<Vec<String>> {
        fs::read_dir(self.home.path().join("asked"))
            .unwrap()
            .map(|asked| fs::read_to_string(asked.unwrap().path()).unwrap())
            .filter(|asked| asked.ends_with("--right-clicked\n"))
            .map(|asked| asked.lines().map(str::to_owned).collect())
            .collect()
    }

    /// Once as many terminals were asked for, the last.
    fn window(&self, terminals: usize) -> Terminal {
        until(|| self.asked().len() == terminals);
        assert_eq!(
            self.asked().pop().unwrap(),
            [env!("CARGO_BIN_EXE_calibre-files"), "--right-clicked"]
        );
        Terminal::run(program(&self.home, &["--right-clicked"]))
    }

    fn met(&self, name: &str) -> PathBuf {
        Path::join(self.home.path(), "runtime/calibre-files/right-click").join(name)
    }

    /// The titles of the books that `window` sends, in order.
    fn sent(&self, window: Terminal, count: usize) -> Vec<String> {
        let reader = reader(self.port, ReaderScript::default());
        window.close_with("q");
        exited(
            &window.end(),
            0,
            &format!("Delivered {count} of {count} book(s)."),
        );
        let received = reader.join().unwrap();
        received
            .books
            .iter()
            .map(|book| book.metadata.title.to_string())
            .collect()
    }
}

fn until(there: impl Fn() -> bool) {
    let begun = Instant::now();
    while !there() {
        assert!(begun.elapsed() < WITHIN, "waited for nothing");
        thread::sleep(Duration::from_millis(5));
    }
}

fn handed(program: Child) {
    let output = program.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn killed(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

/// On a busy machine some come after the rest were collected, and join the end of the send.
#[test]
fn a_hundred_programs_open_one_window_that_sends_every_book() {
    use std::collections::BTreeSet;

    let desk = Desk::new();
    let titles: BTreeSet<String> = (1..=100).map(|number| format!("Saga {number}")).collect();
    let programs: Vec<Child> = titles
        .iter()
        .map(|title| desk.click(&format!("{title}.txt")))
        .collect();
    let window = desk.window(1);
    programs.into_iter().for_each(handed);
    let sent = desk.sent(window, 100);
    assert_eq!(sent.len(), 100);
    assert_eq!(BTreeSet::from_iter(sent), titles);
    assert_eq!(desk.asked().len(), 1);
}

#[test]
fn books_whose_collector_was_killed_come_with_the_next() {
    let desk = Desk::new();
    let collector = desk.click("Dune.txt");
    until(|| fs::read_dir(desk.met("")).is_ok_and(|files| files.count() == 2));
    killed(collector);
    let next = desk.click("Emma.txt");
    let window = desk.window(1);
    handed(next);
    assert_eq!(desk.sent(window, 2).len(), 2);
}

#[test]
fn after_a_collector_that_was_killed_with_an_offer_only_the_next_books_are_sent() {
    let desk = Desk::new();
    let collector = desk.click("Dune.txt");
    until(|| desk.asked().len() == 1);
    assert!(desk.met("offer.json").exists());
    killed(collector);
    let next = desk.click("Emma.txt");
    let window = desk.window(2);
    handed(next);
    let sent = desk.sent(window, 1);
    assert!(sent.iter().all(|book| book.contains("Emma")), "{sent:?}");
}

#[test]
fn after_a_window_that_was_killed_another_opens() {
    use rustix::process::{Pid, Signal, kill_process};

    let desk = Desk::new();
    let first = desk.click("Dune.txt");
    let window = desk.window(1);
    handed(first);
    window.wait_for("Dune.txt");
    let pid = Pid::from_raw(i32::try_from(window.pid()).unwrap()).unwrap();
    kill_process(pid, Signal::KILL).unwrap();
    window.end();
    let next = desk.click("Emma.txt");
    let window = desk.window(2);
    handed(next);
    assert_eq!(desk.sent(window, 1).len(), 1);
}

#[test]
fn without_a_terminal_the_program_says_so() {
    let home = tempfile::tempdir().unwrap();
    let output = command_of(
        env!("CARGO_BIN_EXE_calibre-files-send-to"),
        home.path(),
        None,
    )
    .env("PATH", home.path())
    .arg("Dune.txt")
    .output()
    .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("can't be handed to a calibre-files window")
    );
}
