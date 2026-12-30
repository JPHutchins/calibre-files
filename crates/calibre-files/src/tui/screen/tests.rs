// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::Ipv4Addr;
use std::collections::HashSet;

use calibre_files_book::Text;
use calibre_files_core::{
    Address, BookFile, BookIndex, BookLength, BookOutcome, DeviceIdentity, DeviceText,
    DiscoveryStatus, Fate, LeftOut, ListFault,
};
use calibre_files_frontend::{
    Answer, Book, BookState, Confirming, EndReason, Listening, Notice, Numbered, OnReader,
    Question, Reader, Run, View,
};
use calibre_files_protocol::PeerText;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use rstest::rstest;

use super::{Palette, Scene, draw};

const READER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 42);
const HOBBIT: &str = "/books/Hobbit - Tolkien.epub";
const DUNE: &str = "/books/Dune - Herbert.epub";
const EMMA: &str = "/books/Emma - Austen.epub";

fn drawn(view: &View, notices: &[Notice], palette: Palette, size: (u16, u16)) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
    terminal
        .draw(|frame| {
            draw(
                frame,
                &Scene {
                    view,
                    notices,
                    palette,
                },
            );
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

fn rows(buffer: &Buffer) -> Vec<String> {
    buffer
        .content
        .chunks(usize::from(buffer.area.width).max(1))
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
        })
        .collect()
}

fn text(view: &View, notices: &[Notice], size: (u16, u16)) -> Vec<String> {
    let rows = rows(&drawn(view, notices, Palette::Colour, size));
    println!("{}", rows.join("\n"));
    rows
}

fn row_with(rows: &[String], parts: &[&str]) -> bool {
    rows.iter().any(|row| {
        parts
            .iter()
            .try_fold(row.as_str(), |rest, part| {
                rest.split_once(part).map(|(_, after)| after)
            })
            .is_some()
    })
}

fn device(raw: &str) -> DeviceText {
    DeviceText::from(&PeerText::from(raw))
}

fn length(bytes: u64) -> BookLength {
    BookLength::new(bytes).unwrap()
}

fn finished(fate: Fate, bytes: Option<u64>) -> BookState {
    BookState::Finished {
        outcome: BookOutcome::Sent(fate),
        length: bytes.map(length),
    }
}

fn listening() -> Listening {
    Listening {
        port: 9090,
        addresses: Box::new([
            Address {
                address: Ipv4Addr::new(172, 20, 0, 1),
                interface: Text::from("eth0".to_owned()),
                primary: false,
            },
            Address {
                address: Ipv4Addr::new(192, 0, 2, 20),
                interface: Text::from("wlan0".to_owned()),
                primary: true,
            },
        ]),
        discovery: DiscoveryStatus::Answering { port: 54982 },
    }
}

fn connected() -> Reader {
    Reader::Connected {
        from: READER,
        identity: DeviceIdentity {
            name: device("KOReader (KindlePaperWhite6)"),
            app_version: device("v2026.07.1"),
            device_version: device("v2026.07.1"),
        },
    }
}

fn view(reader: Reader, confirmation: Confirming, books: &[(&str, BookState)]) -> View {
    View {
        choosing: None,
        run: Run::Underway,
        listening: Some(listening()),
        reader,
        books: books
            .iter()
            .map(|(file, state)| Book {
                file: BookFile((*file).into()),
                state: state.clone(),
                on_reader: None,
            })
            .collect(),
        confirmation,
        replacement: Confirming::NotAsked,
    }
}

fn question(books: usize) -> Question {
    Question::Send {
        books: Some(books),
        device: device("KOReader (KindlePaperWhite6)"),
        from: READER,
    }
}

fn asking() -> View {
    view(
        connected(),
        Confirming::Asking(question(2)),
        &[(DUNE, BookState::Waiting), (HOBBIT, BookState::Waiting)],
    )
}

fn numbered(index: u32, of: usize, file: &str) -> Numbered {
    Numbered {
        index: BookIndex(index),
        of,
        file: Some(BookFile(file.into())),
    }
}

#[rstest]
#[case::underway(
    Run::Underway,
    "└ y/n answer · q or Ctrl+C stop (twice: stop at once) ─"
)]
#[case::ended(Run::Ended, "└ Enter choose more books · q quit ─")]
#[case::letting_the_reader_go(Run::Stopped, "└ q quit at once ─")]
fn the_bottom_line_says_what_the_keys_do_now(#[case] run: Run, #[case] keys: &str) {
    let view = View {
        run,
        ..view(Reader::Unheard, Confirming::NotAsked, &[])
    };
    assert!(row_with(&text(&view, &[], (80, 16)), &[keys]));
}

