// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

/// A string exactly as the peer sent it; it reaches users and logs only as [`DeviceText`].
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PeerText(Box<str>);

/// Device-sent text that is safe to display: NFC, no control or format characters, at most
/// [`DeviceText::MAX_CHARS`].
///
/// Terminal escape sequences are dropped whole, up to [`DeviceText::MAX_SEQUENCE_CHARS`] each:
/// control sequences (`ESC [` or C1 `CSI`, through the final byte), command strings (OSC, DCS,
/// SOS, PM and APC, in `ESC` or C1 form, through `BEL` or `ST`) and other `ESC` sequences
/// (intermediate bytes, then a final byte); a character that can't continue a sequence ends it
/// and is shown. Then
/// whitespace controls become spaces; every other control character and every format character
/// (bidirectional isolates and overrides, zero-width characters) is dropped.
///
/// ```
/// use calibre_files_protocol::{DeviceText, PeerText};
///
/// let shown = |raw: &str| DeviceText::from(&PeerText::from(raw)).as_str().to_owned();
/// assert_eq!(shown("Can't receive file 1/1: \u{2066}\u{2066}\u{2068}..\u{2069}/\u{2069}escape.epub\u{2069}\nInvalid file name"),
///     "Can't receive file 1/1: ../escape.epub Invalid file name");
/// assert_eq!(shown("e\u{301}\u{1b}[31m\u{9b}K\u{200b}O\u{feff}"), "éO");
/// assert_eq!(shown("a\u{1b}[1;31mred\u{1b}[0m b\u{1b}7"), "ared b");
/// assert_eq!(shown("\u{1b}]8;;https://x\u{7}link\u{1b}]8;;\u{1b}\\ \u{9d}0;title\u{9c}done"), "link done");
/// assert_eq!(shown("ok\u{1b}[31"), "ok");
/// assert_eq!(shown("ok\u{1b}]0;unterminated"), "ok");
/// assert_eq!(shown("ok\u{1b}[31\u{e9}"), "oké");
/// assert_eq!(shown("busy\u{1b}(B\u{1b}[m"), "busy");
/// assert_eq!(shown("\u{1b}\u{1b}[31mred"), "red");
/// assert_eq!(shown("a\u{1b}\nb"), "a b");
/// assert_eq!(shown("ok\u{1b}Pq#0;2;0;0;0\u{1b}\\ \u{9f}app\u{9c}"), "ok ");
/// assert_eq!(shown(&format!("\u{1b}]{}tail", "a".repeat(DeviceText::MAX_SEQUENCE_CHARS))), "tail");
/// assert_eq!(shown(&"x".repeat(DeviceText::MAX_CHARS + 1)).chars().count(), DeviceText::MAX_CHARS);
/// let deserialized: DeviceText = serde_json::from_str("\"\\u001b[31mred\\u202e\\n!\"").unwrap();
/// assert_eq!(deserialized.as_str(), "red !");
/// assert_eq!(DeviceText::default().as_str(), "");
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "PeerText")]
pub struct DeviceText(Box<str>);

/// Where the sanitizer is within a terminal escape sequence, with how far into its body.
#[derive(Clone, Copy)]
enum Escape {
    Text,
    Introduced,
    Intermediate(usize),
    ControlSequence(usize),
    CommandString(usize),
    Terminating,
}

