// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Every book in the corpus gets the lpath real calibre gave it.

#![allow(clippy::unwrap_used)]

use std::io::Cursor;
use std::path::PathBuf;

use calibre_files_book::{Text, extract};
use calibre_files_naming::{Extension, Library, LibrarySeries, add, name, upload_path};
use rstest::rstest;
use serde::Deserialize;

mod common;
use common::epub;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    file_name: String,
    opf: Option<String>,
    library: Library,
    lpath: String,
}

fn fixture(path: &PathBuf) -> Fixture {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[rstest]
fn calibre_library_fields_give_calibres_lpath(#[files("parity/fixtures/*.json")] path: PathBuf) {
    let fixture = fixture(&path);
    assert_eq!(upload_path(&fixture.library, ".epub"), fixture.lpath);
}

/// calibre's fields as calibre-files displays them: NFC, without bidirectional controls.
fn displayed(library: Library) -> Library {
    let shown = |text: &str| Text::sanitized(text).0.as_str().to_owned();
    Library {
        title: shown(&library.title),
        title_sort: shown(&library.title_sort),
        authors: library.authors.iter().map(|author| shown(author)).collect(),
        author_sort: shown(&library.author_sort),
        languages: library.languages,
        series: library.series.map(|series| LibrarySeries {
            name: shown(&series.name),
            index: series.index,
        }),
    }
}

#[rstest]
fn the_book_file_gives_calibres_library_fields(#[files("parity/fixtures/*.json")] path: PathBuf) {
    let fixture = fixture(&path);
    let metadata = extract(
        Cursor::new(epub(fixture.opf.as_deref())),
        &fixture.file_name,
    )
    .unwrap()
    .metadata;
    assert_eq!(add(&metadata), displayed(fixture.library));
}

#[rstest]
fn the_book_file_gives_calibres_lpath(#[files("parity/fixtures/*.json")] path: PathBuf) {
    let fixture = fixture(&path);
    let metadata = extract(
        Cursor::new(epub(fixture.opf.as_deref())),
        &fixture.file_name,
    )
    .unwrap()
    .metadata;
    let named = name(&metadata, &Extension::from_file_name("book.epub").unwrap()).unwrap();
    assert_eq!(named.lpath.as_str(), fixture.lpath);
}
