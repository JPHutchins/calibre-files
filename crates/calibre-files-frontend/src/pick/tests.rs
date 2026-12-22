// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{BookFile, IoKind};

use super::{
    Entry, Listing, Modified, PickAction, PickInput, PickOutput, PickStatus, Picker, Picking, Place,
};

fn place(path: &str) -> Place {
    Place::Folder(path.into())
}

fn folder(path: &str) -> Entry {
    Entry::Folder(path.into())
}

fn file(path: &str) -> BookFile {
    BookFile(path.into())
}

fn book(path: &str, at: Option<i64>) -> Entry {
    Entry::Book {
        file: file(path),
        bytes: 1,
        modified: at.map(|at| Modified { at, date: None }),
    }
}

fn listing(entries: &[Entry]) -> Listing {
    Listing {
        entries: entries.into(),
        left_out: 0,
        days: None,
    }
}

fn answer(place: Place, result: Result<Listing, IoKind>) -> PickInput {
    PickInput::Read { place, result }
}

fn after(picker: Picker, inputs: impl IntoIterator<Item = PickInput>) -> Picker {
    inputs
        .into_iter()
        .fold(picker, |picker, input| picker.step(input).0)
}

fn acted(picker: Picker, actions: &[PickAction]) -> Picker {
    after(picker, actions.iter().copied().map(PickInput::Action))
}

fn output(picker: &Picker, action: PickAction) -> Option<PickOutput> {
    picker.clone().step(PickInput::Action(action)).1
}

/// `Novels`, `Poems`, then `new`, `middle` and `old`.
fn in_books() -> Picker {
    after(
        Picker::open(place("/books")).0,
        [answer(
            place("/books"),
            Ok(listing(&[
                book("/books/old.epub", Some(1)),
                folder("/books/Poems"),
                book("/books/new.epub", Some(3)),
                folder("/books/Novels"),
                book("/books/middle.epub", Some(2)),
            ])),
        )],
    )
}

const TO_NEW: PickAction = PickAction::Forward(2);

#[test]
fn folders_come_by_name_and_then_the_books_from_the_newest() {
    let picker = after(
        Picker::open(place("/")).0,
        [answer(
            place("/"),
            Ok(listing(&[
                book("/undated.epub", None),
                book("/b.epub", Some(5)),
                book("/before 1970.epub", Some(-5)),
                folder("/b"),
                book("/A.epub", Some(5)),
                folder("/C"),
                book("/z.epub", Some(9)),
                folder("/a"),
            ])),
        )],
    );
    assert_eq!(
        *picker.view().rows,
        [
            folder("/a"),
            folder("/b"),
            folder("/C"),
            book("/z.epub", Some(9)),
            book("/A.epub", Some(5)),
            book("/b.epub", Some(5)),
            book("/before 1970.epub", Some(-5)),
            book("/undated.epub", None),
        ]
    );
    assert_eq!(picker.view().highlighted, 0);
}

#[test]
fn the_highlight_stops_at_both_ends() {
    let rows = [
        (&[PickAction::Back(1)][..], 0),
        (&[PickAction::Forward(1)], 1),
        (&[PickAction::Forward(3)], 3),
        (&[PickAction::Forward(5)], 4),
        (&[PickAction::Forward(usize::MAX)], 4),
        (&[PickAction::Forward(3), PickAction::Back(2)], 1),
        (&[PickAction::Forward(3), PickAction::Back(usize::MAX)], 0),
    ];
    for (actions, row) in rows {
        assert_eq!(
            acted(in_books(), actions).view().highlighted,
            row,
            "{actions:?}"
        );
    }
    let empty = Picker::open(place("/")).0;
    assert_eq!(
        acted(empty, &[PickAction::Forward(1)]).view().highlighted,
        0
    );
}

