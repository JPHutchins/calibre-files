// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{BookOutcome, Fate};
use calibre_files_frontend::Notice;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::text::{Line, Text};

use super::screen::Palette;
use super::wrap::wrapped;

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, notices: &[Notice], palette: Palette) {
    let height = usize::from(area.height);
    let rows: Vec<Line<'_>> = notices
        .iter()
        .skip(notices.len().saturating_sub(height))
        .flat_map(|notice| {
            wrapped(&notice.to_string(), area.width)
                .into_iter()
                .map(|row| Line::styled(row.to_owned(), palette.style(colour(notice))))
                .collect::<Vec<_>>()
        })
        .collect();
    let hidden = rows.len().saturating_sub(height);
    frame.render_widget(rows.into_iter().skip(hidden).collect::<Text<'_>>(), area);
}

fn colour(notice: &Notice) -> Color {
    match notice {
        Notice::Listening { .. }
        | Notice::Discovery { .. }
        | Notice::ReaderFound { .. }
        | Notice::Connected { .. }
        | Notice::Joined { .. }
        | Notice::Sending { .. }
        | Notice::Progress { .. }
        | Notice::Tally { .. }
        | Notice::Finished {
            outcome: BookOutcome::Sent(Fate::NotSent),
            ..
        } => Color::Reset,
        Notice::Finished {
            outcome: BookOutcome::Sent(Fate::Delivered),
            ..
        } => Color::Green,
        Notice::ReaderIgnored { .. }
        | Notice::AttemptEnded { .. }
        | Notice::Stopping
        | Notice::FirewallHint { .. }
        | Notice::Ended(_)
        | Notice::DifferentVersion { .. }
        | Notice::NobodyAnswered
        | Notice::KeptUnasked { .. }
        | Notice::Finished {
            outcome: BookOutcome::Sent(Fate::LeftOut { .. }) | BookOutcome::SameNameAs(_),
            ..
        }
        | Notice::StoppedRespondingAfterEvery
        | Notice::PartialBook { .. } => Color::Yellow,
        Notice::Finished { .. } | Notice::NotStarted(_) | Notice::Problem(_) => Color::Red,
    }
}