#[test]
fn until_it_listens_the_books_are_being_read() {
    let shown = |run, state| {
        text(
            &View {
                run,
                listening: None,
                ..view(Reader::Unheard, Confirming::NotAsked, &[(DUNE, state)])
            },
            &[],
            (80, 16),
        )
    };
    let reading = shown(Run::Underway, BookState::Waiting);
    assert!(row_with(&reading, &["Reading the books…"]));
    assert!(!row_with(&reading, &["Reader:"]));
    let ended = shown(Run::Ended, finished(Fate::NotSent, None));
    assert!(row_with(&ended, &["Reader: none "]));
    assert!(!row_with(&ended, &["none yet"]));
    assert!(!row_with(&ended, &["Reading the books…"]));
}

#[test]
fn waiting_shows_where_it_listens_and_every_book() {
    let view = view(
        Reader::Unheard,
        Confirming::NotAsked,
        &[(DUNE, BookState::Waiting), (HOBBIT, BookState::Waiting)],
    );
    let notices = [Notice::Discovery {
        port: 9090,
        status: DiscoveryStatus::Answering { port: 54982 },
    }];
    let rows = text(&view, &notices, (80, 16));
    assert!(row_with(
        &rows,
        &["calibre-files ─ Listening on 9090 (192.0.2.20) · discovery on"]
    ));
    assert!(row_with(&rows, &["Reader: none yet"]));
    assert!(row_with(&rows, &["├ Books", "┤"]));
    assert!(row_with(&rows, &["1/2 Dune - Herbert.epub", "waiting"]));
    assert!(row_with(&rows, &["2/2 Hobbit - Tolkien.epub", "waiting"]));
    assert!(row_with(
        &rows,
        &["Waiting for a reader: choose \"Connect to calibre\" in KOReader."]
    ));
    assert!(row_with(
        &rows,
        &["y/n answer · q or Ctrl+C stop (twice: stop at once)"]
    ));
}

#[rstest]
#[case::two_books(2, (80, 24))]
#[case::four_books(4, (80, 24))]
#[case::three_books_in_a_lower_window(3, (80, 16))]
#[case::a_question_that_just_fits_below(4, (80, 13))]
fn asking_leaves_every_book_readable(#[case] count: usize, #[case] size: (u16, u16)) {
    let books = vec![(DUNE, BookState::Waiting); count];
    let drawn = |confirmation| text(&view(connected(), confirmation, &books), &[], size);
    let asking = drawn(Confirming::Asking(question(count)));
    let book_rows = |rows: &[String]| -> Vec<String> {
        rows.iter()
            .filter(|row| row.contains("Dune - Herbert.epub"))
            .cloned()
            .collect()
    };
    assert_eq!(book_rows(&asking).len(), count);
    assert_eq!(book_rows(&asking), book_rows(&drawn(Confirming::NotAsked)));
    assert!(row_with(
        &asking,
        &[&format!(
            "Send {count} book(s) to \"KOReader (KindlePaperWhite6)\" at"
        )]
    ));
    assert!(row_with(&asking, &["192.0.2.42?"]));
    assert!(row_with(&asking, &["[y/N]"]));
}

#[test]
fn an_answered_question_is_gone() {
    let view = View {
        confirmation: Confirming::Answered(Answer::Yes),
        ..asking()
    };
    assert!(!row_with(&text(&view, &[], (80, 16)), &["[y/N]"]));
}

