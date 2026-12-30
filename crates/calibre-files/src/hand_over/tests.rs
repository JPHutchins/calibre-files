// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;
use std::fs::{self, File};
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::thread;
use std::time::SystemTime;

use calibre_files_core::BookFile;
use calibre_files_frontend::{HandOver, Offer, Untaken, Why};
use rstest::rstest;
use tempfile::TempDir;

use super::{Door, Meeting, OFFER, Opened, WINDOW, Waits, hand_over, opened};

/// So long that only what never comes is waited for in vain.
const QUICK: Waits = Waits {
    look: Duration::from_millis(5),
    window_looks: Duration::from_millis(5),
    quiet: Duration::from_millis(400),
    collection: Duration::from_secs(20),
    open_window: Duration::from_secs(20),
    new_window: Duration::from_secs(20),
    answer: Duration::from_secs(20),
    click_kept: Duration::from_mins(1),
    offer_kept: Duration::from_secs(40),
};

const IMPATIENT: Waits = Waits {
    open_window: Duration::from_millis(300),
    new_window: Duration::from_millis(300),
    answer: Duration::from_millis(300),
    ..QUICK
};

struct Desk {
    folder: TempDir,
    meeting: Meeting,
    /// What each new window was opened for.
    windows: Mutex<Vec<Result<Vec<String>, Untaken>>>,
}

fn names(books: &[BookFile]) -> Vec<String> {
    use calibre_files_frontend::file_name;

    books.iter().map(file_name).collect()
}

impl Desk {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        Self {
            meeting: Meeting::in_folder(folder.path().join("right-click")).unwrap(),
            folder,
            windows: Mutex::default(),
        }
    }

    fn book(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn clicks(&self, names: &[&str]) -> io::Result<()> {
        self.clicks_with(&QUICK, names)
    }

    fn clicks_with(&self, waits: &Waits, names: &[&str]) -> io::Result<()> {
        let files: Vec<PathBuf> = names.iter().map(|name| self.book(name)).collect();
        hand_over(&self.meeting, &files, waits, &|| {
            match opened(self.meeting.clone(), QUICK) {
                Opened::ToSend(books, _) => self
                    .windows
                    .lock()
                    .unwrap()
                    .push(Ok(super::tests::names(&books))),
                Opened::ToTell(untaken) => self.windows.lock().unwrap().push(Err(untaken)),
                Opened::ForNothing => panic!("nothing to open a window for"),
            }
            Ok(())
        })
    }

    fn opened(self) -> Vec<Result<Vec<String>, Untaken>> {
        self.windows.into_inner().unwrap()
    }

    fn told(self) -> (Why, Vec<String>) {
        match self.opened().pop() {
            Some(Err(untaken)) => (untaken.why, names(&untaken.books)),
            other => panic!("{other:?}"),
        }
    }

    fn aged(&self, name: &str, age: Duration) {
        File::options()
            .write(true)
            .open(self.meeting.path(name))
            .unwrap()
            .set_modified(SystemTime::now().checked_sub(age).unwrap())
            .unwrap();
    }

    fn left(&self) -> Vec<PathBuf> {
        self.meeting
            .files()
            .filter(|path| path.extension().unwrap() != "lock")
            .collect()
    }
}

fn offered(door: &Door) -> Vec<String> {
    use futures_lite::{FutureExt, StreamExt};

    let mut offers = core::pin::pin!(door.offers());
    let given_up = async {
        async_io::Timer::after(Duration::from_secs(10)).await;
        None
    };
    names(&async_io::block_on(offers.next().or(given_up)).expect("an offer"))
}

/// Answers each offer with the next of `answers`, and gives back the names in them.
fn answering(door: &Door, answers: &[HandOver]) -> Vec<Vec<String>> {
    answers
        .iter()
        .map(|answer| {
            let books = offered(door);
            door.answer(*answer);
            books
        })
        .collect()
}

