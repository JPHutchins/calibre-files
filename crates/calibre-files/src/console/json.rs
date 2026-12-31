// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{
    AttemptFailure, BookOutcome, Event, EventKind, Fate, InvalidInputs, SessionReport,
    StartSendError,
};
use serde::Serialize;

use super::Weight;
use crate::exit::Exit;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending<'a> {
    Report(&'a SessionReport),
    Error(&'a StartSendError),
    Invalid(&'a InvalidInputs),
    Stopped { books: usize },
}

impl<'a> From<&'a calibre_files_frontend::Ending> for Ending<'a> {
    fn from(ending: &'a calibre_files_frontend::Ending) -> Self {
        match ending {
            calibre_files_frontend::Ending::Report(report) => Self::Report(report),
            calibre_files_frontend::Ending::Refused(error) => Self::Error(error),
            calibre_files_frontend::Ending::Invalid(inputs) => Self::Invalid(inputs),
            calibre_files_frontend::Ending::Stopped { books } => Self::Stopped { books: *books },
        }
    }
}

#[derive(Serialize)]
struct EventLine<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<&'a str>,
    event: &'a Event,
}

#[derive(Serialize)]
struct SummaryLine<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<&'a str>,
    summary: Summary<'a>,
}

#[derive(Serialize)]
struct Summary<'a> {
    exit: u8,
    #[serde(flatten)]
    ending: &'a Ending<'a>,
}

/// # Errors
///
/// When serde can't serialize it.
pub fn event(event: &Event, at: Option<&str>) -> Result<String, serde_json::Error> {
    line(&EventLine { at, event })
}

/// # Errors
///
/// When serde can't serialize it.
pub fn summary(
    exit: Exit,
    ending: &Ending<'_>,
    at: Option<&str>,
) -> Result<String, serde_json::Error> {
    line(&SummaryLine {
        at,
        summary: Summary {
            exit: exit.code(),
            ending,
        },
    })
}

/// `serde_json` leaves the unsafe characters past U+001F as they are. In compact JSON they can only
/// be inside a string, where an escape means the same.
fn line<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    use crate::text::is_unsafe;

    serde_json::to_string(value).map(|json| {
        json.chars()
            .map(|character| {
                if is_unsafe(character) {
                    escaped(character)
                } else {
                    character.to_string()
                }
            })
            .collect()
    })
}

fn escaped(character: char) -> String {
    character
        .encode_utf16(&mut [0; 2])
        .iter()
        .map(|unit| format!("\\u{unit:04x}"))
        .collect::<Vec<_>>()
        .concat()
}

#[must_use]
pub fn weight(kind: &EventKind) -> Weight {
    match kind {
        EventKind::SessionCreated { .. }
        | EventKind::Listening { .. }
        | EventKind::DeviceDiscovered { .. }
        | EventKind::DeviceConnected { .. }
        | EventKind::ConfirmationRequested { .. }
        | EventKind::ReaderGone { .. }
        | EventKind::BooksAdded { .. }
        | EventKind::ListRead
        | EventKind::ListUnread { .. }
        | EventKind::BooksMarked { .. }
        | EventKind::BooksCompared { .. }
        | EventKind::ReplacementRequested { .. }
        | EventKind::ReplacementSettled { .. }
        | EventKind::BookStarted { .. }
        | EventKind::AttemptEnded {
            reason: AttemptFailure::ReaderLeft,
            ..
        }
        | EventKind::BookFinished {
            outcome: BookOutcome::Sent(Fate::Delivered | Fate::NotSent),
            ..
        } => Weight::Milestone,
        EventKind::Progress {
            index,
            sent,
            length,
        } => Weight::Progress {
            book: *index,
            sent: *sent,
            length: length.get(),
        },
        EventKind::BookFinished {
            outcome: BookOutcome::Sent(Fate::LeftOut { .. }) | BookOutcome::SameNameAs(_),
            ..
        } => Weight::Summary,
        EventKind::AttemptEnded {
            reason: AttemptFailure::Handshake(_),
            ..
        }
        | EventKind::BookFinished { .. }
        | EventKind::SendEnded { .. }
        | EventKind::SessionEnded { .. } => Weight::Error,
    }
}
