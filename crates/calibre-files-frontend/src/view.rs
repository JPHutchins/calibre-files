// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::Ipv4Addr;

use calibre_files_core::{
    Address, BookFile, BookLength, BookOutcome, BookReport, DeviceIdentity, DiscoveryStatus, Fate,
    SessionReport,
};
use serde::{Deserialize, Serialize};

use crate::boundary::{Answer, Question};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct View {
    pub run: Run,
    /// `None` before it listens, and again once the run has ended.
    pub listening: Option<Listening>,
    pub reader: Reader,
    pub books: Box<[Book]>,
    pub confirmation: Confirming,
    /// Of the reader's other versions of the books, or of all that it has when that isn't known.
    pub replacement: Confirming,
}

impl View {
    #[must_use]
    pub fn asking(&self) -> Option<&Question> {
        [&self.confirmation, &self.replacement]
            .into_iter()
            .find_map(|confirming| match confirming {
                Confirming::Asking(question) => Some(question),
                Confirming::NotAsked | Confirming::Answered(_) | Confirming::Unanswered => None,
            })
    }

    /// The books are being checked or read, so no reader can connect yet. False once the run has
    /// ended, however it did: every book is finished then.
    #[must_use]
    pub fn reading(&self) -> bool {
        self.listening.is_none()
            && self
                .books
                .iter()
                .any(|book| !matches!(book.state, BookState::Finished { .. }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Run {
    Underway,
    Ended,
    /// The user had asked for a stop, even if that isn't what ended it.
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listening {
    pub port: u16,
    pub addresses: Box<[Address]>,
    pub discovery: DiscoveryStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reader {
    Unheard,
    /// A reader made itself known without connecting.
    Heard {
        from: Ipv4Addr,
    },
    Connected {
        from: Ipv4Addr,
        identity: DeviceIdentity,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Book {
    pub file: BookFile,
    pub state: BookState,
    /// By the reader's own list; `None` when the book isn't on it, or wasn't compared.
    pub on_reader: Option<OnReader>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnReader {
    Same,
    Different,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BookState {
    Waiting,
    Sending {
        sent: u64,
        length: BookLength,
    },
    Finished {
        outcome: BookOutcome,
        /// `None` when the book was never announced.
        length: Option<BookLength>,
    },
}

impl BookState {
    pub(crate) fn finished(&self, outcome: BookOutcome) -> Self {
        Self::Finished {
            outcome,
            length: self.length(),
        }
    }

    #[must_use]
    pub fn length(&self) -> Option<BookLength> {
        match self {
            Self::Waiting => None,
            Self::Sending { length, .. } => Some(*length),
            Self::Finished { length, .. } => *length,
        }
    }
}

/// Each question is put once per run, however often a reader asks to be confirmed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Confirming {
    NotAsked,
    Asking(Question),
    Answered(Answer),
    /// The time to answer ran out, or the run ended first. A stop closes only the question about
    /// the reader's books.
    Unanswered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Delivered {
    Every,
    Some,
    None,
}

impl Delivered {
    #[must_use]
    pub fn of(report: &SessionReport) -> Self {
        match (
            report.books.iter().filter(|book| delivered(book)).count(),
            report.books.len(),
        ) {
            (0, _) => Self::None,
            (count, all) if count == all => Self::Every,
            _ => Self::Some,
        }
    }
}

pub(crate) fn delivered(book: &BookReport) -> bool {
    book.outcome == BookOutcome::Sent(Fate::Delivered)
}
