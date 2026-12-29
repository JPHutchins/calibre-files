// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::fmt;

use serde::{Deserialize, Serialize};

/// Relative to the reader's inbox, and safe on every reader filesystem.
///
/// ```
/// use calibre_files_protocol::Lpath;
///
/// let lpath = Lpath::new("Hobbit, The - J. R. R. Tolkien.epub");
/// assert_eq!(lpath.map(String::from), Ok(String::from("Hobbit, The - J. R. R. Tolkien.epub")));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Lpath(Box<str>);

/// `component` counts `/`-separated components from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LpathError {
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// assert_eq!(Lpath::new(""), Err(LpathError::Empty));
    /// ```
    Empty,
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// let longest = format!("{stem}.epub", stem = "a".repeat(Lpath::MAX_BYTES - 5));
    /// assert!(Lpath::new(&longest).is_ok());
    /// assert_eq!(Lpath::new(&format!("a{longest}")), Err(LpathError::TooLong { bytes: Lpath::MAX_BYTES + 1 }));
    /// ```
    TooLong { bytes: usize },
    /// Only printable ASCII is allowed, without the characters FAT and Windows reserve.
    ///
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// assert_eq!(Lpath::new("a\0.epub"), Err(LpathError::ForbiddenByte { offset: 1, byte: 0 }));
    /// assert_eq!(Lpath::new("a\n.epub"), Err(LpathError::ForbiddenByte { offset: 1, byte: b'\n' }));
    /// assert_eq!(Lpath::new("a\x7f.epub"), Err(LpathError::ForbiddenByte { offset: 1, byte: 0x7f }));
    /// assert_eq!(Lpath::new("é.epub"), Err(LpathError::ForbiddenByte { offset: 0, byte: 0xc3 }));
    /// assert_eq!(Lpath::new("a\\b.epub"), Err(LpathError::ForbiddenByte { offset: 1, byte: b'\\' }));
    /// assert_eq!(Lpath::new("C:a.epub"), Err(LpathError::ForbiddenByte { offset: 1, byte: b':' }));
    /// for byte in *b"<>\"|?*" {
    ///     let candidate = format!("a{character}.epub", character = char::from(byte));
    ///     assert_eq!(Lpath::new(&candidate), Err(LpathError::ForbiddenByte { offset: 1, byte }));
    /// }
    /// ```
    ForbiddenByte { offset: usize, byte: u8 },
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// let nested = |directories: usize| format!("{parents}b.epub", parents = "a/".repeat(directories));
    /// assert!(Lpath::new(&nested(Lpath::MAX_COMPONENTS - 1)).is_ok());
    /// assert_eq!(
    ///     Lpath::new(&nested(Lpath::MAX_COMPONENTS)),
    ///     Err(LpathError::TooManyComponents { components: Lpath::MAX_COMPONENTS + 1 }),
    /// );
    /// ```
    TooManyComponents { components: usize },
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// assert_eq!(Lpath::new("/etc/passwd.epub"), Err(LpathError::EmptyComponent { component: 0 }));
    /// assert_eq!(Lpath::new("a//b.epub"), Err(LpathError::EmptyComponent { component: 1 }));
    /// assert_eq!(Lpath::new("a.epub/"), Err(LpathError::EmptyComponent { component: 1 }));
    /// ```
    EmptyComponent { component: usize },
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// assert_eq!(Lpath::new("../escape.epub"), Err(LpathError::LeadingDot { component: 0 }));
    /// assert_eq!(Lpath::new("a/./b.epub"), Err(LpathError::LeadingDot { component: 1 }));
    /// assert_eq!(Lpath::new(".hidden.epub"), Err(LpathError::LeadingDot { component: 0 }));
    /// ```
    LeadingDot { component: usize },
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// assert_eq!(Lpath::new(" a.epub"), Err(LpathError::LeadingSpace { component: 0 }));
    /// ```
    LeadingSpace { component: usize },
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// assert_eq!(Lpath::new("a./b.epub"), Err(LpathError::TrailingDotOrSpace { component: 0 }));
    /// assert_eq!(Lpath::new("a /b.epub"), Err(LpathError::TrailingDotOrSpace { component: 0 }));
    /// assert_eq!(Lpath::new("b.epub "), Err(LpathError::TrailingDotOrSpace { component: 0 }));
    /// ```
    TrailingDotOrSpace { component: usize },
    /// Windows device names.
    ///
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// for name in ["CON", "prn", "Aux", "NUL", "COM0", "com9", "LPT1", "CONIN$", "conout$"] {
    ///     let candidate = format!("{name}.epub");
    ///     assert_eq!(Lpath::new(&candidate), Err(LpathError::ReservedName { component: 0 }));
    /// }
    /// assert_eq!(Lpath::new("NUL.tar.epub"), Err(LpathError::ReservedName { component: 0 }));
    /// assert_eq!(Lpath::new("NUL .epub"), Err(LpathError::ReservedName { component: 0 }));
    /// assert_eq!(Lpath::new("aux/b.epub"), Err(LpathError::ReservedName { component: 0 }));
    /// assert!(Lpath::new("CONSOLE.epub").is_ok());
    /// assert!(Lpath::new("COM10.epub").is_ok());
    /// ```
    ReservedName { component: usize },
    /// ```
    /// # use calibre_files_protocol::{Lpath, LpathError};
    /// assert_eq!(Lpath::new("book"), Err(LpathError::MissingExtension));
    /// assert_eq!(Lpath::new("book.ep-ub"), Err(LpathError::MissingExtension));
    /// assert_eq!(Lpath::new("book.abcdefghi"), Err(LpathError::MissingExtension));
    /// assert!(Lpath::new("book.abcdefgh").is_ok());
    /// assert!(Lpath::new("book.EPUB").is_ok());
    /// ```
    MissingExtension,
}

