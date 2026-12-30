// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_frontend::{Choosing, Picking, Place, Run, View, folder_name};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;

use crate::tui::screen::Palette;

const NARROWEST: u16 = 24;
/// Both borders and a row.
const LOWEST: u16 = 3;
/// With the gap before it.
const SIZE: u16 = 11;
/// With the gap before it.
const DATE: u16 = 11;
const ROOM_FOR_A_SIZE: u16 = 40;
const ROOM_FOR_A_DATE: u16 = 60;
/// With the gap before it.
const MARK: u16 = 21;
const ROOM_FOR_A_MARK: u16 = 80;

/// How many rows there is room for.
pub fn draw(frame: &mut Frame<'_>, view: &View, choosing: &Choosing, palette: Palette) -> usize {
    use ratatui::style::Color;
    use ratatui::text::Text;
    use ratatui::widgets::{Block, Padding};

    use crate::tui::dialog;
    use crate::tui::wrap::wrapped;

    let Choosing { picking, .. } = choosing;
    let window = frame.area();
    let inside = if window.width < NARROWEST || window.height < LOWEST {
        window
    } else {
        let pane = Block::bordered()
            .padding(Padding::horizontal(1))
            .title(format!(
                " Choose books · {place} ",
                place = folder_name(&picking.place)
            ))
            .title_bottom(match (view.asking(), view.run) {
                (Some(_), _) => " y/n answer · q quit ".to_owned(),
                (None, Run::Stopped) => " q quit at once ".to_owned(),
                (None, Run::Underway | Run::Ended) => keys(picking, window.width),
            });
        let inside = pane.inner(window);
        frame.render_widget(pane, window);
        inside
    };
    let reader_line = view.reader_line().unwrap_or_default();
    let about_the_reader = wrapped(&reader_line, inside.width);
    let said = picking.said();
    let [rows_area, said_area, reader_area] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(u16::from(said.is_some())),
        Constraint::Length(
            u16::try_from(about_the_reader.len())
                .unwrap_or(u16::MAX)
                .min(inside.height.saturating_sub(1)),
        ),
    ])
    .areas(inside);
    rows(frame, rows_area, window.width, choosing);
    if let Some(said) = said {
        frame.render_widget(
            Line::styled(said, palette.style(Color::Yellow)),
            Rect {
                y: rows_area.y.saturating_add(
                    u16::try_from(picking.rows.len())
                        .unwrap_or(u16::MAX)
                        .min(rows_area.height),
                ),
                ..said_area
            },
        );
    }
    frame.render_widget(
        about_the_reader
            .into_iter()
            .rev()
            .take(usize::from(reader_area.height))
            .rev()
            .map(Line::from)
            .collect::<Text<'_>>(),
        reader_area,
    );
    if let Some(question) = view.asking() {
        dialog::draw(frame, window, window, question, palette);
    }
    usize::from(rows_area.height)
}

fn keys(picking: &Picking, width: u16) -> String {
    use calibre_files_frontend::Enter;

    use crate::tui::wrap::columns;

    let enter = match picking.enter() {
        Some(Enter::Open) => "Enter open · ".to_owned(),
        Some(Enter::Send(books)) => format!("Enter send ({books}) · ", books = books.len()),
        None => String::new(),
    };
    let every = format!(" Space tick · {enter}→ open · ← up · q quit ");
    if columns(&every).saturating_add(2) <= usize::from(width) {
        every
    } else {
        format!(" {enter}q quit ")
    }
}

fn rows(frame: &mut Frame<'_>, area: Rect, window_width: u16, choosing: &Choosing) {
    use calibre_files_core::Version;
    use calibre_files_frontend::{Entry, day, file_name, size};
    use ratatui::style::Style;

    use crate::tui::books::centred;

    let Choosing { picking, marks, .. } = choosing;
    for (row, (index, entry)) in area
        .rows()
        .zip(picking.rows.iter().enumerate().skip(centred(
            picking.highlighted,
            picking.rows.len(),
            usize::from(area.height),
        )))
    {
        match entry {
            Entry::Folder(path) => frame.render_widget(folder(path), row),
            Entry::Book {
                file,
                bytes,
                modified,
            } => {
                let shown = |room, width| if window_width < room { 0 } else { width };
                let [name_area, mark_area, size_area, date_area] = Layout::horizontal([
                    Constraint::Fill(1),
                    Constraint::Length(if marks.is_empty() {
                        0
                    } else {
                        shown(ROOM_FOR_A_MARK, MARK)
                    }),
                    Constraint::Length(shown(ROOM_FOR_A_SIZE, SIZE)),
                    Constraint::Length(shown(ROOM_FOR_A_DATE, DATE)),
                ])
                .areas(row);
                let tick = if picking.ticked.contains(file) {
                    "[x]"
                } else {
                    "[ ]"
                };
                frame.render_widget(format!("{tick} {name}", name = file_name(file)), name_area);
                frame.render_widget(
                    marks
                        .iter()
                        .rfind(|mark| mark.file == *file)
                        .map(|mark| match mark.version {
                            Version::Same => "  already there",
                            Version::Different => "  other version there",
                        }),
                    mark_area,
                );
                frame.render_widget(Line::from(size(*bytes)).right_aligned(), size_area);
                frame.render_widget(
                    modified
                        .and_then(|modified| modified.date)
                        .zip(picking.days)
                        .map(|(date, days)| format!("  {day}", day = day(date, days))),
                    date_area,
                );
            }
        }
        if index == picking.highlighted {
            frame.buffer_mut().set_style(row, Style::new().reversed());
        }
    }
}

/// `C:\` ends in a separator of its own.
fn folder(path: &str) -> String {
    let name = folder_name(&Place::Folder(path.into()));
    if name.ends_with(['/', '\\']) {
        name
    } else {
        format!("{name}/")
    }
}

#[cfg(test)]
mod drawn;
#[cfg(test)]
mod tests;
