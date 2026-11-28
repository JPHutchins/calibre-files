// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What every fuzz target asserts of the bytes libFuzzer hands it: none of them panics, and these
//! checks hold for any input.

use std::io::{Cursor, Write};

use calibre_files_book::{BookTrace, extract};
use calibre_files_protocol::Lpath;
use rawzip::{CompressionMethod, ZipArchiveWriter};

/// An accepted lpath is accepted again as itself, within the length cap.
///
/// # Panics
///
/// When either check fails.
pub fn lpath(candidate: &[u8]) {
    if let Some(lpath) = core::str::from_utf8(candidate)
        .ok()
        .and_then(|candidate| Lpath::new(candidate).ok())
    {
        assert!(lpath.as_str().len() <= Lpath::MAX_BYTES);
        assert_eq!(Lpath::new(lpath.as_str()), Ok(lpath.clone()));
    }
}

/// Odd first bytes put the rest in a valid EPUB as its OPF, so XML parsing is reached through
/// the zip path every time; even ones hand the bytes over as the whole archive.
///
/// # Panics
///
/// When the metadata is missing without a fallback trace, or present with one.
pub fn epub(input: &[u8]) {
    let book = match input.split_first() {
        Some((selector, opf)) if selector & 1 == 1 => epub_with_opf(opf),
        _ => input.to_vec(),
    };
    let extracted =
        extract(Cursor::new(book), "fuzz.epub").expect("an in-memory book is always readable");
    let fell_back = extracted
        .traces
        .iter()
        .any(|trace| matches!(trace, BookTrace::FilenameFallback { .. }));
    assert_eq!(extracted.metadata.package.is_none(), fell_back);
}

const CONTAINER: &[u8] = br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

fn epub_with_opf(opf: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    let mut archive = ZipArchiveWriter::new(&mut output);
    for (name, data) in [
        ("mimetype", &b"application/epub+zip"[..]),
        ("META-INF/container.xml", CONTAINER),
        ("content.opf", opf),
    ] {
        let (mut entry, config) = archive
            .new_file(name)
            .compression_method(CompressionMethod::STORE)
            .start()
            .expect("writing to memory");
        let mut writer = config.wrap(&mut entry);
        writer.write_all(data).expect("writing to memory");
        let (_, descriptor) = writer.finish().expect("writing to memory");
        entry.finish(descriptor).expect("writing to memory");
    }
    archive.finish().expect("writing to memory");
    output
}
