// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod keyed;
mod metadata;
mod opcode;
mod replies;
mod requests;

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize, Serializer};

use crate::Frame;

pub use keyed::KeyedSlice;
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

/// A decoded peer message, and the names of the fields it carried that no type here knows.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded<T> {
    pub message: T,
    pub ignored: IgnoredFields,
}

/// Unknown fields a peer message carried: the first [`IgnoredFields::MAX_NAMES`] paths, each
/// sanitized and capped, and how many there were in all. Their values are never kept.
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

/// An unknown field's path, as printable ASCII of at most [`FieldName::MAX_BYTES`] bytes.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct FieldName(Box<str>);

/// A peer's reply: `OK` with the payload its request implies, or `ERROR`.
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
    /// The payload doesn't fit the type its opcode and request imply.
    Payload(JsonFault),
}

/// Where `serde_json` gave up, without its message text.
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

/// Decode a reply against the payload its request implies.
///
/// # Errors
///
/// When the frame is not `[0, T]` or `[20, ErrorReply]`.
pub fn decode_answer<T: DeserializeOwned>(
    frame: &Frame,
) -> Result<Decoded<Answer<T>>, DecodeError> {
    match opcode_of(frame)? {
        0 => decode_payload::<T>(frame).map(|decoded| decoded.map(Answer::Ok)),
        20 => decode_payload::<ErrorReply>(frame).map(|decoded| decoded.map(Answer::Error)),
        found => Err(DecodeError::UnexpectedOpcode { found }),
    }
}

/// Decode a message the peer sends unprompted, such as its parting `NOOP`.
///
/// # Errors
///
/// When the frame is not `[expected, T]`.
pub fn decode_unprompted<T: DeserializeOwned>(
    frame: &Frame,
    expected: Opcode,
) -> Result<Decoded<T>, DecodeError> {
    match opcode_of(frame)? {
        found if found == u8::from(expected) => decode_payload::<T>(frame),
        found => Err(DecodeError::UnexpectedOpcode { found }),
    }
}

/// The opcode heading a frame, or why there is none.
///
/// # Errors
///
/// When the frame is not a two-element JSON array headed by an opcode number.
pub fn opcode_of(frame: &Frame) -> Result<u8, DecodeError> {
    serde_json::from_slice::<(u8, IgnoredAny)>(frame.body())
        .map(|(opcode, _)| opcode)
        .map_err(|error| DecodeError::NotAMessage(JsonFault::from(&error)))
}

fn decode_payload<T: DeserializeOwned>(frame: &Frame) -> Result<Decoded<T>, DecodeError> {
    let mut ignored = IgnoredFields::default();
    let mut deserializer = serde_json::Deserializer::from_slice(frame.body());
    serde_ignored::deserialize(&mut deserializer, |path| ignored.push(&path.to_string()))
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
