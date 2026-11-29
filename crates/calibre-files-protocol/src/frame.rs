// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::iter;

use serde::{Deserialize, Serialize};

/// One control message's body, the JSON array that follows its decimal length prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame(Box<[u8]>);

/// A body length the decoder accepts: room for `[]`, and no more than 64 KiB.
///
/// ```
/// use calibre_files_protocol::FrameLength;
///
/// assert_eq!(FrameLength::MAX, 64 * 1024);
/// assert!(FrameLength::new(2).is_some());
/// assert!(FrameLength::new(1).is_none());
/// assert!(FrameLength::new(FrameLength::MAX + 1).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FrameLength(u32);

/// The first way the peer's byte stream stopped being frames; decoding stops there for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FrameError {
    /// ```
    /// # use calibre_files_protocol::{FrameDecoder, FrameError};
    /// let fed = FrameDecoder::default().feed(b"1x");
    /// assert_eq!(fed.frames.as_ref(), [Err(FrameError::UnexpectedPrefixByte { byte: b'x' })]);
    /// ```
    UnexpectedPrefixByte { byte: u8 },
    /// ```
    /// # use calibre_files_protocol::{FrameDecoder, FrameError};
    /// let fed = FrameDecoder::default().feed(b"[0, {}]");
    /// assert_eq!(fed.frames.as_ref(), [Err(FrameError::EmptyPrefix)]);
    /// ```
    EmptyPrefix,
    /// Raised on the seventh digit, without waiting for the rest of the prefix.
    ///
    /// ```
    /// # use calibre_files_protocol::{FrameDecoder, FrameError};
    /// assert!(FrameDecoder::default().feed(b"000006").frames.is_empty());
    /// let fed = FrameDecoder::default().feed(b"0000006");
    /// assert_eq!(fed.frames.as_ref(), [Err(FrameError::PrefixTooLong { digits: 7 })]);
    /// ```
    PrefixTooLong { digits: u8 },
    /// ```
    /// # use calibre_files_protocol::{FrameDecoder, FrameError};
    /// let fed = FrameDecoder::default().feed(b"1[");
    /// assert_eq!(fed.frames.as_ref(), [Err(FrameError::TooShort { length: 1 })]);
    /// ```
    TooShort { length: u32 },
    /// ```
    /// # use calibre_files_protocol::{FrameDecoder, FrameError, FrameLength};
    /// let fed = FrameDecoder::default().feed(b"65537[");
    /// assert_eq!(fed.frames.as_ref(), [Err(FrameError::TooLarge { length: FrameLength::MAX + 1 })]);
    /// ```
    TooLarge { length: u32 },
}

/// The incremental frame decoder: feed it the peer's bytes however they were split.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameDecoder {
    Prefix {
        value: u32,
        digits: u8,
    },
    Body {
        length: FrameLength,
        received: Box<[u8]>,
    },
    Failed(FrameError),
}

/// What one [`FrameDecoder::feed`] produced: the decoder to feed next, and each frame or error in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fed {
    pub decoder: FrameDecoder,
    pub frames: Box<[Result<Frame, FrameError>]>,
}

impl FrameLength {
    pub const MIN: u32 = 2;
    pub const MAX: u32 = 64 * 1024;

    #[must_use]
    pub fn new(length: u32) -> Option<Self> {
        (Self::MIN..=Self::MAX)
            .contains(&length)
            .then_some(Self(length))
    }

    #[must_use]
    pub fn get(self) -> u32 {
        self.0
    }
}

impl Frame {
    /// ```
    /// # use calibre_files_protocol::{FrameDecoder, FrameLength};
    /// let fed = FrameDecoder::default().feed(b"7[0, {}]");
    /// let frame = fed.frames.first().cloned().unwrap().unwrap();
    /// assert_eq!(frame.body(), b"[0, {}]");
    /// assert_eq!(frame.length(), FrameLength::new(7).unwrap());
    /// assert_eq!(frame.wire().as_ref(), b"7[0, {}]");
    /// ```
    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn length(&self) -> FrameLength {
        FrameLength(u32::try_from(self.0.len()).unwrap_or(u32::MAX))
    }

    /// The prefixed bytes as they go on the wire.
    #[must_use]
    pub fn wire(&self) -> Box<[u8]> {
        self.0
            .len()
            .to_string()
            .bytes()
            .chain(self.0.iter().copied())
            .collect()
    }

    pub(crate) fn encode<T: Serialize>(message: &T) -> Result<Self, serde_json::Error> {
        serde_json::to_vec(message).map(|body| Self(body.into_boxed_slice()))
    }
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::Prefix {
            value: 0,
            digits: 0,
        }
    }
}

const MAX_PREFIX_DIGITS: u8 = 6;

impl FrameDecoder {
    /// Decode every frame `input` completes; splitting the input differently never changes the result.
    #[must_use]
    pub fn feed(self, input: &[u8]) -> Fed {
        let steps: Box<[Step<'_>]> = iter::successors(
            Some(Step {
                decoder: self,
                rest: input,
                emitted: None,
            }),
            |step| {
                (!step.rest.is_empty() && !matches!(step.decoder, Self::Failed(_)))
                    .then(|| step.decoder.clone().step(step.rest))
            },
        )
        .collect();
        Fed {
            decoder: steps
                .last()
                .map_or_else(Self::default, |step| step.decoder.clone()),
            frames: steps.into_iter().filter_map(|step| step.emitted).collect(),
        }
    }

