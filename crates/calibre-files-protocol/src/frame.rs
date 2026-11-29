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
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameDecoder(State);

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Prefix(Prefix),
    Body {
        length: FrameLength,
        received: Vec<u8>,
    },
    Failed(FrameError),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Prefix {
    value: u32,
    digits: u8,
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
    /// # use calibre_files_protocol::FrameDecoder;
    /// let fed = FrameDecoder::default().feed(b"7[0, {}]");
    /// let frame = fed.frames.first().cloned().unwrap().unwrap();
    /// assert_eq!(frame.body(), b"[0, {}]");
    /// assert_eq!(frame.length(), 7);
    /// assert_eq!(frame.wire().as_ref(), b"7[0, {}]");
    /// ```
    #[must_use]
    pub fn body(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn length(&self) -> usize {
        self.0.len()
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

impl Default for State {
    fn default() -> Self {
        Self::Prefix(Prefix::default())
    }
}

const MAX_PREFIX_DIGITS: u8 = 6;

impl FrameDecoder {
    /// Decode every frame `input` completes; splitting the input differently never changes the result.
    #[must_use]
    pub fn feed(self, input: &[u8]) -> Fed {
        match self.0 {
            State::Failed(error) => Fed {
                decoder: Self(State::Failed(error)),
                frames: Box::new([]),
            },
            State::Prefix(prefix) => Self::scan(prefix, input, None),
            State::Body { length, received } => Self::fill(length, received, input),
        }
    }

    /// Append to a body that an earlier feed started; the buffer is owned, so it grows in place.
    fn fill(length: FrameLength, mut received: Vec<u8>, input: &[u8]) -> Fed {
        let (taken, rest) = input.split_at(
            length
                .bytes()
                .saturating_sub(received.len())
                .min(input.len()),
        );
        received.extend_from_slice(taken);
        if received.len() == length.bytes() {
            Self::scan(
                Prefix::default(),
                rest,
                Some(Ok(Frame(received.into_boxed_slice()))),
            )
        } else {
            Fed {
                decoder: Self(State::Body { length, received }),
                frames: Box::new([]),
            }
        }
    }

    /// Read prefixes and whole bodies straight from `input`; only a body it ends inside is copied.
    fn scan(prefix: Prefix, input: &[u8], first: Option<Result<Frame, FrameError>>) -> Fed {
        let (frames, states): (Vec<_>, Vec<_>) = iter::successors(
            Some(Scanned {
                cursor: Cursor::Scanning {
                    prefix,
                    rest: input,
                },
                emitted: first,
            }),
            |scanned| match scanned.cursor {
                Cursor::Scanning { prefix, rest } => Some(Self::step(prefix, rest)),
                Cursor::Done(_) => None,
            },
        )
        .map(|scanned| match scanned.cursor {
            Cursor::Done(state) => (scanned.emitted, Some(state)),
            Cursor::Scanning { .. } => (scanned.emitted, None),
        })
        .unzip();
        Fed {
            decoder: Self(states.into_iter().flatten().last().unwrap_or_default()),
            frames: frames.into_iter().flatten().collect(),
        }
    }

    fn step(prefix: Prefix, input: &[u8]) -> Scanned<'_> {
        match input.split_first() {
            None => Scanned::done(State::Prefix(prefix), None),
            Some((&byte, rest)) => match prefix.read(byte) {
                Ok(Read::Digit(prefix)) => Scanned {
                    cursor: Cursor::Scanning { prefix, rest },
                    emitted: None,
                },
                Ok(Read::Open(length)) => match input.split_at_checked(length.bytes()) {
                    Some((body, rest)) => Scanned {
                        cursor: Cursor::Scanning {
                            prefix: Prefix::default(),
                            rest,
                        },
                        emitted: Some(Ok(Frame(body.into()))),
                    },
                    None => Scanned::done(
                        State::Body {
                            length,
                            received: input.to_vec(),
                        },
                        None,
                    ),
                },
                Err(error) => Scanned::done(State::Failed(error), Some(Err(error))),
            },
        }
    }
}

impl FrameLength {
    fn bytes(self) -> usize {
        usize::try_from(self.0).unwrap_or(usize::MAX)
    }
}

/// What one prefix byte did: added a digit, or opened a body of this length.
enum Read {
    Digit(Prefix),
    Open(FrameLength),
}

impl Prefix {
    fn read(self, byte: u8) -> Result<Read, FrameError> {
        match (byte, self.digits) {
            (b'0'..=b'9', MAX_PREFIX_DIGITS) => Err(FrameError::PrefixTooLong {
                digits: MAX_PREFIX_DIGITS.saturating_add(1),
            }),
            (b'0'..=b'9', _) => Ok(Read::Digit(Self {
                value: self
                    .value
                    .saturating_mul(10)
                    .saturating_add(u32::from(byte.saturating_sub(b'0'))),
                digits: self.digits.saturating_add(1),
            })),
            (b'[', 0) => Err(FrameError::EmptyPrefix),
            (b'[', _) => match FrameLength::new(self.value) {
                Some(length) => Ok(Read::Open(length)),
                None if self.value < FrameLength::MIN => {
                    Err(FrameError::TooShort { length: self.value })
                }
                None => Err(FrameError::TooLarge { length: self.value }),
            },
            _ => Err(FrameError::UnexpectedPrefixByte { byte }),
        }
    }
}

/// Where a scan of one input is: still reading from `rest`, or finished in a decoder state.
enum Cursor<'input> {
    Scanning { prefix: Prefix, rest: &'input [u8] },
    Done(State),
}

struct Scanned<'input> {
    cursor: Cursor<'input>,
    emitted: Option<Result<Frame, FrameError>>,
}

impl Scanned<'_> {
    fn done(state: State, emitted: Option<Result<Frame, FrameError>>) -> Self {
        Self {
            cursor: Cursor::Done(state),
            emitted,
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
    fn the_largest_frame_fed_one_byte_at_a_time_decodes() {
        let body: Vec<u8> = iter::once(b'[')
            .chain(iter::repeat_n(b' ', 65534))
            .chain(iter::once(b']'))
            .collect();
        let wire: Vec<u8> = b"65536".iter().chain(&body).copied().collect();
        let (decoder, frames) = wire.iter().fold(
            (FrameDecoder::default(), Vec::new()),
            |(decoder, frames), byte| {
                let fed = decoder.feed(core::slice::from_ref(byte));
                (fed.decoder, frames.into_iter().chain(fed.frames).collect())
            },
        );
        assert_eq!(decoder, FrameDecoder::default());
        assert_eq!(frames, [Ok(Frame(body.into_boxed_slice()))]);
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
