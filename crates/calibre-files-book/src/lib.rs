// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Bounded, panic-free metadata extraction from a user's book file.

mod archive;
mod failure;
mod metadata;
mod opf;
mod text;
mod trace;
mod xml;

use std::io::{self, Read, Seek, SeekFrom};

use sha2::{Digest, Sha256};
use uuid::Uuid;

pub use metadata::{Attribute, BookMetadata, Element, MetadataTree, Name, Package};
pub use text::Text;
pub use trace::{BookTrace, Bound, FallbackReason};

/// The namespace of every book uuid: `UUIDv5` over the file's SHA-256.
pub const BOOK_UUID_NAMESPACE: Uuid = uuid::uuid!("64ec6b1b-359c-43a9-ac47-6ed09f69229d");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extracted {
    pub metadata: BookMetadata,
    pub traces: Box<[BookTrace]>,
}

/// Reading the file itself failed; a malformed or hostile book never produces this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractError {
    Unreadable(io::ErrorKind),
}

/// Reads `book` from its start: its uuid always, and its OPF when it is an EPUB that fits the
/// bounds. Anything else falls back to filename-only metadata, with the reason in the traces.
///
/// # Errors
///
/// [`ExtractError::Unreadable`] when `book` can't be read or seeked for hashing.
pub fn extract<R: Read + Seek>(mut book: R, file_name: &str) -> Result<Extracted, ExtractError> {
    let uuid = book_uuid(&mut book).map_err(|error| ExtractError::Unreadable(error.kind()))?;
    let (package, package_traces) = if is_epub(file_name) {
        archive::package(&mut book).map_or_else(
            |failure| (None, failure.traces().collect()),
            |(package, traces)| (Some(package), traces),
        )
    } else {
        (
            None,
            vec![BookTrace::FilenameFallback {
                reason: FallbackReason::NotEpub,
            }],
        )
    };
    let (file_name, cut) = Text::sanitized(file_name);
    Ok(Extracted {
        metadata: BookMetadata {
            uuid,
            file_name,
            package,
        },
        traces: package_traces
            .into_iter()
            .chain(cut.map(BookTrace::text_cut))
            .collect(),
    })
}

fn is_epub(file_name: &str) -> bool {
    file_name
        .rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("epub"))
}

fn book_uuid<R: Read + Seek>(book: &mut R) -> io::Result<Uuid> {
    book.seek(SeekFrom::Start(0))?;
    let mut hashing = Hashing(Sha256::new());
    io::copy(book, &mut hashing)?;
    Ok(Uuid::new_v5(&BOOK_UUID_NAMESPACE, &hashing.0.finalize()))
}

/// The SHA-256 of everything written, as `io::copy`'s sink.
struct Hashing(Sha256);

impl io::Write for Hashing {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
