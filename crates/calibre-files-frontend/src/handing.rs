// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What the programs of one right-click write for each other. Anything else that runs as the same
//! user can write it too, so nothing in it is believed.

use core::fmt;

use calibre_files_core::BookFile;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::boundary::HandOver;

pub const MOST_HANDED: usize = 1_000;
/// Longer than any path that Windows or Linux gives a program.
const MOST_CLICK_BYTES: usize = 128 * 1024;
pub const MOST_OFFER_BYTES: usize = 8 * 1024 * 1024;

pub trait Written: Serialize + DeserializeOwned {
    const MOST_BYTES: usize;

    #[must_use]
    fn read(json: &[u8]) -> Option<Self> {
        (json.len() <= Self::MOST_BYTES)
            .then(|| serde_json::from_slice(json).ok())
            .flatten()
            .filter(Self::is_ours)
    }

    fn is_ours(&self) -> bool;
}

/// The file that one program was started with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Click {
    pub book: BookFile,
}

impl Written for Click {
    const MOST_BYTES: usize = MOST_CLICK_BYTES;

    fn is_ours(&self) -> bool {
        true
    }
}

/// The books of one collection, for a window to take.
///
/// ```
/// # #[cfg(unix)] {
/// # use calibre_files_frontend::{Offer, Written};
/// let read = |json: &str| Offer::read(json.as_bytes()).map(|offer| offer.books.len());
/// assert_eq!(read(r#"{"id":1,"books":["/b/Dune.epub","/b/Emma.epub"]}"#), Some(2));
/// assert_eq!(read(r#"{"id":1,"books":["/b/Dune.epub""#), None);
/// assert_eq!(read(r#"{"id":1,"books":["/b/Dune.epub"],"options":"--yes"}"#), None);
/// assert_eq!(read(r#"{"id":1,"books":["Dune.epub"]}"#), None);
/// assert_eq!(read(r#"{"id":1,"books":["/b/Dune.exe"]}"#), None);
/// assert_eq!(read(r#"{"id":1,"books":[]}"#), None);
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub id: u64,
    pub books: Box<[BookFile]>,
}

impl Written for Offer {
    const MOST_BYTES: usize = MOST_OFFER_BYTES;

    fn is_ours(&self) -> bool {
        (1..=MOST_HANDED).contains(&self.books.len()) && self.books.iter().all(can_be_handed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answered {
    /// Of the offer.
    pub id: u64,
    pub answer: HandOver,
}

impl Written for Answered {
    const MOST_BYTES: usize = 1024;

    fn is_ours(&self) -> bool {
        true
    }
}

/// Said in a window of its own: the program that was started for a right-click has none.
///
/// ```
/// # use calibre_files_core::BookFile;
/// # use calibre_files_frontend::{Untaken, Why};
/// let said = |why, names: &[&str]| {
///     let books = names.iter().map(|name| BookFile(format!("/b/{name}").into())).collect();
///     Untaken { why, books }.to_string()
/// };
/// assert_eq!(
///     said(Why::Busy, &["Dune.epub", "Emma.epub"]),
///     "2 books weren't sent, because the open calibre-files window is busy with another send. \
///      Right-click them again when it has finished:\n  Dune.epub\n  Emma.epub"
/// );
/// assert_eq!(
///     said(Why::Silent, &["Dune.epub"]),
///     "1 book wasn't sent, because the open calibre-files window didn't answer. Close it, then \
///      right-click the book again:\n  Dune.epub"
/// );
/// assert_eq!(
///     said(Why::NotOpened, &["Dune.epub"]),
///     "1 book wasn't sent, because no calibre-files window opened in time. Right-click the book \
///      again:\n  Dune.epub"
/// );
/// assert_eq!(
///     said(Why::Unanswered, &["Dune.epub"]),
///     "The calibre-files window didn't say whether it took 1 book. Look there whether it has the \
///      book:\n  Dune.epub"
/// );
/// assert_eq!(
///     said(Why::NotABook, &["Du\u{1b}[31mne.exe"]),
///     "1 file wasn't sent, because KOReader doesn't open files of this kind:\n  Dune.exe"
/// );
/// let many: Vec<String> = (1..=12).map(|number| format!("{number}.epub")).collect();
/// let many: Vec<&str> = many.iter().map(String::as_str).collect();
/// assert!(said(Why::Busy, &many).ends_with("\n  10.epub\n  and 2 more"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Untaken {
    pub why: Why,
    pub books: Box<[BookFile]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    /// Or closing, which is soon over too.
    Busy,
    /// The open window didn't look for them.
    Silent,
    NotOpened,
    Unanswered,
    NotABook,
}

impl Written for Untaken {
    const MOST_BYTES: usize = MOST_OFFER_BYTES;

    fn is_ours(&self) -> bool {
        (1..=MOST_HANDED).contains(&self.books.len())
    }
}

/// By its path alone.
#[must_use]
pub fn can_be_handed(book: &BookFile) -> bool {
    use std::path::Path;

    use crate::pick::koreader_takes;

    Path::new(&*book.0).is_absolute() && koreader_takes(&book.0)
}

impl Untaken {
    const MOST_NAMED: usize = 10;
}

impl fmt::Display for Untaken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use crate::notice::file_name;

        let count = self.books.len();
        let (books, files, them) = if count == 1 {
            (
                "1 book wasn't".to_owned(),
                "1 file wasn't".to_owned(),
                "the book",
            )
        } else {
            (
                format!("{count} books weren't"),
                format!("{count} files weren't"),
                "them",
            )
        };
        match self.why {
            Why::Busy => write!(
                formatter,
                "{books} sent, because the open calibre-files window is busy with another send. \
                 Right-click {them} again when it has finished:"
            ),
            Why::Silent => write!(
                formatter,
                "{books} sent, because the open calibre-files window didn't answer. Close it, then \
                 right-click {them} again:"
            ),
            Why::NotOpened => write!(
                formatter,
                "{books} sent, because no calibre-files window opened in time. Right-click {them} \
                 again:"
            ),
            Why::Unanswered => write!(
                formatter,
                "The calibre-files window didn't say whether it took {count} book{s}. Look there \
                 whether it has {them}:",
                s = if count == 1 { "" } else { "s" }
            ),
            Why::NotABook => write!(
                formatter,
                "{files} sent, because KOReader doesn't open files of this kind:"
            ),
        }?;
        self.books
            .iter()
            .take(Self::MOST_NAMED)
            .try_for_each(|book| write!(formatter, "\n  {name}", name = file_name(book)))?;
        match count.saturating_sub(Self::MOST_NAMED) {
            0 => Ok(()),
            unnamed => write!(formatter, "\n  and {unnamed} more"),
        }
    }
}