    fn step(self, input: &[u8]) -> Step<'_> {
        match (self, input.split_first()) {
            (decoder, None) => Step::idle(decoder, input),
            (Self::Prefix { value, digits }, Some((&byte, rest))) => {
                Step::from_prefix(Self::prefix_byte(value, digits, byte), input, rest)
            }
            (Self::Body { length, received }, Some(_)) => {
                Self::body_bytes(length, &received, input)
            }
            (failed @ Self::Failed(_), Some(_)) => Step::idle(failed, input),
        }
    }

    fn prefix_byte(value: u32, digits: u8, byte: u8) -> Result<Self, FrameError> {
        match (byte, digits) {
            (b'0'..=b'9', MAX_PREFIX_DIGITS) => Err(FrameError::PrefixTooLong {
                digits: MAX_PREFIX_DIGITS.saturating_add(1),
            }),
            (b'0'..=b'9', _) => Ok(Self::Prefix {
                value: value
                    .saturating_mul(10)
                    .saturating_add(u32::from(byte.saturating_sub(b'0'))),
                digits: digits.saturating_add(1),
            }),
            (b'[', 0) => Err(FrameError::EmptyPrefix),
            (b'[', _) => Self::open_body(value),
            _ => Err(FrameError::UnexpectedPrefixByte { byte }),
        }
    }

    fn open_body(value: u32) -> Result<Self, FrameError> {
        match FrameLength::new(value) {
            Some(length) => Ok(Self::Body {
                length,
                received: Box::new(*b"["),
            }),
            None if value < FrameLength::MIN => Err(FrameError::TooShort { length: value }),
            None => Err(FrameError::TooLarge { length: value }),
        }
    }

    fn body_bytes<'input>(
        length: FrameLength,
        received: &[u8],
        input: &'input [u8],
    ) -> Step<'input> {
        let (taken, rest) = input.split_at(
            usize::try_from(length.get())
                .unwrap_or(usize::MAX)
                .saturating_sub(received.len())
                .min(input.len()),
        );
        let body: Box<[u8]> = received.iter().chain(taken).copied().collect();
        if body.len() == usize::try_from(length.get()).unwrap_or(usize::MAX) {
            Step {
                decoder: Self::default(),
                rest,
                emitted: Some(Ok(Frame(body))),
            }
        } else {
            Step::idle(
                Self::Body {
                    length,
                    received: body,
                },
                rest,
            )
        }
    }
}

struct Step<'input> {
    decoder: FrameDecoder,
    rest: &'input [u8],
    emitted: Option<Result<Frame, FrameError>>,
}

impl<'input> Step<'input> {
    fn idle(decoder: FrameDecoder, rest: &'input [u8]) -> Self {
        Self {
            decoder,
            rest,
            emitted: None,
        }
    }

    fn from_prefix(
        next: Result<FrameDecoder, FrameError>,
        input: &'input [u8],
        rest: &'input [u8],
    ) -> Self {
        match next {
            Ok(decoder) => Self::idle(decoder, rest),
            Err(error) => Self {
                decoder: FrameDecoder::Failed(error),
                rest: input,
                emitted: Some(Err(error)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bodies(fed: &Fed) -> Vec<&[u8]> {
        fed.frames
            .iter()
            .map(|frame| frame.as_ref().unwrap().body())
            .collect()
    }

    #[test]
    fn two_frames_in_one_read_both_decode() {
        let fed = FrameDecoder::default().feed(b"7[0, {}]6[0,{}]");
        assert_eq!(bodies(&fed), [&b"[0, {}]"[..], b"[0,{}]"]);
        assert_eq!(fed.decoder, FrameDecoder::default());
    }

    #[test]
    fn a_frame_split_inside_its_body_completes_on_the_next_feed() {
        let first = FrameDecoder::default().feed(b"7[0, ");
        assert!(first.frames.is_empty());
        let second = first.decoder.feed(b"{}]");
        assert_eq!(bodies(&second), [&b"[0, {}]"[..]]);
    }

    #[test]
    fn a_failed_decoder_absorbs_everything_after() {
        let failed = FrameDecoder::default().feed(b"x7[0, {}]");
        assert_eq!(
            failed.frames.as_ref(),
            [Err(FrameError::UnexpectedPrefixByte { byte: b'x' })]
        );
        let after = failed.decoder.clone().feed(b"7[0, {}]");
        assert!(after.frames.is_empty());
        assert_eq!(after.decoder, failed.decoder);
    }

    #[test]
    fn frames_before_an_error_are_kept() {
        let fed = FrameDecoder::default().feed(b"2[]x");
        assert_eq!(fed.frames.len(), 2);
        assert_eq!(fed.frames.first().cloned().unwrap().unwrap().body(), b"[]");
    }

    #[test]
    fn the_largest_frame_decodes() {
        let body: Vec<u8> = iter::once(b'[')
            .chain(iter::repeat_n(b' ', 65534))
            .chain(iter::once(b']'))
            .collect();
        let wire: Vec<u8> = b"65536".iter().chain(&body).copied().collect();
        let fed = FrameDecoder::default().feed(&wire);
        assert_eq!(bodies(&fed), [&body[..]]);
    }
}