#[test]
fn a_hundred_at_once_open_one_window_with_every_book_in_the_order_of_their_names() {
    let desk = Desk::new();
    let expected: Vec<String> = (1..=100)
        .map(|number| format!("Saga {number}.epub"))
        .collect();
    thread::scope(|scope| {
        for name in expected.iter().rev() {
            scope.spawn(|| desk.clicks(&[name]).unwrap());
        }
    });
    assert_eq!(desk.left(), Vec::<PathBuf>::new());
    assert_eq!(desk.opened(), [Ok(expected)]);
}

#[test]
fn a_collection_ends_in_time_although_files_keep_coming() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    let desk = Desk::new();
    let door = Door::open(desk.meeting.clone(), QUICK);
    let waits = Waits {
        quiet: Duration::from_secs(2),
        collection: Duration::from_millis(600),
        ..QUICK
    };
    let enough = AtomicBool::new(false);
    thread::scope(|scope| {
        let coming = scope.spawn(|| {
            for _ in (0..250).take_while(|_| !enough.load(Ordering::Relaxed)) {
                desk.meeting.click(&desk.book("Emma.epub")).unwrap();
                thread::sleep(Duration::from_millis(20));
            }
        });
        let begun = Instant::now();
        scope.spawn(|| desk.clicks_with(&waits, &["Dune.epub"]).unwrap());
        assert_eq!(offered(&door), ["Dune.epub", "Emma.epub"]);
        assert!(begun.elapsed() >= waits.collection);
        assert!(!coming.is_finished());
        enough.store(true, Ordering::Relaxed);
        desk.meeting.click(&desk.book("Walden.epub")).unwrap();
        door.answer(HandOver::Taken);
        let next = answering(&door, &[HandOver::Taken]);
        assert_eq!(next[0].last().unwrap(), "Walden.epub");
    });
}

#[test]
fn no_book_of_two_selections_within_a_second_disappears() {
    let desk = Desk::new();
    let door = Door::open(desk.meeting.clone(), QUICK);
    thread::scope(|scope| {
        for number in 0_u64..40 {
            let desk = &desk;
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(number.saturating_mul(20)));
                desk.clicks(&[&format!("{number}.epub")]).unwrap();
            });
        }
        let mut taken: Vec<String> = Vec::new();
        while taken.len() < 40 {
            taken.extend(offered(&door));
            door.answer(HandOver::Taken);
        }
        taken.sort_by_key(|name| name.trim_end_matches(".epub").parse::<u64>().unwrap());
        assert_eq!(
            taken,
            (0..40)
                .map(|number| format!("{number}.epub"))
                .collect::<Vec<_>>()
        );
    });
    drop(door);
    assert_eq!(desk.opened(), []);
}

#[test]
fn a_book_clicked_while_others_are_handed_over_comes_next() {
    let desk = Desk::new();
    let door = Door::open(desk.meeting.clone(), QUICK);
    thread::scope(|scope| {
        scope.spawn(|| desk.clicks(&["Dune.epub"]).unwrap());
        assert_eq!(offered(&door), ["Dune.epub"]);
        desk.clicks(&["Emma.epub"]).unwrap();
        door.answer(HandOver::Taken);
        assert_eq!(answering(&door, &[HandOver::Taken]), [["Emma.epub"]]);
    });
}

#[rstest]
#[case::taken(HandOver::Taken, None)]
#[case::refused(HandOver::Refused, Some(Why::Busy))]
fn an_open_window_is_asked_and_only_its_refusal_is_told(
    #[case] answer: HandOver,
    #[case] told: Option<Why>,
) {
    let desk = Desk::new();
    let door = Door::open(desk.meeting.clone(), QUICK);
    thread::scope(|scope| {
        scope.spawn(|| desk.clicks(&["Dune.epub"]).unwrap());
        assert_eq!(answering(&door, &[answer]), [["Dune.epub"]]);
    });
    drop(door);
    match told {
        None => assert_eq!(desk.opened(), []),
        Some(why) => assert_eq!(desk.told(), (why, vec!["Dune.epub".to_owned()])),
    }
}

