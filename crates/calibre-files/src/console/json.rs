// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! `--format json`: one JSON object per line, each the core's own typed event, then a summary.

use calibre_files_core::{Event, InvalidInputs, SessionReport, StartSendError};
use serde::Serialize;

use crate::exit::Exit;

/// How the run ended, as the summary carries it.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending<'a> {
    Report(&'a SessionReport),
    Error(&'a StartSendError),
    Invalid(&'a InvalidInputs),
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
