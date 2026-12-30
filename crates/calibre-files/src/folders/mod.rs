// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Any of this can wait without end on a drive that no longer answers.

mod dates;
mod start;

use std::fs::{self, DirEntry, Metadata};
use std::io;

use calibre_files_frontend::{Entry, Listing, PickInput, Place};
use jiff::tz::TimeZone;

pub use start::{given, named, start};

pub type Read = fn(&Place) -> io::Result<Listing>;

/// # Errors
///
/// When any part of the folder can't be listed. An entry that can't be looked at is left out.
pub fn read(place: &Place) -> io::Result<Listing> {
    let zone = TimeZone::system();
    let (entries, left_out) = match place {
        Place::Folder(path) => entries(fs::read_dir(&**path)?, &zone)?,
        Place::Drives => (drives(), 0),
    };
    Ok(Listing {
        entries,
        left_out,
        days: dates::days(&zone),
    })
}

/// On a thread of its own, which is left behind if the folder never answers: such a read can't be
/// interrupted, and the keys mustn't wait for it.
pub fn read_beside(
    read: Read,
    place: Place,
    answer: impl FnOnce(PickInput) + Clone + Send + 'static,
) {
    use std::thread;

    use calibre_files_core::IoKind;

    let input = |place, result: io::Result<Listing>| PickInput::Read {
        place,
        result: result.map_err(|error| {
            tracing::warn!(%error, "a folder can't be read");
            IoKind::from(error.kind())
        }),
    };
    let answered = answer.clone();
    let reading = place.clone();
    if let Err(error) = thread::Builder::new()
        .name("read-folder".to_owned())
        .spawn(move || {
            let result = read(&reading);
            answered(input(reading, result));
        })
    {
        answer(input(place, Err(error)));
    }
}

fn drives() -> Box<[Entry]> {
    use std::path::Path;

    let drives: Box<[Entry]> = ('A'..='Z')
        .map(|letter| format!("{letter}:\\"))
        .filter(|drive| Path::new(drive).is_dir())
        .map(|drive| Entry::Folder(drive.into()))
        .collect();
    tracing::debug!(drives = drives.len(), "listed the drives");
    drives
}

fn entries(
    found: impl Iterator<Item = io::Result<DirEntry>>,
    zone: &TimeZone,
) -> io::Result<(Box<[Entry]>, usize)> {
    let looked_at = found
        .map(|found| found.map(|found| listed(&found, zone)))
        .collect::<io::Result<Vec<_>>>()?;
    let left_out = looked_at.iter().filter(|entry| entry.is_err()).count();
    tracing::debug!(entries = looked_at.len(), left_out, "read a folder");
    Ok((
        looked_at
            .into_iter()
            .filter_map(Result::ok)
            .flatten()
            .collect(),
        left_out,
    ))
}

fn listed(found: &DirEntry, zone: &TimeZone) -> io::Result<Option<Entry>> {
    use calibre_files_core::BookFile;
    use calibre_files_frontend::koreader_takes;

    let (path, name) = (found.path(), found.file_name());
    let name = &name.to_string_lossy();
    let kind = found.file_type()?;
    if is_hidden(found, name)? || (kind.is_file() && !koreader_takes(name)) {
        return Ok(None);
    }
    let path = path.to_str().ok_or(io::ErrorKind::InvalidData)?;
    if kind.is_dir() {
        return Ok(Some(Entry::Folder(path.into())));
    }
    let details = match followed(found, kind.is_symlink()) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        details => details?,
    };
    Ok(if details.is_dir() {
        Some(Entry::Folder(path.into()))
    } else {
        (details.is_file() && koreader_takes(name)).then(|| Entry::Book {
            file: BookFile(path.into()),
            bytes: details.len(),
            modified: details
                .modified()
                .ok()
                .and_then(|time| dates::modified(time, zone)),
        })
    })
}

/// Windows lists a folder with its entries' details, so following only the links saves most of the
/// time there.
fn followed(found: &DirEntry, is_link: bool) -> io::Result<Metadata> {
    if is_link {
        fs::metadata(found.path())
    } else {
        found.metadata()
    }
}

#[cfg(windows)]
fn is_hidden(found: &DirEntry, _: &str) -> io::Result<bool> {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;

    found
        .metadata()
        .map(|details| details.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
}

#[cfg(not(windows))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "on Windows it asks the file system"
)]
fn is_hidden(_: &DirEntry, name: &str) -> io::Result<bool> {
    Ok(name.starts_with('.'))
}

#[cfg(test)]
mod tests;