#[test]
fn ticks_stay_in_order_across_folders_and_a_second_one_takes_the_book_out() {
    let ticked = acted(
        in_books(),
        &[
            PickAction::Forward(4),
            PickAction::Tick,
            PickAction::Back(2),
            PickAction::Tick,
            PickAction::Back(usize::MAX),
            PickAction::Tick,
            PickAction::Open,
        ],
    );
    let in_novels = after(
        ticked,
        [
            answer(
                place("/books/Novels"),
                Ok(listing(&[book("/books/Novels/a.epub", None)])),
            ),
            PickInput::Action(PickAction::Tick),
        ],
    );
    let all = ["/books/old.epub", "/books/new.epub", "/books/Novels/a.epub"].map(file);
    assert_eq!(*in_novels.view().ticked, all);
    assert_eq!(
        output(&in_novels, PickAction::Enter),
        Some(PickOutput::Chosen(all.into()))
    );
    let untick = after(
        acted(in_novels, &[PickAction::Up]),
        [
            answer(
                place("/books"),
                Ok(listing(&[book("/books/old.epub", None)])),
            ),
            PickInput::Action(PickAction::Tick),
        ],
    );
    assert_eq!(
        *untick.view().ticked,
        ["/books/new.epub", "/books/Novels/a.epub"].map(file)
    );
}

#[test]
fn enter_opens_a_folder_and_otherwise_sends() {
    let ticked = || acted(in_books(), &[TO_NEW, PickAction::Tick]);
    let empty = |picker| {
        after(
            acted(picker, &[PickAction::Back(usize::MAX), PickAction::Open]),
            [answer(place("/books/Novels"), Ok(listing(&[])))],
        )
    };
    let novels = Some(PickOutput::Read(place("/books/Novels")));
    let chosen = |path| Some(PickOutput::Chosen([file(path)].into()));
    let cases = [
        ("a folder", in_books(), novels.clone()),
        (
            "a folder beside ticks",
            acted(ticked(), &[PickAction::Back(2)]),
            novels,
        ),
        (
            "a book",
            acted(in_books(), &[TO_NEW]),
            chosen("/books/new.epub"),
        ),
        (
            "a book beside a tick",
            acted(ticked(), &[PickAction::Forward(1)]),
            chosen("/books/new.epub"),
        ),
        ("nothing", empty(in_books()), None),
        (
            "nothing beside a tick",
            empty(ticked()),
            chosen("/books/new.epub"),
        ),
    ];
    for (on, picker, enters) in cases {
        assert_eq!(output(&picker, PickAction::Enter), enters, "on {on}");
    }
}

#[test]
fn open_does_nothing_on_a_book_nor_tick_on_a_folder() {
    let on_a_book = acted(in_books(), &[TO_NEW]);
    assert_eq!(output(&on_a_book, PickAction::Open), None);
    assert!(
        acted(in_books(), &[PickAction::Tick])
            .view()
            .ticked
            .is_empty()
    );
}

#[test]
fn every_key_works_on_the_shown_rows_whatever_was_opened_since() {
    let opened = || acted(in_books(), &[PickAction::Open]);
    let unreadable = after(
        opened(),
        [answer(
            place("/books/Novels"),
            Err(IoKind::PermissionDenied),
        )],
    );
    for picker in [opened(), unreadable] {
        for row in [1, 2] {
            let to_row = PickAction::Forward(row);
            let (there, ready) = (
                acted(picker.clone(), &[to_row]),
                acted(in_books(), &[to_row]),
            );
            for action in [
                PickAction::Back(1),
                PickAction::Forward(1),
                PickAction::Tick,
                PickAction::Open,
                PickAction::Up,
                PickAction::Enter,
                PickAction::Quit,
            ] {
                let status = PickStatus::Ready;
                let (after, output) = there.clone().step(PickInput::Action(action));
                let (expected, expected_output) = ready.clone().step(PickInput::Action(action));
                assert_eq!(output, expected_output, "{action:?} on {row}");
                assert_eq!(
                    Picking {
                        status: status.clone(),
                        ..after.view
                    },
                    Picking {
                        status,
                        ..expected.view
                    },
                    "{action:?} on {row}"
                );
            }
        }
    }
}

