// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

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

use calibre_files_book::{BookMetadata, Package, Text};
use calibre_files_protocol::{Lpath, LpathError};
use serde::{Deserialize, Serialize};

pub use filenames::{ascii_filename, sanitize_file_name, shorten_components_to};
pub use language::canonicalize_lang;
pub use library::{Library, LibrarySeries, add};
pub use sorting::{author_to_author_sort, authors_to_string, string_to_authors, title_sort};
pub use unihandecode::ascii_text;
pub use upload::upload_path;

/// Lowercased, as calibre stores formats.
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
    /// What the lpath was made from.
    pub library: Library,
    pub traces: Box<[NamingTrace]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamingError {
    pub calibre: LpathError,
    pub fallback: LpathError,
}

/// # Errors
///
/// [`NamingError`] when even the uuid fallback isn't a valid `Lpath`, which a valid
/// [`Extension`] rules out.
pub fn name(metadata: &BookMetadata, extension: &Extension) -> Result<Named, NamingError> {
    let (calibre, library, traces) =
        named(&metadata.file_name, metadata.package.as_ref(), extension);
    match calibre {
        Ok(lpath) => Ok(Named {
            lpath,
            library,
            traces: traces.into(),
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
                .into_iter()
                .chain([NamingTrace::UuidFallback { refused }])
                .collect(),
        })
        .map_err(|fallback| NamingError {
            calibre: refused,
            fallback,
        }),
    }
}

/// As [`name`] does, for a book whose bytes weren't read.
///
/// # Errors
///
/// When only the book's uuid can name it.
pub fn name_by_metadata(
    file_name: &Text,
    package: Option<&Package>,
    extension: &Extension,
) -> Result<Named, LpathError> {
    let (calibre, library, traces) = named(file_name, package, extension);
    calibre.map(|lpath| Named {
        lpath,
        library,
        traces: traces.into(),
    })
}

fn named(
    file_name: &Text,
    package: Option<&Package>,
    extension: &Extension,
) -> (Result<Lpath, LpathError>, Library, Vec<NamingTrace>) {
    let (library, origin_traces) = library::add_traced(file_name, package);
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
        .chain(hardening_traces)
        .collect();
    (hardened, library, traces)
}