impl DeviceText {
    pub const MAX_CHARS: usize = 256;
    pub const MAX_SEQUENCE_CHARS: usize = 256;
    const FORMAT_CHARACTERS: [RangeInclusive<char>; 21] = [
        '\u{ad}'..='\u{ad}',
        '\u{600}'..='\u{605}',
        '\u{61c}'..='\u{61c}',
        '\u{6dd}'..='\u{6dd}',
        '\u{70f}'..='\u{70f}',
        '\u{890}'..='\u{891}',
        '\u{8e2}'..='\u{8e2}',
        '\u{180e}'..='\u{180e}',
        '\u{200b}'..='\u{200f}',
        '\u{202a}'..='\u{202e}',
        '\u{2060}'..='\u{2064}',
        '\u{2066}'..='\u{206f}',
        '\u{feff}'..='\u{feff}',
        '\u{fff9}'..='\u{fffb}',
        '\u{110bd}'..='\u{110bd}',
        '\u{110cd}'..='\u{110cd}',
        '\u{13430}'..='\u{1343f}',
        '\u{1bca0}'..='\u{1bca3}',
        '\u{1d173}'..='\u{1d17a}',
        '\u{e0001}'..='\u{e0001}',
        '\u{e0020}'..='\u{e007f}',
    ];

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn unescaped(escape: Escape, character: char) -> (Escape, Option<char>) {
        match (escape, character) {
            (Escape::Text, '\u{1b}') => (Escape::Introduced, None),
            (Escape::Text, '\u{9b}') | (Escape::Introduced, '[') => {
                (Escape::ControlSequence(0), None)
            }
            (Escape::Text, '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}')
            | (Escape::Introduced, ']' | 'P' | 'X' | '^' | '_') => (Escape::CommandString(0), None),
            (Escape::Text, _) => (Escape::Text, Some(character)),
            (
                Escape::Intermediate(length)
                | Escape::ControlSequence(length)
                | Escape::CommandString(length),
                _,
            ) if length >= Self::MAX_SEQUENCE_CHARS => Self::unescaped(Escape::Text, character),
            (Escape::Introduced, '\u{20}'..='\u{2f}') => (Escape::Intermediate(1), None),
            (Escape::Intermediate(length), '\u{20}'..='\u{2f}') => {
                (Escape::Intermediate(length.saturating_add(1)), None)
            }
            (Escape::Introduced | Escape::Intermediate(_), '\u{30}'..='\u{7e}')
            | (Escape::Terminating, '\\')
            | (Escape::ControlSequence(_), '\u{40}'..='\u{7e}')
            | (Escape::CommandString(_), '\u{7}' | '\u{9c}') => (Escape::Text, None),
            (Escape::ControlSequence(length), '\u{20}'..='\u{3f}') => {
                (Escape::ControlSequence(length.saturating_add(1)), None)
            }
            (Escape::Introduced | Escape::Intermediate(_) | Escape::ControlSequence(_), _) => {
                Self::unescaped(Escape::Text, character)
            }
            (Escape::CommandString(_), '\u{1b}') => (Escape::Terminating, None),
            (Escape::CommandString(length), _) => {
                (Escape::CommandString(length.saturating_add(1)), None)
            }
            (Escape::Terminating, _) => Self::unescaped(Escape::Introduced, character),
        }
    }

    fn displayable(character: char) -> Option<char> {
        match character {
            _ if character.is_control() && character.is_whitespace() => Some(' '),
            _ if character.is_control() || Self::is_format(character) => None,
            _ => Some(character),
        }
    }

    fn is_format(character: char) -> bool {
        Self::FORMAT_CHARACTERS
            .iter()
            .any(|range| range.contains(&character))
    }
}

impl From<&PeerText> for DeviceText {
    fn from(raw: &PeerText) -> Self {
        Self(sanitized(&raw.0).take(Self::MAX_CHARS).collect())
    }
}

impl From<PeerText> for DeviceText {
    fn from(raw: PeerText) -> Self {
        Self::from(&raw)
    }
}

/// `raw` cleaned as [`DeviceText`] is, at any length: for other text from outside, such as a file
/// name.
///
/// ```
/// use calibre_files_protocol::{DeviceText, sanitized};
///
/// assert_eq!(sanitized("Dune\u{1b}[2J\u{9b}31m\n\u{202e}.epub").collect::<String>(), "Dune .epub");
/// assert_eq!(sanitized(&"x".repeat(DeviceText::MAX_CHARS + 1)).count(), DeviceText::MAX_CHARS + 1);
/// ```
pub fn sanitized(raw: &str) -> impl Iterator<Item = char> {
    use unicode_normalization::UnicodeNormalization;

    raw.chars()
        .scan(Escape::Text, |escape, character| {
            let (next, shown) = DeviceText::unescaped(*escape, character);
            *escape = next;
            Some(shown)
        })
        .flatten()
        .filter_map(DeviceText::displayable)
        .nfc()
}

impl From<&str> for PeerText {
    fn from(raw: &str) -> Self {
        Self(raw.into())
    }
}

impl PeerText {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Debug for PeerText {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&DeviceText::from(self), formatter)
    }
}
