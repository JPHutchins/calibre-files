// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// Book text that is safe to display: NFC, no control characters, at most [`Text::MAX_CHARS`].
///
/// Whitespace controls become spaces; every other control character, `ESC` included, and every
/// bidirectional formatting character is dropped.
///
/// ```
/// use calibre_files_book::Text;
///
/// assert_eq!(Text::sanitized("e\u{301}\tA\u{1b}[31m\u{85}B").0.as_str(), "é A[31m B");
/// assert_eq!(Text::sanitized("a\u{202e}b\u{2066}c\u{200f}").0.as_str(), "abc");
/// assert_eq!(Text::sanitized("e\u{200e}\u{301}").0.as_str(), "é");
/// let deserialized: Text = serde_json::from_str("\"\\u001b[31mx\\u202e\"").unwrap();
/// assert_eq!(deserialized.as_str(), "[31mx");
/// assert_eq!(Text::sanitized(&"x".repeat(Text::MAX_CHARS + 1)).1, Some(Text::MAX_CHARS + 1));
/// assert_eq!(Text::sanitized(&"x".repeat(Text::MAX_CHARS)).1, None);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", from = "String")]
pub struct Text(Box<str>);

impl Text {
    pub const MAX_CHARS: usize = 1024;
    const BIDI_CONTROLS: [char; 12] = [
        '\u{61c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}',
        '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ];

    /// The sanitized text, and its length in chars before the cap when the cap cut it short.
    #[must_use]
    pub fn sanitized(raw: &str) -> (Self, Option<usize>) {
        let clean: String = raw.chars().filter_map(Self::displayable).nfc().collect();
        match clean.char_indices().nth(Self::MAX_CHARS) {
            Some((cut, _)) => (
                Self(clean.get(..cut).unwrap_or_default().into()),
                Some(clean.chars().count()),
            ),
            None => (Self(clean.into()), None),
        }
    }

    fn displayable(character: char) -> Option<char> {
        match character {
            _ if character.is_control() && character.is_whitespace() => Some(' '),
            _ if character.is_control() || Self::BIDI_CONTROLS.contains(&character) => None,
            _ => Some(character),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for Text {
    fn from(raw: String) -> Self {
        Self::sanitized(&raw).0
    }
}

impl From<Text> for String {
    fn from(text: Text) -> Self {
        text.0.into()
    }
}

impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
