// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! calibre's lpath pipeline for a loose book file, with calibre-files' hardening on top.

mod articles;
mod filenames;
mod hardening;
mod language;
mod library;
mod python;
mod sorting;
mod tables;
mod unihandecode;
mod upload;

use calibre_files_book::BookMetadata;
use calibre_files_protocol::{Lpath, LpathError};
use serde::{Deserialize, Serialize};

pub use filenames::{ascii_filename, sanitize_file_name, shorten_components_to};
pub use language::canonicalize_lang;
pub use library::{Library, LibrarySeries, add};
pub use sorting::{author_to_author_sort, authors_to_string, string_to_authors, title_sort};
pub use unihandecode::ascii_text;
pub use upload::upload_path;

/// A book's extension with its dot, lowercased as calibre stores formats.
///
/// ```
/// use calibre_files_naming::Extension;
///
/// assert_eq!(Extension::from_file_name("Book.EPUB").as_ref().map(Extension::as_str), Some(".epub"));
/// assert_eq!(Extension::from_file_name("book"), None);
/// assert_eq!(Extension::from_file_name("book.ep-ub"), None);
/// assert_eq!(Extension::from_file_name("book.abcdefghi"), None);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Extension(Box<str>);

impl Extension {
    const MAX_CHARS: usize = 8;

    #[must_use]
    pub fn from_file_name(file_name: &str) -> Option<Self> {
        file_name
            .rsplit_once('.')
            .map(|(_, extension)| extension)
            .filter(|extension| (1..=Self::MAX_CHARS).contains(&extension.len()))
            .filter(|extension| extension.bytes().all(|byte| byte.is_ascii_alphanumeric()))
            .map(|extension| {
                Self(format!(".{lowered}", lowered = extension.to_ascii_lowercase()).into())
            })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What naming observed, for the executor to forward to `tracing`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NamingTrace {
    TitleFromFilename,
    AuthorsFromFilename,
    Transliterated { non_ascii_chars: usize },
    Shortened { before: usize, after: usize },
    Replaced { offset: usize, byte: u8 },
    ReservedRenamed { component: usize },
    UuidFallback { refused: LpathError },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub lpath: Lpath,
    /// The record calibre's library holds for the book, which the lpath was made from.
    pub library: Library,
    pub traces: Box<[NamingTrace]>,
}

/// Neither calibre's path, hardened, nor the uuid fallback is a valid `Lpath`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamingError {
    pub calibre: LpathError,
    pub fallback: LpathError,
}

/// The lpath calibre would send for this book, hardened into a valid [`Lpath`]; when that can't
/// be done, `<uuid><extension>`.
///
/// # Errors
///
/// [`NamingError`] when even the uuid fallback isn't a valid `Lpath`, which a valid
/// [`Extension`] rules out.
pub fn name(metadata: &BookMetadata, extension: &Extension) -> Result<Named, NamingError> {
    let (library, origin_traces) = library::add_traced(metadata);
    let (calibre, unshortened) = upload::upload_path_measured(&library, extension.as_str());
    let non_ascii_chars = [library.title_sort.as_str()]
        .into_iter()
        .chain(library.authors.iter().map(String::as_str))
        .flat_map(str::chars)
        .filter(|character| !character.is_ascii())
        .count();
    let shortened = (calibre.len() < unshortened).then_some(NamingTrace::Shortened {
        before: unshortened,
        after: calibre.len(),
    });
    let (hardened, hardening_traces) = hardening::harden(calibre);
    let traces = origin_traces
        .into_iter()
        .chain((non_ascii_chars > 0).then_some(NamingTrace::Transliterated { non_ascii_chars }))
        .chain(shortened)
        .chain(hardening_traces);
    match hardened {
        Ok(lpath) => Ok(Named {
            lpath,
            library,
            traces: traces.collect(),
        }),
        Err(refused) => Lpath::new(&format!(
            "{uuid}{extension}",
            uuid = metadata.uuid,
            extension = extension.as_str()
        ))
        .map(|lpath| Named {
            lpath,
            library,
            traces: traces
                .chain([NamingTrace::UuidFallback { refused }])
                .collect(),
        })
        .map_err(|fallback| NamingError {
            calibre: refused,
            fallback,
        }),
    }
}
