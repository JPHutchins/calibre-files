// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cell::RefCell;
use core::task::Poll;
use std::io;
use std::rc::Rc;

use calibre_files_core::BookFile;
use calibre_files_frontend::{Entry, Listing, PickAction, Place};
use futures_lite::{Stream, StreamExt, stream};
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyModifiers};
use ratatui::{Frame, Terminal};
use rstest::rstest;

use super::{Picked, action, is_late, pick};
use crate::send::run::Failed;
use crate::tui::Tui;
use crate::tui::keys::Struck;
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

fn typed(seen: Seen, script: &'static [(&'static str, Struck)]) -> impl Stream<Item = Struck> {
    let mut left = script.iter();
    stream::poll_fn(move |_| match left.as_slice() {
        [(text, struck), ..] if seen.0.borrow().contains(text) => {
            left.next();
            Poll::Ready(Some(*struck))
        }
        _ => Poll::Pending,
    })
    .or(
        stream::once_future(async_io::Timer::after(core::time::Duration::from_secs(20)))
            .map(move |_| panic!("the keys were never all struck, or did nothing")),
    )
}

struct Ran {
    picked: Result<Picked, Failed<io::Error>>,
    left: Vec<Step>,
    printed: Vec<String>,
}

fn run_on(
    draws_left: usize,
    refuses: Option<Step>,
    start: &str,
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
    let picked = pick(
        &mut tui,
        || typed(seen, script),
        Place::Folder(start.into()),
        read,
    );
    drop(tui);
    Ran {
        picked,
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

fn books(paths: &[&str]) -> Picked {
    Picked::Books(paths.iter().map(|&path| BookFile(path.into())).collect())
}

#[test]
fn the_chosen_books_leave_the_terminal_open_for_the_send() {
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
        ],
    );
    assert_eq!(
        ran.picked.unwrap(),
        books(&["/books/Emma.epub", "/books/Dune.epub"])
    );
    assert_eq!(ran.left, []);
}

#[rstest]
#[case::q(&[("Dune.epub", Q)])]
#[case::ctrl_c(&[("Dune.epub", Struck::Key(KeyCode::Char('c'), KeyModifiers::CONTROL))])]
#[case::esc_does_nothing(&[("Dune.epub", ESC), ("Dune.epub", Q)])]
fn quitting_closes_the_terminal_and_prints_nothing(
    #[case] script: &'static [(&'static str, Struck)],
) {
    let ran = run("/books", script);
    assert_eq!(ran.picked.unwrap(), Picked::Nothing);
    assert_eq!(ran.left, [Step::Keys, Step::AlternateScreen, Step::RawMode]);
    assert_eq!(ran.printed, Vec::<String>::new());
}

#[test]
fn keys_that_cant_be_read_any_more_are_a_failure() {
    let ran = run("/books", &[("Dune.epub", Struck::Gone)]);
    assert!(
        matches!(&ran.picked, Err(Failed::Showing(error)) if error.to_string().contains("keys"))
    );
    assert_eq!(ran.left.len(), Step::ALL.len());
}

#[test]
fn a_first_folder_that_never_answers_can_be_quit() {
    let ran = run("/books/Stuck", &[("Reading Stuck…", Q)]);
    assert_eq!(ran.picked.unwrap(), Picked::Nothing);
}

#[test]
fn a_first_folder_that_never_answers_can_be_left_upwards() {
    let ran = run(
        "/books/Stuck",
        &[
            ("Reading Stuck…", LEFT),
            ("Dune.epub", DOWN),
            ("send (1)", ENTER),
        ],
    );
    assert_eq!(ran.picked.unwrap(), books(&["/books/Dune.epub"]));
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
        ],
    );
    assert_eq!(ran.picked.unwrap(), books(&["/books/Dune.epub"]));
}

#[test]
fn an_answer_is_late_unless_its_folder_is_being_read() {
    use calibre_files_core::IoKind;
    use calibre_files_frontend::{PickInput, Picker};

    let place = |path: &str| Place::Folder(path.into());
    let picker = Picker::open(place("/books")).0;
    let late = |path| {
        is_late(
            &picker,
            &PickInput::Read {
                place: place(path),
                result: Err(IoKind::TimedOut),
            },
        )
    };
    assert!(!late("/books"));
    assert!(late("/books/Stuck"));
    assert!(!is_late(&picker, &PickInput::Action(PickAction::Up)));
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
        ],
    );
    assert_eq!(ran.picked.unwrap(), books(&["/books/Emma.epub"]));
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
        ],
    );
    assert_eq!(ran.picked.unwrap(), books(&["/books/Dune.epub"]));
}

#[test]
fn a_page_is_as_many_rows_as_are_shown() {
    let ran = run("/many", &[("100.epub", PAGE_DOWN), ("122.epub", ENTER)]);
    assert_eq!(ran.picked.unwrap(), books(&["/many/122.epub"]));
}

#[test]
fn a_screen_that_never_opened_failed_at_the_start() {
    let ran = run_on(usize::MAX, Some(Step::Keys), "/books", &[]);
    assert!(matches!(ran.picked, Err(Failed::Starting(_))));
    assert_eq!(ran.left, [Step::AlternateScreen, Step::RawMode]);
}

#[test]
fn a_screen_that_fails_later_is_closed() {
    let starting = run_on(0, None, "/books", &[]);
    assert!(matches!(starting.picked, Err(Failed::Starting(_))));
    assert_eq!(starting.left.len(), Step::ALL.len());
    let showing = run_on(1, None, "/books", &[("Reading", DOWN)]);
    assert!(matches!(showing.picked, Err(Failed::Showing(_))));
    assert_eq!(showing.left.len(), Step::ALL.len());
}

#[rstest]
#[case::up(KeyCode::Up, KeyModifiers::NONE, Some(PickAction::Back(1)))]
#[case::page_up(KeyCode::PageUp, KeyModifiers::NONE, Some(PickAction::Back(9)))]
#[case::home(KeyCode::Home, KeyModifiers::NONE, Some(PickAction::Back(usize::MAX)))]
#[case::end(
    KeyCode::End,
    KeyModifiers::NONE,
    Some(PickAction::Forward(usize::MAX))
)]
#[case::capital_q(KeyCode::Char('Q'), KeyModifiers::SHIFT, Some(PickAction::Quit))]
#[case::ctrl_q(KeyCode::Char('q'), KeyModifiers::CONTROL, None)]
#[case::c(KeyCode::Char('c'), KeyModifiers::NONE, None)]
#[case::esc(KeyCode::Esc, KeyModifiers::NONE, None)]
fn each_key_does_one_thing(
    #[case] code: KeyCode,
    #[case] modifiers: KeyModifiers,
    #[case] does: Option<PickAction>,
) {
    assert_eq!(action(code, modifiers, 9), does);
}
