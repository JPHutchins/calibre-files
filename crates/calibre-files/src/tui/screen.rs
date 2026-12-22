// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The whole screen, drawn from what there is to show and nothing else.

use std::ffi::OsStr;

use calibre_files_core::DiscoveryStatus;
use calibre_files_frontend::{Confirming, Listening, Notice, Reader, View};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect, Spacing};
use ratatui::style::{Color, Style};
use ratatui::symbols::merge::MergeStrategy;
use ratatui::widgets::Block;

use super::{books, dialog, notices};

/// The smallest window with a row in every pane.
const NARROWEST: u16 = 24;
const LOWEST: u16 = 7;
const KEYS: &str = " y/n answer · q or Ctrl+C stop (twice: stop at once) ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    /// The terminal's own 16 colours.
    Colour,
    Plain,
}

impl Palette {
    /// By the value of `NO_COLOR`.
    ///
    /// ```
    /// # use calibre_files::tui::screen::Palette;
    /// assert_eq!(Palette::choose(Some("1".as_ref())), Palette::Plain);
    /// assert_eq!(Palette::choose(Some("".as_ref())), Palette::Colour);
    /// assert_eq!(Palette::choose(None), Palette::Colour);
    /// ```
    #[must_use]
    pub fn choose(no_color: Option<&OsStr>) -> Self {
        match no_color {
            Some(value) if !value.is_empty() => Self::Plain,
            Some(_) | None => Self::Colour,
        }
    }

    #[must_use]
    pub fn style(self, colour: Color) -> Style {
        match self {
            Self::Colour => Style::new().fg(colour),
            Self::Plain => Style::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scene<'a> {
    pub view: &'a View,
    /// Everything told so far but the progress, which the books show.
    pub notices: &'a [Notice],
    pub palette: Palette,
}

/// The panes, or in a window too small for them only the books, and the question over either.
pub fn draw(frame: &mut Frame<'_>, scene: &Scene<'_>) {
    let window = frame.area();
    let question_area = if window.width < NARROWEST || window.height < LOWEST {
        books::draw(frame, window, &scene.view.books, scene.palette);
        window
    } else {
        panes(frame, window, scene)
    };
    if let Confirming::Asking(question) = &scene.view.confirmation {
        dialog::draw(frame, window, question_area, question, scene.palette);
    }
}

/// Every pane, and where the notices are.
fn panes(frame: &mut Frame<'_>, window: Rect, scene: &Scene<'_>) -> Rect {
    let Scene {
        view,
        notices,
        palette,
    } = scene;
    let [reader_area, books_area, notices_area] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(
            u16::try_from(view.books.len())
                .unwrap_or(u16::MAX)
                .saturating_add(2)
                .min(window.height / 2)
                .max(3),
        ),
        Constraint::Fill(1),
    ])
    .spacing(Spacing::Overlap(1))
    .areas(window);
    let pane = || Block::bordered().merge_borders(MergeStrategy::Exact);
    let top = pane().title(title(view.listening.as_ref()));
    let middle = pane().title(" Books ");
    let bottom = pane().title(" Notices ").title_bottom(KEYS);
    frame.render_widget(reader(&view.reader), top.inner(reader_area));
    books::draw(frame, middle.inner(books_area), &view.books, *palette);
    notices::draw(frame, bottom.inner(notices_area), notices, *palette);
    frame.render_widget(top, reader_area);
    frame.render_widget(middle, books_area);
    frame.render_widget(bottom, notices_area);
    notices_area
}

fn title(listening: Option<&Listening>) -> String {
    listening.map_or_else(
        || " calibre-files ".to_owned(),
        |Listening {
             port,
             addresses,
             discovery,
         }| {
            let at = addresses
                .iter()
                .find(|address| address.primary)
                .or_else(|| addresses.first())
                .map_or_else(String::new, |address| {
                    format!(" ({ip})", ip = address.address)
                });
            let discovery = match discovery {
                DiscoveryStatus::Answering { .. } => "on",
                DiscoveryStatus::Unavailable => "unavailable",
                DiscoveryStatus::Off => "off",
            };
            format!(" calibre-files ─ Listening on {port}{at} · discovery {discovery} ")
        },
    )
}

fn reader(reader: &Reader) -> String {
    match reader {
        Reader::Unheard => "Reader: none yet".to_owned(),
        Reader::Heard { from } => format!("Reader: heard from {from}, not connected"),
        Reader::Connected { from, identity } => {
            format!("Reader: {name} at {from}", name = identity.name.as_str())
        }
    }
}

#[cfg(test)]
mod tests;
