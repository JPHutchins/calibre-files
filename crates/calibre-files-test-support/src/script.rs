// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderScript {
    pub device_name: Box<str>,
    pub version: Box<str>,
    pub password: Option<Box<str>>,
    pub accepted_extensions: Box<[Box<str>]>,
    /// By lpath.
    pub refused: Box<[Box<str>]>,
    /// The empty `OK` a reconnecting KOReader still owes.
    pub opens_with_stale_reply: bool,
    /// Answers `SEND_BOOK`, then holds the link without reading the book.
    pub stalls_on_book: Option<Duration>,
    /// Answers `SEND_BOOK`, waits, then reads the book.
    pub pauses_on_book: Option<Duration>,
    pub trickles_on_book: Option<Trickle>,
    /// Leaves the eject unanswered this long, then closes.
    pub holds_eject: Option<Duration>,
}

/// `gap` comes before each piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trickle {
    pub piece: usize,
    pub gap: Duration,
}

impl Default for ReaderScript {
    fn default() -> Self {
        use calibre_files_frontend::KOREADER_EXTENSIONS;

        Self {
            device_name: "KOReader (Linux)".into(),
            version: "v2026.07.1".into(),
            password: None,
            accepted_extensions: KOREADER_EXTENSIONS
                .iter()
                .map(|&extension| extension.into())
                .collect(),
            refused: Box::new([]),
            opens_with_stale_reply: false,
            stalls_on_book: None,
            pauses_on_book: None,
            trickles_on_book: None,
            holds_eject: None,
        }
    }
}
