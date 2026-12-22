// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{BookFile, IoKind};
use calibre_files_frontend::{Date, Days, Entry, Modified, Month, PickStatus, Picking, Place};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};
use rstest::rstest;

use super::draw;
use crate::tui::screen::Palette;

const TODAY: Date = Date {
    year: 2026,
    month: Month::December,
    day: 22,
};
const YESTERDAY: Date = Date { day: 21, ..TODAY };
const EARLIER: Date = Date { day: 12, ..TODAY };

fn folder(path: &str) -> Entry {
    Entry::Folder(path.into())
}

fn book(path: &str, bytes: u64, date: Option<Date>) -> Entry {
    Entry::Book {
        file: BookFile(path.into()),
        bytes,
        modified: date.map(|date| Modified {
            at: 0,
            date: Some(date),
        }),
    }
}

fn downloads() -> Picking {
    Picking {
        place: Place::Folder("/home/ann/Downloads".into()),
        rows: Box::new([
            folder("/home/ann/Downloads/Novels"),
            book(
                "/home/ann/Downloads/The Time Machine.epub",
                412_000,
                Some(TODAY),
            ),
            book(
                "/home/ann/Downloads/Middlemarch.epub",
                1_100_000,
                Some(YESTERDAY),
            ),
            book("/home/ann/Downloads/Walden.pdf", 2_300_000, Some(EARLIER)),
            book("/home/ann/Downloads/Undated.txt", 9, None),
        ]),
        highlighted: 1,
        left_out: 0,
        ticked: Box::new([
            BookFile("/home/ann/Downloads/The Time Machine.epub".into()),
            BookFile("/home/ann/Downloads/Walden.pdf".into()),
        ]),
        days: Some(Days {
            today: TODAY,
            yesterday: YESTERDAY,
        }),
        status: PickStatus::Ready,
    }
}

fn many() -> Picking {
    Picking {
        rows: (0..100)
            .map(|number| folder(&format!("/books/{number}")))
            .collect(),
        ..downloads()
    }
}

fn drawn(picking: &Picking, size: (u16, u16)) -> (Buffer, usize) {
    let mut room = 0;
    let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
    terminal
        .draw(|frame| room = draw(frame, picking, Palette::Colour))
        .unwrap();
    (terminal.backend().buffer().clone(), room)
}

fn text(picking: &Picking, size: (u16, u16)) -> Vec<String> {
    let rows: Vec<String> = drawn(picking, size)
        .0
        .content
        .chunks(usize::from(size.0))
        .map(|row| row.iter().map(Cell::symbol).collect())
        .collect();
    println!("{shown}", shown = rows.join("\n"));
    rows
}

fn reversed(buffer: &Buffer) -> Vec<String> {
    buffer
        .content
        .chunks(usize::from(buffer.area.width))
        .map(|row| {
            row.iter()
                .filter(|cell| cell.modifier.contains(Modifier::REVERSED))
                .map(Cell::symbol)
                .collect::<String>()
        })
        .filter(|row| !row.is_empty())
        .collect()
}

#[test]
fn a_folder_looks_like_the_drawing() {
    assert_eq!(
        text(&downloads(), (62, 8)),
        [
            "┌ Choose books · Downloads ──────────────────────────────────┐",
            "│ Novels/                                                    │",
            "│ [x] The Time Machine.epub                412 KB  today     │",
            "│ [ ] Middlemarch.epub                     1.1 MB  yesterday │",
            "│ [x] Walden.pdf                           2.3 MB  12 Dec    │",
            "│ [ ] Undated.txt                         9 bytes            │",
            "│                                                            │",
            "└ Space tick · Enter send (2) · → open · ← up · q quit ──────┘",
        ]
    );
}

#[rstest]
#[case::a_date_and_a_size(60, true, true)]
#[case::only_a_size(59, true, false)]
#[case::still_a_size(40, true, false)]
#[case::neither(39, false, false)]
fn a_narrow_window_drops_the_date_and_then_the_size(
    #[case] width: u16,
    #[case] size: bool,
    #[case] date: bool,
) {
    let rows = text(&downloads(), (width, 8)).join("\n");
    assert!(rows.contains("Walden.pdf"));
    assert_eq!(rows.contains("2.3 MB"), size);
    assert_eq!(rows.contains("12 Dec"), date);
}

