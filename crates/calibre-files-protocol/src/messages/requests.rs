// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::{Serialize, Serializer};

use super::{BookLength, Empty, FreeSpaceBarrier, Opcode, WireMetadata};
use crate::{Frame, Lpath};

/// The calibre version calibre-files advertises: the one every recorded session ran against,
/// and at least 4.18.0, below which the reader reports refusals only on its own screen.
///
/// ```
/// use calibre_files_protocol::CALIBRE_VERSION;
///
/// assert_eq!(serde_json::to_string(&CALIBRE_VERSION).unwrap(), "[9,17,0]");
/// assert!(CALIBRE_VERSION >= calibre_files_protocol::CalibreVersion::new(4, 18, 0));
/// ```
pub const CALIBRE_VERSION: CalibreVersion = CalibreVersion([9, 17, 0]);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct CalibreVersion([u16; 3]);

/// ```
/// use calibre_files_protocol::Challenge;
///
/// assert!(Challenge::new("1234567890").is_some());
/// assert!(Challenge::new("").is_none());
/// assert!(Challenge::new("12 34").is_none());
/// assert!(Challenge::new(&"1".repeat(Challenge::MAX_BYTES + 1)).is_none());
/// assert_eq!(format!("{:?}", Challenge::new("1234567890").unwrap()), "Challenge(..)");
/// ```
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Challenge(Box<str>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingBook {
    pub lpath: Lpath,
    pub length: BookLength,
    pub metadata: WireMetadata,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    GetInitializationInfo {
        password_challenge: Option<Challenge>,
    },
    GetDeviceInformation,
    GetBookCount,
    SendBook {
        book: OutgoingBook,
        this_book: u32,
        total_books: u32,
    },
    FreeSpace,
    Keepalive,
    Eject(Eject),
    PasswordRejected,
}

/// Exists only once the reader has answered the `FREE_SPACE` barrier, or while no book bytes have
/// gone out at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Eject(());

impl CalibreVersion {
    #[must_use]
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self([major, minor, patch])
    }
}

impl Challenge {
    pub const MAX_BYTES: usize = 64;

    #[must_use]
    pub fn new(challenge: &str) -> Option<Self> {
        ((1..=Self::MAX_BYTES).contains(&challenge.len())
            && challenge.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| Self(challenge.into()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Debug for Challenge {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("Challenge(..)")
    }
}

impl Eject {
    pub(crate) fn after(_answered: FreeSpaceBarrier) -> Self {
        Self(())
    }

    pub(crate) fn before_books(_nothing_written: crate::session::NoBookBytes) -> Self {
        Self(())
    }
}

impl Request {
    pub(crate) fn opcode(&self) -> Opcode {
        match self {
            Self::GetInitializationInfo { .. } => Opcode::GetInitializationInfo,
            Self::GetDeviceInformation => Opcode::GetDeviceInformation,
            Self::GetBookCount => Opcode::GetBookCount,
            Self::SendBook { .. } => Opcode::SendBook,
            Self::FreeSpace => Opcode::FreeSpace,
            Self::Keepalive | Self::Eject(_) => Opcode::Noop,
            Self::PasswordRejected => Opcode::DisplayMessage,
        }
    }

    pub(crate) fn encode(&self) -> Result<Frame, serde_json::Error> {
        Frame::encode(self)
    }
}

impl Serialize for Request {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::GetInitializationInfo { password_challenge } => (
                self.opcode(),
                InitializationInfoArgs {
                    calibre_version: CALIBRE_VERSION,
                    password_challenge: password_challenge.as_ref(),
                },
            )
                .serialize(serializer),
            Self::GetDeviceInformation | Self::FreeSpace | Self::Keepalive => {
                (self.opcode(), Empty {}).serialize(serializer)
            }
            Self::GetBookCount => (
                self.opcode(),
                BookCountArgs {
                    can_stream: AlwaysTrue,
                    can_scan: AlwaysTrue,
                    will_use_cached_metadata: AlwaysTrue,
                    supports_sync: false,
                    can_support_book_format_sync: AlwaysTrue,
                },
            )
                .serialize(serializer),
            Self::SendBook {
                book,
                this_book,
                total_books,
            } => (
                self.opcode(),
                SendBookArgs::of(book, *this_book, *total_books),
            )
                .serialize(serializer),
            Self::Eject(_) => (
                self.opcode(),
                EjectArgs {
                    ejecting: AlwaysTrue,
                },
            )
                .serialize(serializer),
            Self::PasswordRejected => (
                self.opcode(),
                DisplayMessageArgs {
                    message_kind: PASSWORD_ERROR,
                    message: "Invalid password",
                },
            )
                .serialize(serializer),
        }
    }
}

/// calibre's `MESSAGE_PASSWORD_ERROR`, which the reader reports as an invalid password.
const PASSWORD_ERROR: u8 = 1;

#[derive(Serialize)]
struct InitializationInfoArgs<'a> {
    calibre_version: CalibreVersion,
    #[serde(rename = "passwordChallenge", skip_serializing_if = "Option::is_none")]
    password_challenge: Option<&'a Challenge>,
}

/// calibre's own, so that the reader answers as it does calibre.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BookCountArgs {
    can_stream: AlwaysTrue,
    can_scan: AlwaysTrue,
    will_use_cached_metadata: AlwaysTrue,
    supports_sync: bool,
    can_support_book_format_sync: AlwaysTrue,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SendBookArgs<'a> {
    lpath: &'a Lpath,
    length: BookLength,
    this_book: u32,
    total_books: u32,
    will_stream_books: AlwaysTrue,
    will_stream_binary: AlwaysTrue,
    wants_send_ok_to_sendbook: AlwaysTrue,
    can_support_lpath_changes: AlwaysTrue,
    metadata: SendBookMetadata<'a>,
}

/// The ten fields the reader keeps in `.metadata.calibre`; lpath and size come from the `SEND_BOOK`
/// itself, so they can't disagree with it.
#[derive(Serialize)]
struct SendBookMetadata<'a> {
    uuid: super::BookUuid,
    lpath: &'a Lpath,
    last_modified: &'a super::Timestamp,
    size: BookLength,
    title: &'a super::WireText,
    authors: &'a super::Authors,
    author_sort: &'a super::WireText,
    tags: [(); 0],
    series: Option<&'a super::WireText>,
    series_index: Option<super::SeriesIndex>,
}

#[derive(Serialize)]
struct EjectArgs {
    ejecting: AlwaysTrue,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DisplayMessageArgs {
    message_kind: u8,
    message: &'static str,
}

struct AlwaysTrue;

impl Serialize for AlwaysTrue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(true)
    }
}

impl<'a> SendBookArgs<'a> {
    fn of(book: &'a OutgoingBook, this_book: u32, total_books: u32) -> Self {
        Self {
            lpath: &book.lpath,
            length: book.length,
            this_book,
            total_books,
            will_stream_books: AlwaysTrue,
            will_stream_binary: AlwaysTrue,
            wants_send_ok_to_sendbook: AlwaysTrue,
            can_support_lpath_changes: AlwaysTrue,
            metadata: SendBookMetadata {
                uuid: book.metadata.uuid,
                lpath: &book.lpath,
                last_modified: &book.metadata.last_modified,
                size: book.length,
                title: &book.metadata.title,
                authors: &book.metadata.authors,
                author_sort: &book.metadata.author_sort,
                tags: [],
                series: book.metadata.series.as_ref().map(|series| &series.name),
                series_index: book.metadata.series.as_ref().map(|series| series.index),
            },
        }
    }
}