#[cfg(test)]
mod tests {
    use calibre_files_core::BookFile;
    use rstest::rstest;

    use super::{Click, MOST_HANDED, Offer, Untaken, Why, Written};

    fn books(count: usize) -> Box<[BookFile]> {
        vec![BookFile(there("Dune.epub").into()); count].into()
    }

    fn offer(count: usize) -> Vec<u8> {
        serde_json::to_vec(&Offer {
            id: 1,
            books: books(count),
        })
        .unwrap_or_default()
    }

    fn untaken(count: usize) -> Vec<u8> {
        serde_json::to_vec(&Untaken {
            why: Why::Busy,
            books: books(count),
        })
        .unwrap_or_default()
    }

    fn there(name: &str) -> String {
        format!(
            "{root}{name}",
            root = if cfg!(windows) { r"C:\" } else { "/" }
        )
    }

    #[rstest]
    #[case::none(0, false)]
    #[case::the_most(MOST_HANDED, true)]
    #[case::one_too_many(MOST_HANDED + 1, false)]
    fn only_so_many_books_are_offered_or_told_of(#[case] count: usize, #[case] read: bool) {
        assert_eq!(Offer::read(&offer(count)).is_some(), read);
        assert_eq!(Untaken::read(&untaken(count)).is_some(), read);
    }

    fn padded(json: Vec<u8>, to: usize) -> Vec<u8> {
        let spaces = to.saturating_sub(json.len());
        json.into_iter()
            .chain(core::iter::repeat_n(b' ', spaces))
            .collect()
    }

    fn is_read_up_to_its_limit<T: Written>(json: &[u8]) {
        for (more, read) in [(0, true), (1, false)] {
            let json = padded(json.to_vec(), T::MOST_BYTES.saturating_add(more));
            assert_eq!(T::read(&json).is_some(), read);
        }
    }

    #[test]
    fn nothing_longer_than_its_limit_is_read() {
        use super::Answered;
        use crate::boundary::HandOver;

        let answered = Answered {
            id: 1,
            answer: HandOver::Taken,
        };
        is_read_up_to_its_limit::<Click>(br#"{"book":"/b/Dune.epub"}"#);
        is_read_up_to_its_limit::<Offer>(&offer(1));
        is_read_up_to_its_limit::<Untaken>(&untaken(1));
        is_read_up_to_its_limit::<Answered>(&serde_json::to_vec(&answered).unwrap_or_default());
    }

    #[test]
    fn a_path_as_long_as_windows_allows_is_read_whole() {
        let path: String = there(&"\u{1f4d6}".repeat(16_000)) + ".epub";
        let click = Click {
            book: BookFile(path.into()),
        };
        let written = serde_json::to_vec(&click).unwrap_or_default();
        assert_eq!(Click::read(&written), Some(click));
    }
}
