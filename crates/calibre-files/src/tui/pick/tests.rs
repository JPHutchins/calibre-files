// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cell::{Cell, RefCell};
use core::time::Duration;
use std::io;
use std::rc::Rc;
use std::sync::mpsc;

use calibre_files_core::{
    Admission, AfterSend, BookFile, Core, Discovery, Milliseconds, Replace, SendOptions,
    SourcePolicy,
};
use calibre_files_frontend::{Answer, Entry, Listing, Model, Place};
use futures_lite::{Stream, StreamExt, stream};
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::{Frame, Terminal};
use rstest::rstest;

use crate::exit::Exit;
use crate::send::confirm::{Asker, Press};
use crate::send::run::{Failed, run_from};
use crate::tui::Tui;
use crate::tui::keys::{Struck, pressed};
use crate::tui::screen::Palette;
use crate::tui::terminal::{Device, Step};
use crate::tui::tests::Recording;

const TICK: Struck = Struck::Key(KeyCode::Char(' '), KeyModifiers::NONE);
const ENTER: Struck = Struck::Key(KeyCode::Enter, KeyModifiers::NONE);
const RIGHT: Struck = Struck::Key(KeyCode::Right, KeyModifiers::NONE);
const LEFT: Struck = Struck::Key(KeyCode::Left, KeyModifiers::NONE);
const DOWN: Struck = Struck::Key(KeyCode::Down, KeyModifiers::NONE);
const PAGE_DOWN: Struck = Struck::Key(KeyCode::PageDown, KeyModifiers::NONE);
const ESC: Struck = Struck::Key(KeyCode::Esc, KeyModifiers::NONE);
const Q: Struck = Struck::Key(KeyCode::Char('q'), KeyModifiers::NONE);

#[derive(Clone, Default)]
struct Seen(Rc<RefCell<String>>);

struct Watched {
    screen: Terminal<TestBackend>,
    seen: Seen,
    draws_left: usize,
    refuses: Option<Step>,
    left: Rc<RefCell<Vec<Step>>>,
}

impl Device for Watched {
    fn enter(&mut self, step: Step) -> io::Result<()> {
        if self.refuses == Some(step) {
            Err(io::Error::other("refused"))
        } else {
            Ok(())
        }
    }

    fn leave(&mut self, step: Step) -> io::Result<()> {
        self.left.borrow_mut().push(step);
        Ok(())
    }

    fn ring(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn draw(&mut self, paint: impl FnOnce(&mut Frame<'_>)) -> io::Result<()> {
        self.draws_left = self
            .draws_left
            .checked_sub(1)
            .ok_or_else(|| io::Error::other("gone"))?;
        self.screen.draw(paint).unwrap();
        self.seen.0.replace(
            self.screen
                .backend()
                .buffer()
                .content
                .iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect(),
        );
        Ok(())
    }
}

struct Typing {
    seen: Seen,
    script: &'static [(&'static str, Struck)],
    room: Rc<Cell<usize>>,
}

impl Asker for Typing {
    fn answer(&self) -> impl Future<Output = Answer> {
        core::future::pending()
    }

    fn presses(&self) -> impl Stream<Item = Press> {
        stream::iter(self.script)
            .then(async |(text, struck)| {
                while !self.seen.0.borrow().contains(text) {
                    async_io::Timer::after(Duration::from_millis(5)).await;
                }
                *struck
            })
            .filter_map(|struck| pressed(struck, self.room.get()))
            .chain(stream::pending())
    }
}

struct Ran {
    ended: Result<Option<Exit>, Failed<io::Error>>,
    left: Vec<Step>,
    printed: Vec<String>,
}

fn run_on(
    draws_left: usize,
    refuses: Option<Step>,
    start: &str,
    script: &'static [(&'static str, Struck)],
) -> Ran {
    let start = Place::Folder(start.into());
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || drop(sender.send(run_here(draws_left, refuses, start, script))));
    receiver
        .recv_timeout(Duration::from_secs(20))
        .expect("the keys were never all struck, or did nothing")
}

fn run_here(
    draws_left: usize,
    refuses: Option<Step>,
    start: Place,
    script: &'static [(&'static str, Struck)],
) -> Ran {
    let printed = Recording::default();
    let seen = Seen::default();
    let left = Rc::default();
    let mut tui = Tui::new(
        Watched {
            screen: Terminal::new(TestBackend::new(80, 24)).unwrap(),
            seen: seen.clone(),
            draws_left,
            refuses,
            left: Rc::clone(&left),
        },
        Palette::Colour,
        &printed,
    );
    let ended = run_from(
        &Core::new(),
        Model::choosing(start),
        SendOptions {
            port: 0,
            connect_timeout: Milliseconds(10_000),
            admission: Admission::Open,
            sources: SourcePolicy::default(),
            discovery: Discovery::Off,
            replace: Replace::Always,
            after: AfterSend::GoOn,
        },
        read,
        &Typing {
            seen,
            script,
            room: Rc::clone(&tui.room),
        },
        &mut tui,
        Duration::from_secs(30),
    );
    drop(tui);
    Ran {
        ended,
        left: left.take(),
        printed: printed.0.into_inner(),
    }
}

fn run(start: &str, script: &'static [(&'static str, Struck)]) -> Ran {
    run_on(usize::MAX, None, start, script)
}

fn read(place: &Place) -> io::Result<Listing> {
    let folder = |path: &str| Entry::Folder(path.into());
    let book = |path: &str| Entry::Book {
        file: BookFile(path.into()),
        bytes: 1,
        modified: None,
    };
    let entries: Box<[Entry]> = match place {
        Place::Folder(path) => match &**path {
            "/books" => Box::new([
                folder("/books/Stuck"),
                folder("/books/Locked"),
                book("/books/Dune.epub"),
                book("/books/Emma.epub"),
            ]),
            "/books/Stuck" => loop {
                std::thread::park();
            },
            "/many" => (100..200)
                .map(|number| book(&format!("/many/{number}.epub")))
                .collect(),
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        },
        Place::Drives => Box::new([]),
    };
    Ok(Listing {
        entries,
        left_out: 0,
        days: None,
    })
}