#[test]
fn sending_shows_each_book_as_far_as_it_has_got() {
    let view = view(
        connected(),
        Confirming::Answered(Answer::Yes),
        &[
            (DUNE, finished(Fate::Delivered, Some(3_900_000))),
            (
                HOBBIT,
                BookState::Sending {
                    sent: 875_000,
                    length: length(1_200_000),
                },
            ),
            (EMMA, BookState::Waiting),
        ],
    );
    let notices = [
        Notice::Sending {
            book: numbered(0, 3, DUNE),
            length: length(3_900_000),
            on_reader: None,
        },
        Notice::Finished {
            book: numbered(0, 3, DUNE),
            outcome: BookOutcome::Sent(Fate::Delivered),
        },
        Notice::Sending {
            book: numbered(1, 3, HOBBIT),
            length: length(1_200_000),
            on_reader: None,
        },
    ];
    let rows = text(&view, &notices, (80, 16));
    assert!(row_with(
        &rows,
        &["Reader: KOReader (KindlePaperWhite6) at 192.0.2.42"]
    ));
    assert!(row_with(
        &rows,
        &["1/3 Dune - Herbert.epub", "delivered", "3.9 MB"]
    ));
    assert!(row_with(
        &rows,
        &[
            "2/3 Hobbit - Tolkien.epub",
            "████████████░░░░░  72%",
            "1.2 MB"
        ]
    ));
    assert!(row_with(&rows, &["3/3 Emma - Austen.epub", "waiting"]));
    assert!(row_with(
        &rows,
        &["Sending 2/3, Hobbit - Tolkien.epub (1.2 MB)."]
    ));
}

#[test]
fn ended_with_a_partial_book_says_which_and_what_to_do() {
    let view = view(
        connected(),
        Confirming::Answered(Answer::Yes),
        &[
            (DUNE, finished(Fate::Delivered, Some(3_900_000))),
            (HOBBIT, finished(Fate::PossiblyPartial, Some(1_200_000))),
        ],
    );
    let notices = [
        Notice::Sending {
            book: numbered(1, 2, HOBBIT),
            length: length(1_200_000),
            on_reader: None,
        },
        Notice::Finished {
            book: numbered(1, 2, HOBBIT),
            outcome: BookOutcome::Sent(Fate::PossiblyPartial),
        },
        Notice::Ended(EndReason::StoppedReceiving),
        Notice::Tally {
            delivered: 1,
            of: 2,
        },
        Notice::PartialBook {
            file: BookFile(HOBBIT.into()),
        },
    ];
    let rows = text(&view, &notices, (80, 16));
    assert!(row_with(
        &rows,
        &["1/2 Dune - Herbert.epub", "delivered", "3.9 MB"]
    ));
    assert!(row_with(
        &rows,
        &["2/2 Hobbit - Tolkien.epub", "may be incomplete", "1.2 MB"]
    ));
    assert!(row_with(&rows, &["The reader stopped receiving."]));
    assert!(row_with(&rows, &["Delivered 1 of 2 book(s)."]));
    assert!(row_with(
        &rows,
        &["again the same way replaces the partial"]
    ));
}

#[test]
fn more_notices_than_rows_shows_the_latest() {
    let notices: Vec<Notice> = (1..=40)
        .map(|attempts| Notice::Ended(EndReason::GaveUp { attempts }))
        .collect();
    let rows = text(&asking(), &notices, (80, 16));
    assert!(row_with(&rows, &["Gave up after 40 failed"]));
    assert!(!row_with(&rows, &["Gave up after 1 failed"]));
}

#[test]
fn more_books_than_rows_shows_the_ones_around_the_book_under_way() {
    let books: Vec<(String, BookState)> = (1..=50)
        .map(|place| {
            (
                format!("/books/Book {place}.epub"),
                match place {
                    1..30 => finished(Fate::Delivered, Some(2)),
                    30 => BookState::Sending {
                        sent: 1,
                        length: length(2),
                    },
                    _ => BookState::Waiting,
                },
            )
        })
        .collect();
    let books: Vec<(&str, BookState)> = books
        .iter()
        .map(|(file, state)| (file.as_str(), state.clone()))
        .collect();
    let rows = text(
        &view(connected(), Confirming::NotAsked, &books),
        &[],
        (80, 24),
    );
    assert!(row_with(&rows, &["29/50 Book 29.epub", "delivered"]));
    assert!(row_with(&rows, &["30/50 Book 30.epub", "50%"]));
    assert!(row_with(&rows, &["31/50 Book 31.epub", "waiting"]));
    assert!(!row_with(&rows, &["1/50 Book 1.epub"]));
}

