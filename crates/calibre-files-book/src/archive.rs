// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::io::{Read, Seek};

use flate2::read::DeflateDecoder;
use rawzip::{
    CompressionMethod, RECOMMENDED_BUFFER_SIZE, ReaderAt, ZipArchive, ZipArchiveEntryWayfinder,
    ZipFileHeaderRecord,
};

use crate::failure::Failure;
use crate::{BookTrace, Bound, FallbackReason, Package, Text, opf};

pub(crate) const MAX_ENTRIES: usize = 10_000;
pub(crate) const MAX_NAME_BYTES: usize = 1_048_576;
pub(crate) const CONTAINER_MAX_BYTES: u64 = 65_536;
pub(crate) const OPF_MAX_BYTES: u64 = 1_048_576;
pub(crate) const MAX_COMPRESSION_RATIO: u64 = 100;
const CONTAINER_PATH: &[u8] = b"META-INF/container.xml";

struct Entry {
    name: Box<[u8]>,
    wayfinder: ZipArchiveEntryWayfinder,
    method: CompressionMethod,
    encrypted: bool,
    compressed: u64,
    uncompressed: u64,
}

/// The OPF package of the EPUB `book`, read within every bound before anything is inflated.
pub(crate) fn package<R: Read + Seek>(book: R) -> Result<(Package, Vec<BookTrace>), Failure> {
    let mut buffer = vec![0_u8; RECOMMENDED_BUFFER_SIZE];
    let archive = ZipArchive::from_seekable(book, &mut buffer)
        .map_err(|_| Failure::Fallback(FallbackReason::NotZip))?;
    let entries = index(&archive, &mut buffer)?;
    let container =
        find(&entries, CONTAINER_PATH).ok_or(Failure::Fallback(FallbackReason::NoContainer))?;
    let opf_path = opf::rootfile(
        &read(
            &archive,
            container,
            CONTAINER_MAX_BYTES,
            Bound::ContainerBytes,
        )?,
        |path| find_sanitized(&entries, path).is_some(),
    )?;
    let opf =
        find_sanitized(&entries, &opf_path).ok_or(Failure::Fallback(FallbackReason::NoOpf))?;
    opf::package(&read(&archive, opf, OPF_MAX_BYTES, Bound::OpfBytes)?)
}

/// Every central-directory entry, counted by us: rawzip never preallocates by declared counts.
fn index<R: ReaderAt>(archive: &ZipArchive<R>, buffer: &mut [u8]) -> Result<Vec<Entry>, Failure> {
    let mut records = archive.entries(buffer);
    core::iter::from_fn(|| match records.next_entry() {
        Ok(Some(record)) => Some(Ok(Entry::from(&record))),
        Ok(None) => None,
        Err(_) => Some(Err(Failure::Fallback(FallbackReason::NotZip))),
    })
    .take(MAX_ENTRIES.saturating_add(1))
    .enumerate()
    .scan(0_usize, |name_bytes, (index, entry)| {
        Some(entry.and_then(|entry| {
            *name_bytes = name_bytes.saturating_add(entry.name.len());
            (index < MAX_ENTRIES).then_some(()).ok_or_else(|| {
                Failure::bounded(Bound::ArchiveEntries, index.saturating_add(1), MAX_ENTRIES)
            })?;
            (*name_bytes <= MAX_NAME_BYTES)
                .then_some(entry)
                .ok_or_else(|| {
                    Failure::bounded(Bound::CentralDirectoryBytes, *name_bytes, MAX_NAME_BYTES)
                })
        }))
    })
    .collect()
}

impl From<&ZipFileHeaderRecord<'_>> for Entry {
    fn from(record: &ZipFileHeaderRecord<'_>) -> Self {
        Self {
            name: record.file_path().as_bytes().into(),
            wayfinder: record.wayfinder(),
            method: record.compression_method(),
            encrypted: record.flags().is_encrypted(),
            compressed: record.compressed_size_hint(),
            uncompressed: record.uncompressed_size_hint(),
        }
    }
}

/// The entry whose name reads as `path` once sanitized like the container's attributes were.
fn find_sanitized<'entries>(entries: &'entries [Entry], path: &str) -> Option<&'entries Entry> {
    entries.iter().rev().find(|entry| {
        core::str::from_utf8(&entry.name).is_ok_and(|name| Text::sanitized(name).0.as_str() == path)
    })
}

/// The last entry of that name wins, as in Python's `zipfile`.
fn find<'entries>(entries: &'entries [Entry], name: &[u8]) -> Option<&'entries Entry> {
    entries.iter().rev().find(|entry| &*entry.name == name)
}

fn read<R: ReaderAt>(
    archive: &ZipArchive<R>,
    entry: &Entry,
    limit: u64,
    bound: Bound,
) -> Result<Vec<u8>, Failure> {
    (entry.uncompressed <= limit)
        .then_some(())
        .ok_or_else(|| Failure::bounded(bound, entry.uncompressed, limit))?;
    (entry.uncompressed <= entry.compressed.saturating_mul(MAX_COMPRESSION_RATIO))
        .then_some(())
        .ok_or_else(|| {
            Failure::bounded(
                Bound::CompressionRatio,
                entry
                    .uncompressed
                    .checked_div(entry.compressed)
                    .unwrap_or(u64::MAX),
                MAX_COMPRESSION_RATIO,
            )
        })?;
    (!entry.encrypted)
        .then_some(())
        .ok_or(Failure::Fallback(FallbackReason::UnsupportedCompression))?;
    let zip_entry = archive
        .get_entry(entry.wayfinder)
        .map_err(|_| Failure::Fallback(FallbackReason::NotZip))?;
    let mut bytes = Vec::with_capacity(usize::try_from(entry.uncompressed).unwrap_or(0));
    let cap = limit.saturating_add(1);
    match entry.method {
        CompressionMethod::STORE => zip_entry
            .verifying_reader(zip_entry.reader())
            .take(cap)
            .read_to_end(&mut bytes),
        CompressionMethod::DEFLATE => zip_entry
            .verifying_reader(DeflateDecoder::new(zip_entry.reader()))
            .take(cap)
            .read_to_end(&mut bytes),
        _ => return Err(Failure::Fallback(FallbackReason::UnsupportedCompression)),
    }
    .map_err(|_| Failure::Fallback(FallbackReason::CorruptEntry))?;
    (u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= limit)
        .then_some(bytes)
        .ok_or_else(|| Failure::bounded(bound, cap, limit))
}
