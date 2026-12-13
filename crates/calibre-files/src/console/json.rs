// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! `--format json`: one JSON object per line, each the core's own typed event, then a summary.

use calibre_files_core::{
    AttemptFailure, BookOutcome, Event, EventKind, Fate, InvalidInputs, SessionReport,
    StartSendError,
};
use serde::Serialize;

use super::Weight;
use crate::exit::Exit;

/// How the run ended, as the summary carries it.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending<'a> {
    Report(&'a SessionReport),
    Error(&'a StartSendError),
    Invalid(&'a InvalidInputs),
}

impl<'a> From<&'a calibre_files_frontend::Ending> for Ending<'a> {
    fn from(ending: &'a calibre_files_frontend::Ending) -> Self {
        match ending {
            calibre_files_frontend::Ending::Report(report) => Self::Report(report),
            calibre_files_frontend::Ending::Refused(error) => Self::Error(error),
            calibre_files_frontend::Ending::Invalid(inputs) => Self::Invalid(inputs),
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

fn line<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    serde_json::to_string(value)
}

/// How much an event matters, which decides whether its line is shown.
#[must_use]
pub fn weight(kind: &EventKind) -> Weight {
    match kind {
        EventKind::Listening { .. }
        | EventKind::DeviceDiscovered { .. }
        | EventKind::DeviceConnected { .. }
        | EventKind::ConfirmationRequested { .. }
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
        EventKind::AttemptEnded {
            reason: AttemptFailure::Handshake(_),
            ..
        }
        | EventKind::BookFinished { .. }
        | EventKind::SessionEnded { .. } => Weight::Error,
    }
}
