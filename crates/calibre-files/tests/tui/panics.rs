// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Panics while the TUI has the terminal. The binary has no way to ask for one, so each test runs
//! this test program again, in a pseudo-terminal, on the ignored test that panics.

use std::process::Command;

use calibre_files::console::sink::Std;
use calibre_files::tui::Tui;
use calibre_files::tui::screen::Palette;
use calibre_files::tui::terminal::Tty;
use calibre_files_core::BookFile;
use calibre_files_frontend::{Frontend, Model};

use crate::pty::{Ended, LEAVE, Terminal};

fn run(test: &str) -> Ended {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--ignored", "--nocapture", "--exact", test]);
    Terminal::run(command).end()
}

fn model() -> Model {
    Model::new(Box::new([BookFile("/books/Dune.epub".into())]))
}

#[test]
#[ignore = "run in a pseudo-terminal by a_panic_gives_the_terminal_back_and_is_then_reported"]
fn panic_while_drawing() {
    let mut tui = Tui::new(Tty::default(), Palette::Colour, &Std);
    tui.setup().unwrap();
    tui.present(&[], model().view()).unwrap();
    panic!("on purpose");
}

#[test]
fn a_panic_gives_the_terminal_back_and_is_then_reported() {
    let ended = run("panics::panic_while_drawing");
    assert!(!ended.status.success());
    assert!(ended.written.contains("Dune.epub"), "{ended:?}");
    assert!(ended.after_the_screen().contains("on purpose"), "{ended:?}");
}

#[test]
#[ignore = "run in a pseudo-terminal by a_panic_on_another_thread_waits_for_the_terminal"]
fn panic_on_another_thread() {
    let mut tui = Tui::new(Tty::default(), Palette::Colour, &Std);
    tui.setup().unwrap();
    std::thread::Builder::new()
        .name("elsewhere".to_owned())
        .spawn(|| panic!("on purpose"))
        .unwrap()
        .join()
        .unwrap_err();
    tui.present(&[], model().view()).unwrap();
    tui.teardown().unwrap();
}

#[test]
fn a_panic_on_another_thread_waits_for_the_terminal() {
    let ended = run("panics::panic_on_another_thread");
    assert!(ended.status.success(), "{ended:?}");
    let after = ended.after_the_screen();
    assert!(after.contains("thread 'elsewhere' panicked at"), "{after}");
    assert_eq!(after.matches("on purpose").count(), 1, "{after}");
    let (during, _) = ended.written.split_once(LEAVE).unwrap();
    assert!(during.contains("Dune.epub"), "{ended:?}");
    assert!(!during.contains("on purpose"), "{ended:?}");
}