#[test]
fn a_window_that_closes_refuses_what_it_was_offered() {
    let desk = Desk::new();
    let door = Door::open(desk.meeting.clone(), QUICK);
    thread::scope(|scope| {
        scope.spawn(|| desk.clicks(&["Dune.epub"]).unwrap());
        offered(&door);
        drop(door);
    });
    assert_eq!(desk.told().0, Why::Busy);
}

#[test]
fn a_window_that_doesnt_look_loses_the_offer() {
    let desk = Desk::new();
    let lock = desk.meeting.lock(WINDOW).unwrap().unwrap();
    desk.clicks_with(&IMPATIENT, &["Dune.epub"]).unwrap();
    assert_eq!(desk.meeting.take::<Offer>(OFFER, QUICK.offer_kept), None);
    drop(lock);
    assert_eq!(desk.told(), (Why::Silent, vec!["Dune.epub".to_owned()]));
}

#[test]
fn a_window_that_took_the_offer_and_says_nothing_is_told_of() {
    let desk = Desk::new();
    let lock = desk.meeting.lock(WINDOW).unwrap().unwrap();
    thread::scope(|scope| {
        scope.spawn(|| {
            super::within(Duration::from_secs(5), QUICK.look, || {
                desk.meeting.take::<Offer>(OFFER, QUICK.offer_kept)
            })
            .unwrap()
        });
        desk.clicks_with(&IMPATIENT, &["Dune.epub"]).unwrap();
    });
    drop(lock);
    assert_eq!(desk.told().0, Why::Unanswered);
}