#[test]
fn only_the_folder_opened_last_is_awaited_and_only_once() {
    let novels = place("/books/Novels");
    let opened = acted(in_books(), &[PickAction::Open]);
    assert_eq!(output(&opened, PickAction::Open), None);
    assert_eq!(output(&opened, PickAction::Enter), None);
    let poems = acted(opened, &[PickAction::Forward(1), PickAction::Open]);
    let late = answer(novels.clone(), Ok(listing(&[])));
    assert_eq!(poems.clone().step(late), (poems.clone(), None));
    let failed_late = answer(novels, Err(IoKind::TimedOut));
    assert_eq!(poems.clone().step(failed_late), (poems.clone(), None));
    let arrived = after(poems, [answer(place("/books/Poems"), Ok(listing(&[])))]);
    assert_eq!(arrived.view().place, place("/books/Poems"));
    assert_eq!(arrived.view().status, PickStatus::Ready);
}

#[test]
fn a_folder_that_cant_be_read_leaves_everything_as_it_was_and_can_be_tried_again() {
    let before = acted(in_books(), &[TO_NEW, PickAction::Tick, PickAction::Back(1)]);
    let after = after(
        acted(before.clone(), &[PickAction::Open]),
        [answer(place("/books/Poems"), Err(IoKind::PermissionDenied))],
    );
    assert_eq!(
        *after.view(),
        Picking {
            status: PickStatus::Unreadable {
                place: place("/books/Poems"),
                kind: IoKind::PermissionDenied,
            },
            ..before.view
        }
    );
    assert_eq!(
        output(&after, PickAction::Open),
        Some(PickOutput::Read(place("/books/Poems")))
    );
}

#[test]
fn going_up_highlights_the_folder_that_was_left() {
    let in_poems = after(
        acted(in_books(), &[PickAction::Forward(1), PickAction::Open]),
        [answer(
            place("/books/Poems"),
            Ok(listing(&[
                folder("/books/Poems/Old"),
                folder("/books/Poems/New"),
            ])),
        )],
    );
    assert_eq!(in_poems.view().highlighted, 0);
    let (up, output) = in_poems.step(PickInput::Action(PickAction::Up));
    assert_eq!(output, Some(PickOutput::Read(place("/books"))));
    let back = after(
        up,
        [answer(
            place("/books"),
            Ok(listing(&[folder("/books/Poems"), folder("/books/Novels")])),
        )],
    );
    assert_eq!(back.view().current(), Some(&folder("/books/Poems")));
}

#[cfg(windows)]
#[test]
fn up_from_a_drive_leads_to_the_drives_and_from_there_nowhere() {
    let c = "C:\\";
    let (up, output) = Picker::open(place(c))
        .0
        .step(PickInput::Action(PickAction::Up));
    assert_eq!(output, Some(PickOutput::Read(Place::Drives)));
    let drives = after(
        up,
        [answer(
            Place::Drives,
            Ok(listing(&[folder("A:\\"), folder(c)])),
        )],
    );
    assert_eq!(drives.view().place, Place::Drives);
    assert_eq!(drives.view().current(), Some(&folder(c)));
    assert_eq!(self::output(&drives, PickAction::Up), None);
}

#[test]
fn the_first_folder_can_be_quit_before_it_answers() {
    let (picker, first) = Picker::open(place("/dead"));
    assert_eq!(first, PickOutput::Read(place("/dead")));
    assert_eq!(output(&picker, PickAction::Quit), Some(PickOutput::Quit));
}

fn read_of(path: &str) -> PickOutput {
    PickOutput::Read(place(path))
}

fn up_from_the_root() -> Option<PickOutput> {
    cfg!(windows).then_some(PickOutput::Read(Place::Drives))
}

