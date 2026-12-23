// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod keyed;
mod list;
mod metadata;
mod opcode;
mod replies;
mod requests;

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize, Serializer};

use crate::Frame;

pub use keyed::KeyedSlice;
pub use list::{BookCountReply, ListedBook};
pub use metadata::{
    Authors, BookLength, BookTooLarge, BookUuid, Series, SeriesIndex, Timestamp, WireMetadata,
    WireText, WireTextError,
};
pub use opcode::Opcode;
pub use replies::{
    DeviceInfo, DeviceInformationReply, Empty, ErrorReply, FreeSpaceReply, InitializationInfoReply,
    PasswordHash,
};
pub use requests::{CALIBRE_VERSION, CalibreVersion, Challenge, OutgoingBook};

pub(crate) use replies::FreeSpaceBarrier;
pub(crate) use requests::{Eject, Request};

#[derive(Clone, Debug, PartialEq)]
pub struct Decoded<T> {
    pub message: T,
    pub ignored: IgnoredFields,
}

/// `count` goes on past the [`IgnoredFields::MAX_NAMES`] that are named; the values are never kept.
///
/// ```
/// use calibre_files_protocol::{Empty, IgnoredFields, decode_answer, FrameDecoder};
///
/// let body = br#"[0, {"new": 1, "\u001bx": 2}]"#;
/// let wire = [body.len().to_string().as_bytes(), body].concat();
/// let frame = FrameDecoder::default().feed(&wire).frames.first().cloned().unwrap().unwrap();
/// let ignored = decode_answer::<Empty>(&frame).unwrap().ignored;
/// assert_eq!(ignored.count, 2);
/// assert_eq!(ignored.names.iter().map(|name| name.as_str()).collect::<Vec<_>>(), ["1.new", "1.?x"]);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub struct IgnoredFields {
    pub names: Box<[FieldName]>,
    pub count: u32,
}

/// Printable ASCII, at most [`FieldName::MAX_BYTES`] bytes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct FieldName(Box<str>);

/// `T` is the payload the request implies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer<T> {
    Ok(T),
    Error(ErrorReply),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DecodeError {
    /// The body is not a two-element JSON array headed by an opcode number.
    NotAMessage(JsonFault),
    UnexpectedOpcode {
        found: u8,
    },
    Payload(JsonFault),
}

/// Without `serde_json`'s message text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct JsonFault {
    pub category: JsonCategory,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum JsonCategory {
    Io,
    Syntax,
    Data,
    Eof,
}

/// # Errors
///
/// When the frame is not `[0, T]` or `[20, ErrorReply]`.
pub fn decode_answer<T: DeserializeOwned>(
    frame: &Frame,
) -> Result<Decoded<Answer<T>>, DecodeError> {
    decode_answer_except(frame, &[])
}

pub(crate) fn decode_book_count(
    frame: &Frame,
) -> Result<Decoded<Answer<BookCountReply>>, DecodeError> {
    decode_answer_except(frame, &BookCountReply::UNUSED)
}

pub(crate) fn decode_listed_book(
    frame: &Frame,
) -> Result<Decoded<Answer<ListedBook>>, DecodeError> {
    decode_answer_except(frame, &ListedBook::UNUSED)
}

/// The fields in `unused` don't count as unknown, whatever they hold.
fn decode_answer_except<T: DeserializeOwned>(
    frame: &Frame,
    unused: &[&str],
) -> Result<Decoded<Answer<T>>, DecodeError> {
    match opcode_of(frame)? {
        0 => decode_payload::<T>(frame, unused).map(|decoded| decoded.map(Answer::Ok)),
        20 => decode_payload::<ErrorReply>(frame, &[]).map(|decoded| decoded.map(Answer::Error)),
        found => Err(DecodeError::UnexpectedOpcode { found }),
    }
}

/// Such as the reader's parting `NOOP`.
///
/// # Errors
///
/// When the frame is not `[expected, T]`.
pub fn decode_unprompted<T: DeserializeOwned>(
    frame: &Frame,
    expected: Opcode,
) -> Result<Decoded<T>, DecodeError> {
    match opcode_of(frame)? {
        found if found == u8::from(expected) => decode_payload::<T>(frame, &[]),
        found => Err(DecodeError::UnexpectedOpcode { found }),
    }
}

/// # Errors
///
/// When the frame is not a two-element JSON array headed by an opcode number.
pub fn opcode_of(frame: &Frame) -> Result<u8, DecodeError> {
    serde_json::from_slice::<(u8, IgnoredAny)>(frame.body())
        .map(|(opcode, _)| opcode)
        .map_err(|error| DecodeError::NotAMessage(JsonFault::from(&error)))
}

fn decode_payload<T: DeserializeOwned>(
    frame: &Frame,
    unused: &[&str],
) -> Result<Decoded<T>, DecodeError> {
    let mut ignored = IgnoredFields::default();
    let mut deserializer = serde_json::Deserializer::from_slice(frame.body());
    serde_ignored::deserialize(&mut deserializer, |path| {
        let path = path.to_string();
        if !unused.contains(&path.as_str()) {
            ignored.push(&path);
        }
    })
    .and_then(|(_, message): (u8, T)| deserializer.end().map(|()| message))
    .map(|message| Decoded { message, ignored })
    .map_err(|error| DecodeError::Payload(JsonFault::from(&error)))
}

impl<T> Answer<T> {
    pub(crate) fn opcode(&self) -> Opcode {
        match self {
            Self::Ok(_) => Opcode::Ok,
            Self::Error(_) => Opcode::Error,
        }
    }
}

impl<T> Decoded<T> {
    fn map<U>(self, convert: impl FnOnce(T) -> U) -> Decoded<U> {
        Decoded {
            message: convert(self.message),
            ignored: self.ignored,
        }
    }
}

impl IgnoredFields {
    pub const MAX_NAMES: usize = 8;

    fn push(&mut self, path: &str) {
        if self.names.len() < Self::MAX_NAMES {
            self.names = self
                .names
                .iter()
                .cloned()
                .chain([FieldName::sanitized(path)])
                .collect();
        }
        self.count = self.count.saturating_add(1);
    }

    /// Each name once.
    pub(crate) fn and(&self, later: &Self) -> Self {
        let names = self.names.iter().chain(&later.names);
        Self {
            names: names
                .clone()
                .enumerate()
                .filter(|&(index, name)| !names.clone().take(index).any(|earlier| earlier == name))
                .map(|(_, name)| name.clone())
                .take(Self::MAX_NAMES)
                .collect(),
            count: self.count.saturating_add(later.count),
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

impl FieldName {
    pub const MAX_BYTES: usize = 64;

    fn sanitized(path: &str) -> Self {
        Self(
            path.chars()
                .map(|character| match character {
                    ' '..='~' => character,
                    _ => '?',
                })
                .take(Self::MAX_BYTES)
                .collect(),
        )
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&serde_json::Error> for JsonFault {
    fn from(error: &serde_json::Error) -> Self {
        Self {
            category: match error.classify() {
                serde_json::error::Category::Io => JsonCategory::Io,
                serde_json::error::Category::Syntax => JsonCategory::Syntax,
                serde_json::error::Category::Data => JsonCategory::Data,
                serde_json::error::Category::Eof => JsonCategory::Eof,
            },
            line: error.line(),
            column: error.column(),
        }
    }
}

impl<T: Serialize> Serialize for Answer<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Ok(payload) => (Opcode::Ok, payload).serialize(serializer),
            Self::Error(error) => (Opcode::Error, error).serialize(serializer),
        }
    }
}