#[test]
fn a_new_window_that_never_looks_loses_the_offer_and_is_told_of() {
    let desk = Desk::new();
    let opens = Mutex::new(0_u8);
    let file = desk.book("Dune.epub");
    hand_over(&desk.meeting, &[file], &IMPATIENT, &|| {
        let mut opens = opens.lock().unwrap();
        *opens = opens.checked_add(1).unwrap();
        if *opens == 2 {
            let Opened::ToTell(untaken) = opened(desk.meeting.clone(), QUICK) else {
                panic!("nothing to tell")
            };
            assert_eq!(untaken.why, Why::NotOpened);
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(*opens.lock().unwrap(), 2);
    assert_eq!(desk.left(), Vec::<PathBuf>::new());
}

#[test]
fn books_offered_to_a_window_that_closes_open_a_new_one() {
    let desk = Desk::new();
    let lock = desk.meeting.lock(WINDOW).unwrap();
    thread::scope(|scope| {
        scope.spawn(|| desk.clicks(&["Dune.epub"]).unwrap());
        super::within(Duration::from_secs(10), QUICK.look, || {
            desk.meeting.path(OFFER).exists().then_some(())
        })
        .unwrap();
        drop(lock);
    });
    assert_eq!(desk.opened(), [Ok(vec!["Dune.epub".to_owned()])]);
}

#[test]
fn a_message_that_no_window_showed_is_an_error_and_isnt_shown_instead_of_the_next_books() {
    let desk = Desk::new();
    let failed = hand_over(
        &desk.meeting,
        &[desk.book("setup.exe")],
        &IMPATIENT,
        &|| Ok(()),
    );
    assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::TimedOut);
    desk.clicks(&["Dune.epub"]).unwrap();
    assert_eq!(desk.opened(), [Ok(vec!["Dune.epub".to_owned()])]);
}

#[test]
fn a_book_clicked_while_no_window_could_open_is_still_handed_over() {
    let desk = Desk::new();
    let opens = Mutex::new(0_u8);
    let failed = hand_over(&desk.meeting, &[desk.book("Dune.epub")], &QUICK, &|| {
        let mut opens = opens.lock().unwrap();
        *opens = opens.checked_add(1).unwrap();
        if *opens == 1 {
            desk.meeting.click(&desk.book("Emma.epub"))?;
            Err(io::Error::from(io::ErrorKind::NotFound))
        } else {
            assert!(matches!(
                opened(desk.meeting.clone(), QUICK),
                Opened::ToSend(books, _) if names(&books) == ["Emma.epub"]
            ));
            Ok(())
        }
    });
    assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(*opens.lock().unwrap(), 2);
}

#[test]
fn a_lock_that_cant_be_taken_at_all_is_an_error() {
    let desk = Desk::new();
    fs::create_dir(desk.meeting.path(super::COLLECTING)).unwrap();
    desk.clicks(&["Dune.epub"]).unwrap_err();
}

#[test]
fn an_offer_that_ended_in_an_error_isnt_left_for_a_window() {
    let desk = Desk::new();
    fs::create_dir(desk.meeting.path(WINDOW)).unwrap();
    desk.clicks(&["Dune.epub"]).unwrap_err();
    assert!(!desk.meeting.path(OFFER).exists());
}

#[test]
fn files_that_arent_books_are_told_also_when_the_books_couldnt_be() {
    let desk = Desk::new();
    let messages = Mutex::new(Vec::new());
    let files = [desk.book("Dune.epub"), desk.book("setup.exe")];
    let _open = desk.meeting.lock(WINDOW).unwrap().unwrap();
    let failed = hand_over(&desk.meeting, &files, &IMPATIENT, &|| {
        let untaken: Untaken = super::read(&desk.meeting.path(super::UNTAKEN)).unwrap();
        messages.lock().unwrap().push(untaken.why);
        Ok(())
    });
    assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::TimedOut);
    assert_eq!(messages.into_inner().unwrap(), [Why::Silent, Why::NotABook]);
}

#[test]
fn nothing_is_too_old_while_it_is_still_waited_for() {
    let offered = |waits: Waits| waits.open_window.checked_add(waits.new_window).unwrap();
    assert!(QUICK.offer_kept >= offered(QUICK));
    let waits = Waits::default();
    assert!(waits.offer_kept >= offered(waits));
    let told_twice = waits.new_window.checked_mul(2).unwrap();
    let handed = [waits.collection, offered(waits), waits.answer, told_twice];
    assert!(waits.click_kept > handed.iter().sum());
}

#[test]
fn without_a_terminal_nothing_is_left_behind() {
    let desk = Desk::new();
    let failed = hand_over(&desk.meeting, &[desk.book("Dune.epub")], &QUICK, &|| {
        Err(io::Error::from(io::ErrorKind::NotFound))
    });
    assert_eq!(failed.unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(desk.left(), Vec::<PathBuf>::new());
}

#[test]
fn a_file_that_isnt_a_book_is_told_of_and_the_books_are_sent() {
    let desk = Desk::new();
    desk.clicks(&["Dune.epub", "setup.exe"]).unwrap();
    let opened = desk.opened();
    assert_eq!(opened[0], Ok(vec!["Dune.epub".to_owned()]));
    assert!(matches!(
        &opened[1],
        Err(Untaken { why: Why::NotABook, books }) if names(books) == ["setup.exe"]
    ));
}

#[test]
fn what_a_killed_program_left_is_sent_for_a_minute_and_then_deleted() {
    let desk = Desk::new();
    for (name, age) in [
        ("click-old.json", 61),
        ("click-new.json", 50),
        ("1.tmp", 61),
        ("answer.json", 61),
    ] {
        let book = desk.book(&name.replace(".json", ".epub"));
        fs::write(
            desk.meeting.path(name),
            serde_json::to_vec(&calibre_files_frontend::Click {
                book: BookFile(book.to_str().unwrap().into()),
            })
            .unwrap(),
        )
        .unwrap();
        desk.aged(name, Duration::from_secs(age));
    }
    desk.clicks(&["Dune.epub"]).unwrap();
    assert_eq!(desk.left(), Vec::<PathBuf>::new());
    assert_eq!(
        desk.opened(),
        [Ok(vec![
            "click-new.epub".to_owned(),
            "Dune.epub".to_owned()
        ])]
    );
}

#[test]
fn an_offer_whose_program_was_killed_is_soon_not_taken_any_more() {
    let desk = Desk::new();
    let offer = Offer {
        id: 1,
        books: Box::new([BookFile(desk.book("Dune.epub").to_str().unwrap().into())]),
    };
    for (age, taken) in [(14, true), (16, false)] {
        desk.meeting.write(OFFER, &offer).unwrap();
        desk.aged(OFFER, Duration::from_secs(age));
        assert_eq!(
            matches!(
                opened(desk.meeting.clone(), Waits::default()),
                Opened::ToSend(..)
            ),
            taken
        );
    }
}

#[test]
fn whoever_sees_a_file_sees_all_of_it() {
    let desk = Desk::new();
    let offer = Offer {
        id: 1,
        books: vec![BookFile(desk.book(&"x".repeat(4_000)).to_str().unwrap().into()); 1_000].into(),
    };
    let whole = serde_json::to_vec(&offer).unwrap().len();
    thread::scope(|scope| {
        let writing = scope.spawn(|| {
            for _ in 0..20 {
                desk.meeting.write(OFFER, &offer).unwrap();
            }
        });
        while !writing.is_finished() {
            if let Ok(seen) = fs::read(desk.meeting.path(OFFER)) {
                assert_eq!(seen.len(), whole);
            }
        }
    });
}

#[test]
fn what_isnt_whole_or_not_ours_is_passed_over() {
    let desk = Desk::new();
    for (name, bytes) in [
        ("click-half.json", &br#"{"book":"/b/Du"#[..]),
        ("click-more.json", br#"{"book":"/b/Emma.epub","run":"x"}"#),
        ("click-later.tmp", br#"{"book":"/b/Emma.epub"}"#),
        ("notes.json", br#"{"book":"/b/Emma.epub"}"#),
    ] {
        fs::write(desk.meeting.path(name), bytes).unwrap();
    }
    desk.clicks(&["Dune.epub"]).unwrap();
    assert_eq!(desk.opened(), [Ok(vec!["Dune.epub".to_owned()])]);
}

#[rstest]
#[case::by_their_count(1_001, 1, &[1_000, 1])]
#[case::by_their_bytes(90, 100_000, &[83, 7])]
fn more_than_one_offer_takes_are_offered_in_turn(
    #[case] files: usize,
    #[case] length: usize,
    #[case] offers: &[usize],
) {
    let desk = Desk::new();
    let door = Door::open(desk.meeting.clone(), QUICK);
    let padding = "x".repeat(length);
    let files: Vec<PathBuf> = (0..files)
        .map(|number| desk.book(&format!("{number}-{padding}.epub")))
        .collect();
    thread::scope(|scope| {
        scope.spawn(|| {
            hand_over(&desk.meeting, &files, &QUICK, &|| {
                panic!("a window is open")
            })
            .unwrap();
        });
        let answers = vec![HandOver::Taken; offers.len()];
        let taken: Vec<usize> = answering(&door, &answers).iter().map(Vec::len).collect();
        assert_eq!(taken, offers);
    });
}

#[test]
fn of_two_windows_the_second_takes_books_once_the_first_is_closed() {
    let desk = Desk::new();
    let [first, second] = [(); 2].map(|()| Door::open(desk.meeting.clone(), QUICK));
    thread::scope(|scope| {
        scope.spawn(|| desk.clicks(&["Dune.epub"]).unwrap());
        answering(&first, &[HandOver::Taken]);
    });
    drop(first);
    thread::scope(|scope| {
        scope.spawn(|| desk.clicks(&["Emma.epub"]).unwrap());
        answering(&second, &[HandOver::Taken]);
    });
    drop(second);
    assert_eq!(desk.opened(), []);
}

#[cfg(unix)]
#[test]
fn nobody_else_can_open_the_folder() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let folder = tempfile::tempdir().unwrap();
    let there = folder.path().join("right-click");
    fs::create_dir(&there).unwrap();
    fs::set_permissions(&there, fs::Permissions::from_mode(0o777)).unwrap();
    let meeting = Meeting::in_folder(there).unwrap();
    assert_eq!(fs::metadata(&meeting.folder).unwrap().mode() & 0o777, 0o700);
    let new = Meeting::in_folder(folder.path().join("a/b")).unwrap();
    assert_eq!(fs::metadata(&new.folder).unwrap().mode() & 0o777, 0o700);
}