#[rstest]
#[case::while_sending(BookState::Sending { sent: 1, length: length(2) }, &["30/50", "50%"])]
#[case::between_two_books(finished(Fate::Delivered, Some(2)), &["30/50", "delivered"])]
fn a_book_still_waiting_doesnt_hold_the_rows_back(
    #[case] thirtieth: BookState,
    #[case] shown: &[&str],
) {
    let books: Vec<(&str, BookState)> = (1..=50)
        .map(|place| {
            (
                DUNE,
                match place {
                    1..30 if place != 2 => finished(Fate::Delivered, Some(2)),
                    30 => thirtieth.clone(),
                    _ => BookState::Waiting,
                },
            )
        })
        .collect();
    let rows = text(
        &view(connected(), Confirming::NotAsked, &books),
        &[],
        (80, 24),
    );
    assert!(row_with(&rows, shown));
    assert!(row_with(&rows, &["31/50", "waiting"]));
}

/// The reader confirms a book only by answering the next request.
#[test]
fn a_written_book_stays_in_view_while_those_after_it_are_skipped() {
    let books: Vec<(&str, BookState)> = (1..=50)
        .map(|place| {
            (
                DUNE,
                match place {
                    1 => BookState::Sending {
                        sent: 2,
                        length: length(2),
                    },
                    _ => finished(Fate::SkippedUnacceptedExtension, None),
                },
            )
        })
        .collect();
    let rows = text(
        &view(connected(), Confirming::NotAsked, &books),
        &[],
        (80, 24),
    );
    assert!(row_with(&rows, &["│1/50", "100%"]));
}

#[rstest]
#[case::too_low((80, 5))]
#[case::too_narrow((20, 8))]
fn a_small_window_still_asks(#[case] size: (u16, u16)) {
    let rows = text(&asking(), &[], size);
    assert!(row_with(&rows, &["[y/N]"]));
    let words: String = rows.join(" ").split_whitespace().collect();
    assert!(words.contains("Send2book(s)to"), "{rows:?}");
}

#[rstest]
#[case::wide((80, 9))]
#[case::narrow((40, 9))]
fn a_question_too_high_to_go_below_the_books_is_centred_on_the_window(#[case] size: (u16, u16)) {
    let rows = text(&asking(), &[], size);
    assert!(rows[0].contains("calibre-files"));
    assert!(row_with(&rows, &["[y/N]"]));
    assert!(row_with(&rows[8..], &["y/n answer"]));
}

#[test]
fn a_window_too_low_for_the_panes_shows_the_books() {
    let view = View {
        confirmation: Confirming::NotAsked,
        ..asking()
    };
    assert!(row_with(
        &text(&view, &[], (80, 3)),
        &["2/2 Hobbit - Tolkien.epub", "waiting"]
    ));
}

#[test]
fn a_narrow_window_keeps_the_name_and_how_far_it_got() {
    let view = view(
        connected(),
        Confirming::NotAsked,
        &[(
            DUNE,
            BookState::Sending {
                sent: 1,
                length: length(4),
            },
        )],
    );
    assert!(row_with(
        &text(&view, &[], (46, 12)),
        &["1/1 Dune - Herbert.epub", "25%"]
    ));
    let unaccepted = View {
        books: Box::new([Book {
            file: BookFile(DUNE.into()),
            state: finished(Fate::SkippedUnacceptedExtension, None),
            on_reader: None,
        }]),
        ..view
    };
    assert!(row_with(
        &text(&unaccepted, &[], (46, 12)),
        &["1/1 Dune - Herbert.epub", "format not accepted"]
    ));
}

#[test]
fn no_window_is_too_small_to_draw() {
    for width in 0..30 {
        for height in 0..14 {
            drawn(
                &asking(),
                &[Notice::Stopping],
                Palette::Colour,
                (width, height),
            );
        }
    }
}

#[test]
fn a_hostile_name_is_drawn_without_its_controls() {
    let view = view(
        Reader::Connected {
            from: READER,
            identity: DeviceIdentity {
                name: device("Kobo\u{1b}[2J\u{202e}"),
                app_version: device(""),
                device_version: device(""),
            },
        },
        Confirming::NotAsked,
        &[(
            "/books/Du\u{1b}[31mne\u{9b}2J\u{202e}\u{7}\n.epub",
            BookState::Waiting,
        )],
    );
    let rows = text(&view, &[], (80, 16));
    assert!(row_with(&rows, &["Reader: Kobo at 192.0.2.42"]));
    assert!(row_with(&rows, &["1/1 Dune .epub"]));
    assert!(
        !rows
            .concat()
            .contains(|character: char| character.is_control() || character == '\u{202e}')
    );
}

