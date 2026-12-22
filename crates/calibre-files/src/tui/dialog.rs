// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The question, over everything else until it is answered.

use calibre_files_frontend::Question;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Color;
use ratatui::text::{Line, Text};
use ratatui::widgets::{Block, Clear, Paragraph};

use super::clean;
use super::screen::Palette;
use super::wrap::wrapped;

const WIDEST: u16 = 60;
/// Narrower than this, a border costs more than it shows.
const NARROWEST: u16 = 24;
const CHOICE: &str = "[y/N]";

/// The question centred over `notices`, or over `window` where that is too low for it; in a window
/// too small for either, the question is all there is.
pub(super) fn draw(
    frame: &mut Frame<'_>,
    window: Rect,
    notices: Rect,
    question: &Question,
    palette: Palette,
) {
    let question = clean(&question.to_string());
    let width = window.width.saturating_sub(4).min(WIDEST);
    let rows: Vec<&str> = wrapped(&question, width.saturating_sub(4))
        .into_iter()
        .chain(["", CHOICE])
        .collect();
    let height = u16::try_from(rows.len())
        .unwrap_or(u16::MAX)
        .saturating_add(2);
    if width < NARROWEST || height > window.height {
        frame.render_widget(Clear, window);
        frame.render_widget(
            text(wrapped(&format!("{CHOICE} {question}"), window.width)),
            window,
        );
    } else {
        let over = if height > notices.height {
            window
        } else {
            notices
        };
        let area = over.centered(Constraint::Length(width), Constraint::Length(height));
        frame.render_widget(Clear, area);
        frame.render_widget(
            Paragraph::new(text(rows))
                .centered()
                .block(Block::bordered().border_style(palette.style(Color::Yellow))),
            area,
        );
    }
}

fn text(rows: Vec<&str>) -> Text<'_> {
    rows.into_iter().map(Line::from).collect()
}