/// None of the books in these folders exists, so the check of the chosen ones names each.
fn chosen(ran: &Ran, paths: &[&str]) {
    assert_eq!(ran.ended.as_ref().unwrap(), &Some(Exit::Usage));
    assert_eq!(
        ran.printed
            .iter()
            .filter_map(|line| line.strip_prefix("stderr: ")?.strip_suffix(": not found"))
            .collect::<Vec<_>>(),
        paths
    );
}

#[test]
fn the_books_are_checked_in_the_order_they_were_ticked() {
    let ran = run(
        "/books",
        &[
            ("Dune.epub", DOWN),
            ("Dune.epub", DOWN),
            ("send (1)", DOWN),
            ("send (1)", TICK),
            ("[x] Emma", LEFT),
            ("[x] Emma", Struck::Key(KeyCode::Up, KeyModifiers::NONE)),
            ("[x] Emma", TICK),
            ("send (2)", ENTER),
            ("not found", Q),
        ],
    );
    chosen(&ran, &["/books/Emma.epub", "/books/Dune.epub"]);
}

#[rstest]
#[case::q(&[("Dune.epub", Q)])]
#[case::ctrl_c(&[("Dune.epub", Struck::Key(KeyCode::Char('c'), KeyModifiers::CONTROL))])]
#[case::esc_does_nothing(&[("Dune.epub", ESC), ("Dune.epub", Q)])]
fn quitting_closes_the_terminal_and_prints_nothing(
    #[case] script: &'static [(&'static str, Struck)],
) {
    let ran = run("/books", script);
    assert_eq!(ran.ended.unwrap(), Some(Exit::Stopped));
    assert_eq!(ran.left, [Step::Keys, Step::AlternateScreen, Step::RawMode]);
    assert_eq!(ran.printed, Vec::<String>::new());
}

#[test]
fn keys_that_cant_be_read_any_more_are_a_failure() {
    let ran = run("/books", &[("Dune.epub", Struck::Gone)]);
    assert_eq!(ran.ended.unwrap(), None);
    assert_eq!(ran.left.len(), Step::ALL.len());
}

#[test]
fn a_first_folder_that_never_answers_can_be_quit() {
    let ran = run("/books/Stuck", &[("Reading Stuck…", Q)]);
    assert_eq!(ran.ended.unwrap(), Some(Exit::Stopped));
}

#[test]
fn a_first_folder_that_never_answers_can_be_left_upwards() {
    let ran = run(
        "/books/Stuck",
        &[
            ("Reading Stuck…", LEFT),
            ("Dune.epub", DOWN),
            ("send (1)", ENTER),
            ("not found", Q),
        ],
    );
    chosen(&ran, &["/books/Dune.epub"]);
}

#[test]
fn a_folder_that_never_answers_can_be_left_upwards_when_up_led_there() {
    let ran = run(
        "/books/Stuck/Deep",
        &[
            ("Can't be read (PermissionDenied): Deep", LEFT),
            ("Reading Stuck…", LEFT),
            ("Dune.epub", DOWN),
            ("send (1)", ENTER),
            ("not found", Q),
        ],
    );
    chosen(&ran, &["/books/Dune.epub"]);
}

#[test]
fn books_ticked_before_a_folder_that_never_answers_still_send() {
    let ran = run(
        "/books",
        &[
            ("Dune.epub", Struck::Key(KeyCode::End, KeyModifiers::NONE)),
            ("send (1)", TICK),
            ("[x] Emma", Struck::Key(KeyCode::Home, KeyModifiers::NONE)),
            ("Enter open", DOWN),
            ("Enter open", RIGHT),
            ("Reading Stuck…", DOWN),
            ("send (1)", ENTER),
            ("not found", Q),
        ],
    );
    chosen(&ran, &["/books/Emma.epub"]);
}

#[test]
fn a_folder_that_cant_be_read_says_why_and_stays_put() {
    let ran = run(
        "/books",
        &[
            ("Dune.epub", RIGHT),
            ("Can't be read (PermissionDenied): Locked", DOWN),
            ("Enter open", DOWN),
            ("send (1)", ENTER),
            ("not found", Q),
        ],
    );
    chosen(&ran, &["/books/Dune.epub"]);
}

#[test]
fn a_page_is_as_many_rows_as_are_shown() {
    let ran = run(
        "/many",
        &[
            ("100.epub", PAGE_DOWN),
            ("121.epub", ENTER),
            ("not found", Q),
        ],
    );
    chosen(&ran, &["/many/121.epub"]);
}

#[test]
fn a_screen_that_never_opened_failed_at_the_start() {
    let ran = run_on(usize::MAX, Some(Step::Keys), "/books", &[]);
    assert!(matches!(ran.ended, Err(Failed::Starting(_))));
    assert_eq!(ran.left, [Step::AlternateScreen, Step::RawMode]);
}

#[test]
fn a_screen_that_fails_later_is_closed() {
    let starting = run_on(0, None, "/books", &[]);
    assert!(matches!(starting.ended, Err(Failed::Starting(_))));
    assert_eq!(starting.left.len(), Step::ALL.len());
    let showing = run_on(1, None, "/books", &[("Reading", DOWN)]);
    assert!(matches!(showing.ended, Err(Failed::Showing(_))));
    assert_eq!(showing.left.len(), Step::ALL.len());
}