fn colours_of(notice: &Notice) -> Vec<Color> {
    let view = view(connected(), Confirming::NotAsked, &[]);
    drawn(
        &view,
        core::slice::from_ref(notice),
        Palette::Colour,
        (80, 16),
    )
    .content
    .iter()
    .map(|cell| cell.fg)
    .filter(|colour| *colour != Color::Reset)
    .collect::<HashSet<_>>()
    .into_iter()
    .collect()
}

#[rstest]
#[case::kept(Notice::Finished { book: numbered(0, 1, DUNE), outcome: BookOutcome::Sent(Fate::LeftOut { why: LeftOut::DifferentOnReader }) }, Color::Yellow)]
#[case::unknown(Notice::Finished { book: numbered(0, 1, DUNE), outcome: BookOutcome::Sent(Fate::LeftOut { why: LeftOut::ListUnread(ListFault::Late) }) }, Color::Yellow)]
#[case::same_name(Notice::Finished { book: numbered(1, 2, DUNE), outcome: BookOutcome::SameNameAs(BookIndex(0)) }, Color::Yellow)]
#[case::kept_unasked(Notice::KeptUnasked { book: numbered(0, 1, DUNE), why: LeftOut::DifferentOnReader }, Color::Yellow)]
#[case::refused(Notice::Finished { book: numbered(0, 1, DUNE), outcome: BookOutcome::TooLarge }, Color::Red)]
fn a_left_out_book_is_told_as_no_error(#[case] notice: Notice, #[case] colour: Color) {
    assert_eq!(colours_of(&notice), [colour]);
}

#[test]
fn without_colour_no_cell_has_any() {
    let coloured = |palette| {
        drawn(&asking(), &[Notice::Stopping], palette, (80, 16))
            .content
            .iter()
            .any(|cell| cell.fg != Color::Reset || cell.bg != Color::Reset)
    };
    assert!(coloured(Palette::Colour));
    assert!(!coloured(Palette::Plain));
}

#[rstest]
#[case::new(BookState::Waiting, None, " waiting ")]
#[case::same(BookState::Waiting, Some(OnReader::Same), " already there ")]
#[case::different(BookState::Waiting, Some(OnReader::Different), " other version there")]
#[case::sent(finished(Fate::Delivered, None), None, " delivered  ")]
#[case::sent_again(
    finished(Fate::Delivered, None),
    Some(OnReader::Same),
    " delivered again "
)]
#[case::replaced(
    finished(Fate::Delivered, None),
    Some(OnReader::Different),
    " delivered  "
)]
fn a_book_shows_whether_the_reader_has_it(
    #[case] state: BookState,
    #[case] on_reader: Option<OnReader>,
    #[case] word: &str,
    #[values((80, 16), (50, 16))] size: (u16, u16),
) {
    let mut view = view(connected(), Confirming::NotAsked, &[(DUNE, state)]);
    view.books[0].on_reader = on_reader;
    let rows = text(&view, &[], size);
    assert!(row_with(&rows, &["1/1 Dune - Herbert.epub", word]));
}

#[test]
fn different_versions_are_asked_about_below_the_books() {
    let view = View {
        replacement: Confirming::Asking(Question::Replace {
            books: Box::new([BookFile(DUNE.into())]),
        }),
        ..view(
            connected(),
            Confirming::Answered(Answer::Yes),
            &[(DUNE, BookState::Waiting), (HOBBIT, BookState::Waiting)],
        )
    };
    let rows = text(&view, &[], (80, 16));
    assert!(row_with(&rows, &["1/2 Dune - Herbert.epub"]));
    assert!(row_with(&rows, &["different version of 1 book(s): Dune"]));
    assert!(row_with(&rows, &["Replace them?"]));
    assert!(row_with(&rows, &["[y/N]"]));
}

#[test]
fn a_book_with_the_name_of_another_says_which_and_doesnt_move_the_rows() {
    let same_name = BookState::Finished {
        outcome: BookOutcome::SameNameAs(BookIndex(9_998)),
        length: None,
    };
    let books: Vec<(&str, BookState)> = (1..=50)
        .map(|place| {
            (
                DUNE,
                match place {
                    3 | 50 => same_name.clone(),
                    _ => BookState::Waiting,
                },
            )
        })
        .collect();
    let rows = text(
        &view(connected(), Confirming::NotAsked, &books),
        &[],
        (50, 24),
    );
    assert!(row_with(&rows, &["1/50  Dune", "waiting"]));
    assert!(row_with(&rows, &["3/50  Dune", "same name as 9999"]));
}
