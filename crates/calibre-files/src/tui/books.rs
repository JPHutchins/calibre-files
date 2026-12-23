// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::borrow::Cow;

use calibre_files_core::{BookOutcome, Fate, LeftOut};
use calibre_files_frontend::{Book, BookState, OnReader, file_name, percent, size};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Color;
use ratatui::text::Line;

use super::screen::Palette;
use super::wrap::columns;

const BAR: u16 = 17;
/// The bar and its percentage.
const STATE: u16 = BAR + 5;
/// The longest of [`waiting`]'s and [`ended`]'s words.
const WORDS: u16 = 19;
const SIZE: u16 = 9;
const ROOM_FOR_A_BAR: u16 = 60;

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, books: &[Book], palette: Palette) {
    let place = |index: usize| format!("{index}/{all}", all = books.len());
    let place_width = u16::try_from(columns(&place(books.len()))).unwrap_or(u16::MAX);
    let roomy = area.width >= ROOM_FOR_A_BAR;
    let (state_width, size_width) = if roomy {
        (STATE, SIZE)
    } else {
        (WORDS.min(area.width / 2), 0)
    };
    for (row, (index, book)) in area.rows().zip(
        books
            .iter()
            .enumerate()
            .skip(first_shown(books, usize::from(area.height))),
    ) {
        let [place_area, name_area, state_area, size_area] = Layout::horizontal([
            Constraint::Length(place_width),
            Constraint::Fill(1),
            Constraint::Length(state_width),
            Constraint::Length(size_width),
        ])
        .spacing(1)
        .areas(row);
        frame.render_widget(place(index.saturating_add(1)), place_area);
        frame.render_widget(file_name(&book.file), name_area);
        frame.render_widget(state(book, roomy, palette), state_area);
        if let Some(length) = book.state.length() {
            frame.render_widget(Line::from(size(length.get())).right_aligned(), size_area);
        }
    }
}

/// Keeps the book under way, or else the next one, in the middle of `rows` rows. A book left out for
/// its name is finished before the first one is sent.
fn first_shown(books: &[Book], rows: usize) -> usize {
    centred(
        books
            .iter()
            .position(|book| matches!(book.state, BookState::Sending { .. }))
            .or_else(|| {
                books
                    .iter()
                    .rposition(|book| took_its_turn(&book.state))
                    .map(|last| last.saturating_add(1))
            })
            .unwrap_or_default(),
        books.len(),
        rows,
    )
}

fn took_its_turn(state: &BookState) -> bool {
    match state {
        BookState::Waiting
        | BookState::Sending { .. }
        | BookState::Finished {
            outcome: BookOutcome::SameNameAs(_),
            ..
        } => false,
        BookState::Finished { .. } => true,
    }
}

/// The first row to show, so that `kept` is as near the middle as the ends of the list allow.
pub(super) fn centred(kept: usize, all: usize, rows: usize) -> usize {
    kept.saturating_sub(rows / 2).min(all.saturating_sub(rows))
}

fn state(book: &Book, roomy: bool, palette: Palette) -> Line<'static> {
    match &book.state {
        BookState::Waiting => Line::from(waiting(book.on_reader)),
        BookState::Sending { sent, length } => {
            let percent = percent(*sent, length.get());
            Line::styled(
                if roomy {
                    format!("{bar} {percent:>3}%", bar = bar(percent))
                } else {
                    format!("{percent}%")
                },
                palette.style(Color::Cyan),
            )
        }
        BookState::Finished { outcome, .. } => {
            let (word, colour) = ended(outcome, book.on_reader);
            Line::styled(word, palette.style(colour))
        }
    }
}

fn bar(percent: u64) -> String {
    let width = usize::from(BAR);
    let full = usize::try_from(percent)
        .unwrap_or(usize::MAX)
        .saturating_mul(width)
        / 100;
    format!(
        "{done}{left}",
        done = "█".repeat(full),
        left = "░".repeat(width.saturating_sub(full))
    )
}

fn waiting(on_reader: Option<OnReader>) -> &'static str {
    match on_reader {
        None => "waiting",
        Some(OnReader::Same) => "already there",
        Some(OnReader::Different) => "other version there",
    }
}

fn ended(outcome: &BookOutcome, on_reader: Option<OnReader>) -> (Cow<'static, str>, Color) {
    let (word, colour) = match outcome {
        BookOutcome::SameNameAs(first) => {
            let place = u64::from(first.0).saturating_add(1);
            return (format!("same name as {place}").into(), Color::Yellow);
        }
        BookOutcome::Sent(Fate::Delivered) if on_reader == Some(OnReader::Same) => {
            ("delivered again", Color::Green)
        }
        BookOutcome::Sent(Fate::Delivered) => ("delivered", Color::Green),
        BookOutcome::Sent(Fate::PossiblyPartial) => ("may be incomplete", Color::Yellow),
        BookOutcome::Sent(Fate::LeftOut {
            why: LeftOut::DifferentOnReader,
        }) => ("kept on the reader", Color::Yellow),
        BookOutcome::Sent(Fate::LeftOut {
            why: LeftOut::ListUnread(_),
        }) => ("left out", Color::Yellow),
        BookOutcome::Sent(Fate::NotSent) => ("not sent", Color::Reset),
        BookOutcome::Sent(Fate::Refused { .. }) => ("refused", Color::Red),
        BookOutcome::Sent(Fate::SkippedUnacceptedExtension) => ("format not accepted", Color::Red),
        BookOutcome::Unreadable(_) => ("can't be read", Color::Red),
        BookOutcome::NoExtension => ("no file extension", Color::Red),
        BookOutcome::TooLarge => ("too large", Color::Red),
        BookOutcome::Unnameable => ("can't be named", Color::Red),
    };
    (word.into(), colour)
}