impl Lpath {
    /// calibre's `MAX_PATH_LEN - (PATH_FUDGE_FACTOR + 37)`; it also caps each component, below FAT's 255.
    ///
    /// ```
    /// use calibre_files_protocol::Lpath;
    ///
    /// assert_eq!(Lpath::MAX_BYTES, 250 - (40 + 37));
    /// assert_eq!(Lpath::MAX_BYTES, 173);
    /// assert!(Lpath::MAX_BYTES < 255);
    /// ```
    pub const MAX_BYTES: usize = 173;
    pub const MAX_COMPONENTS: usize = 8;
    const MAX_EXTENSION_BYTES: usize = 8;
    const FORBIDDEN: &[u8] = b"\\<>:\"|?*";
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0", "COM1", "COM2", "COM3", "COM4",
        "COM5", "COM6", "COM7", "COM8", "COM9", "LPT0", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5",
        "LPT6", "LPT7", "LPT8", "LPT9",
    ];

    /// # Errors
    ///
    /// The first [`LpathError`] rule that `candidate` breaks.
    pub fn new(candidate: &str) -> Result<Self, LpathError> {
        Self::check(candidate).map(|()| Self(candidate.into()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The storage of many readers doesn't tell `A.epub` from `a.epub`.
    ///
    /// ```
    /// # use calibre_files_protocol::Lpath;
    /// let named = |name| Lpath::new(name).unwrap();
    /// assert!(named("Dune - Herbert.epub").is_same_file_as(&named("DUNE - herbert.epub")));
    /// assert!(!named("Dune - Herbert.epub").is_same_file_as(&named("Dune - Herbert.mobi")));
    /// ```
    #[must_use]
    pub fn is_same_file_as(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }

    pub(crate) fn check(candidate: &str) -> Result<(), LpathError> {
        (!candidate.is_empty())
            .then_some(())
            .ok_or(LpathError::Empty)?;
        (candidate.len() <= Self::MAX_BYTES)
            .then_some(())
            .ok_or(LpathError::TooLong {
                bytes: candidate.len(),
            })?;
        candidate
            .bytes()
            .enumerate()
            .find(|&(_, byte)| !Self::is_allowed(byte))
            .map_or(Ok(()), |(offset, byte)| {
                Err(LpathError::ForbiddenByte { offset, byte })
            })?;
        (candidate.split('/').count() <= Self::MAX_COMPONENTS)
            .then_some(())
            .ok_or(LpathError::TooManyComponents {
                components: candidate.split('/').count(),
            })?;
        candidate
            .split('/')
            .enumerate()
            .try_for_each(|(component, name)| Self::check_component(component, name))?;
        candidate
            .rsplit('/')
            .next()
            .and_then(|last| last.rsplit_once('.'))
            .filter(|(_, extension)| Self::is_extension(extension))
            .map(|_| ())
            .ok_or(LpathError::MissingExtension)
    }

    fn is_allowed(byte: u8) -> bool {
        (b' '..=b'~').contains(&byte) && !Self::FORBIDDEN.contains(&byte)
    }

    fn check_component(component: usize, name: &str) -> Result<(), LpathError> {
        match (name.bytes().next(), name.bytes().last()) {
            (None, _) | (_, None) => Err(LpathError::EmptyComponent { component }),
            (Some(b'.'), _) => Err(LpathError::LeadingDot { component }),
            (Some(b' '), _) => Err(LpathError::LeadingSpace { component }),
            (_, Some(b'.' | b' ')) => Err(LpathError::TrailingDotOrSpace { component }),
            _ if Self::is_reserved(name) => Err(LpathError::ReservedName { component }),
            _ => Ok(()),
        }
    }

    fn is_reserved(name: &str) -> bool {
        name.split('.')
            .next()
            .map(str::trim_end)
            .is_some_and(|stem| {
                Self::RESERVED
                    .iter()
                    .any(|reserved| reserved.eq_ignore_ascii_case(stem))
            })
    }

    fn is_extension(extension: &str) -> bool {
        (1..=Self::MAX_EXTENSION_BYTES).contains(&extension.len())
            && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
    }
}

impl TryFrom<String> for Lpath {
    type Error = LpathError;

    fn try_from(candidate: String) -> Result<Self, Self::Error> {
        Self::new(&candidate)
    }
}

impl From<Lpath> for String {
    fn from(lpath: Lpath) -> Self {
        lpath.0.into()
    }
}

impl AsRef<str> for Lpath {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for LpathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, formatter)
    }
}

impl fmt::Display for Lpath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}