#[rstest]
#[case::a_folder(0, 2, 80, "Space tick · Enter open · → open · ← up · q quit")]
#[case::ticked_books(1, 2, 80, "Enter send (2)")]
#[case::a_book_and_nothing_ticked(1, 0, 80, "Enter send (1)")]
#[case::nothing_at_all(9, 0, 80, "Space tick · → open")]
#[case::nothing_here_but_ticked_elsewhere(9, 2, 80, "Enter send (2)")]
#[case::a_narrow_window(1, 2, 40, " Enter send (2) · q quit ")]
fn the_bottom_line_says_what_enter_does(
    #[case] highlighted: usize,
    #[case] ticked: usize,
    #[case] width: u16,
    #[case] keys: &str,
) {
    let picking = downloads();
    let rows = text(
        &Picking {
            highlighted,
            ticked: picking.ticked.iter().take(ticked).cloned().collect(),
            ..picking
        },
        (width, 8),
    );
    assert!(rows.last().unwrap().contains(keys));
}

#[test]
fn the_highlight_is_a_whole_row_and_needs_no_colour() {
    let (buffer, _) = drawn(&downloads(), (62, 8));
    let rows = reversed(&buffer);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].chars().count(), 58);
    assert!(rows[0].starts_with("[x] The Time Machine.epub"));
    assert!(
        buffer
            .content
            .iter()
            .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset)
    );
}

#[rstest]
#[case::first(0)]
#[case::middle(50)]
#[case::last(99)]
fn the_highlighted_row_is_always_on_the_screen(
    #[case] highlighted: usize,
    #[values((80, 24), (80, 5), (80, 3), (80, 1), (10, 4))] size: (u16, u16),
    #[values(PickStatus::Ready, PickStatus::Reading(Place::Drives))] status: PickStatus,
) {
    let said = status != PickStatus::Ready;
    let (buffer, room) = drawn(
        &Picking {
            highlighted,
            status,
            ..many()
        },
        size,
    );
    if room == 0 {
        assert!(said, "only a sentence may take the last row");
    } else {
        assert!(reversed(&buffer)[0].starts_with(&format!("{highlighted}/")));
    }
}

#[test]
fn a_list_that_just_fits_is_shown_to_its_last_row() {
    let full = Picking {
        rows: many().rows.iter().take(22).cloned().collect(),
        ..many()
    };
    assert!(text(&full, (80, 24))[22].contains(" 21/"));
}

#[test]
fn the_room_is_what_is_inside_the_border() {
    assert_eq!(drawn(&many(), (80, 24)).1, 22);
    let status = PickStatus::Reading(Place::Drives);
    assert_eq!(drawn(&Picking { status, ..many() }, (80, 24)).1, 21);
    assert_eq!(drawn(&many(), (80, 2)).1, 2);
}

#[test]
fn what_is_being_read_or_failed_is_said_under_the_list_that_stays() {
    let place = Place::Folder("/home/ann/Downloads/Novels".into());
    let said = |status| {
        text(
            &Picking {
                status,
                ..downloads()
            },
            (62, 9),
        )
    };
    let reading = said(PickStatus::Reading(place.clone()));
    assert!(reading[5].contains("Undated.txt"));
    assert!(reading[6].contains("Reading Novels…"));
    let kind = IoKind::PermissionDenied;
    assert!(
        said(PickStatus::Unreadable { place, kind })[6]
            .contains("Can't be read (PermissionDenied): Novels")
    );
}

#[test]
fn an_empty_folder_says_so() {
    let rows = Box::new([]);
    let empty = Picking {
        rows,
        highlighted: 0,
        ..downloads()
    };
    assert!(text(&empty, (62, 8))[1].contains("No folders or books here."));
}

#[test]
fn a_drive_gets_no_second_separator() {
    let drives = Picking {
        place: Place::Drives,
        rows: Box::new([folder("C:\\")]),
        ..downloads()
    };
    let rows = text(&drives, (62, 5));
    assert!(rows[0].contains("Choose books · Drives"));
    assert!(rows[1].starts_with("│ C:\\ "), "{rows:?}");
}

#[test]
fn names_cant_drive_the_terminal() {
    let hostile = Picking {
        place: Place::Folder("/books/Nov\u{1b}[2Jels".into()),
        rows: Box::new([
            folder("/books/Nov\u{1b}[2Jels/Old\u{202e}er"),
            book("/books/Nov\u{1b}[2Jels/Du\u{1b}[31mne\u{7}.epub", 1, None),
        ]),
        ..downloads()
    };
    let rows = text(&hostile, (62, 5));
    assert!(rows[0].contains("Choose books · Novels "));
    assert!(rows[1].contains("Older/"));
    assert!(rows[2].contains("[ ] Dune.epub"));
}

#[rstest]
fn no_size_of_window_panics(
    #[values(0, 1, 2, 3, 24, 39, 60, 200)] width: u16,
    #[values(0, 1, 2, 3, 4, 50)] height: u16,
) {
    drawn(&many(), (width, height));
    drawn(&downloads(), (width, height));
}