fn failed(path: &str) -> PickInput {
    answer(place(path), Err(IoKind::PermissionDenied))
}

fn in_a_b_c() -> Picker {
    after(
        Picker::open(place("/a/b/c")).0,
        [answer(place("/a/b/c"), Ok(listing(&[folder("/a/b/c/d")])))],
    )
}

#[test]
fn up_leads_out_of_folders_that_never_answer_with_a_list_or_without() {
    for picker in [in_a_b_c(), Picker::open(place("/a/b/c")).0] {
        let (first, output) = picker.step(PickInput::Action(PickAction::Up));
        assert_eq!(output, Some(read_of("/a/b")));
        let (second, output) = first.step(PickInput::Action(PickAction::Up));
        assert_eq!(output, Some(read_of("/a")));
        let (third, output) = second.step(PickInput::Action(PickAction::Up));
        assert_eq!(output, Some(read_of("/")));
        assert_eq!(self::output(&third, PickAction::Up), up_from_the_root());
        let top = after(third, [answer(place("/"), Ok(listing(&[folder("/a")])))]);
        assert_eq!(top.view().place, place("/"));
        assert_eq!(top.view().status, PickStatus::Ready);
    }
}

#[test]
fn up_twice_at_once_goes_up_two_folders_whatever_the_first_one_answers() {
    for late in [Ok(listing(&[folder("/a/b/c")])), Err(IoKind::TimedOut)] {
        let up_two = after(
            acted(in_a_b_c(), &[PickAction::Up, PickAction::Up]),
            [
                answer(place("/a/b"), late),
                answer(
                    place("/a"),
                    Ok(listing(&[folder("/a/a"), folder("/a/b"), folder("/a/c")])),
                ),
            ],
        );
        assert_eq!(up_two.view().place, place("/a"));
        assert_eq!(up_two.view().current(), Some(&folder("/a/b")));
    }
}

#[test]
fn up_goes_on_past_two_folders_that_cant_be_read() {
    let past_both = after(
        in_a_b_c(),
        [
            PickInput::Action(PickAction::Up),
            failed("/a/b"),
            PickInput::Action(PickAction::Up),
            failed("/a"),
        ],
    );
    let (up, output) = past_both.step(PickInput::Action(PickAction::Up));
    assert_eq!(output, Some(read_of("/")));
    let read = after(
        up.clone(),
        [answer(
            place("/"),
            Ok(listing(&[folder("/a"), folder("/B"), folder("/A")])),
        )],
    );
    assert_eq!(read.view().current(), Some(&folder("/a")));
    let top = after(up, [failed("/")]);
    assert_eq!(top.view().place, place("/a/b/c"));
    assert_eq!(
        self::output(&top, PickAction::Up),
        up_from_the_root().or_else(|| Some(read_of("/")))
    );
}

#[test]
fn up_leaves_the_shown_list_when_open_or_enter_led_elsewhere() {
    let above_failed = after(
        in_a_b_c(),
        [PickInput::Action(PickAction::Up), failed("/a/b")],
    );
    for action in [PickAction::Open, PickAction::Enter] {
        let reading = acted(above_failed.clone(), &[action]);
        let unreadable = after(reading.clone(), [failed("/a/b/c/d")]);
        for picker in [reading, unreadable] {
            assert_eq!(
                output(&picker, PickAction::Up),
                Some(read_of("/a/b")),
                "{action:?}"
            );
        }
    }
}

#[test]
fn an_empty_list_says_how_many_entries_cant_be_read() {
    let said = |left_out| {
        after(
            Picker::open(place("/books")).0,
            [answer(
                place("/books"),
                Ok(Listing {
                    left_out,
                    ..listing(&[])
                }),
            )],
        )
        .view()
        .said()
    };
    assert_eq!(said(0).as_deref(), Some("No folders or books here."));
    assert_eq!(
        said(3).as_deref(),
        Some("No folders or books here; 3 can't be read.")
    );
}
