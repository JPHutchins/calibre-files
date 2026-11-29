// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Where calibre-files deliberately names a book differently from calibre, one test each.

#![allow(clippy::unwrap_used)]

mod common;

use std::io::Cursor;

use calibre_files_book::extract;
use calibre_files_naming::{Extension, add, name};
use calibre_files_protocol::Lpath;
use common::epub;

fn opf(metadata: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">{metadata}</metadata></package>"#
    )
}

fn lpath(file_name: &str, opf: Option<&str>) -> String {
    let metadata = extract(Cursor::new(epub(opf)), file_name).unwrap().metadata;
    name(&metadata, &Extension::from_file_name(file_name).unwrap())
        .unwrap()
        .lpath
        .into()
}

#[test]
fn display_text_drops_the_bidi_overrides_calibre_keeps_in_its_library() {
    let metadata = extract(
        Cursor::new(epub(Some(&opf("<dc:title>Left\u{202e}Right</dc:title>")))),
        "x.epub",
    )
    .unwrap()
    .metadata;
    assert_eq!(add(&metadata).title, "LeftRight");
    assert_eq!(
        lpath(
            "x.epub",
            Some(&opf("<dc:title>Left\u{202e}Right</dc:title>"))
        ),
        "LeftRight - Unknown.epub"
    );
}

#[test]
fn display_text_composes_what_calibre_keeps_decomposed() {
    let metadata = extract(
        Cursor::new(epub(Some(&opf("<dc:title>Cafe\u{301}</dc:title>")))),
        "x.epub",
    )
    .unwrap()
    .metadata;
    assert_eq!(add(&metadata).title, "Café");
    assert_eq!(
        lpath("x.epub", Some(&opf("<dc:title>Cafe\u{301}</dc:title>"))),
        "Cafe - Unknown.epub"
    );
}

#[test]
fn an_opf_with_a_doctype_is_named_from_the_filename() {
    let with_doctype = r#"<?xml version="1.0"?><!DOCTYPE package><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Inside</dc:title></metadata></package>"#;
    assert_eq!(
        lpath("Outside - Ann.epub", Some(with_doctype)),
        "Outside - Ann.epub"
    );
}

#[test]
fn an_opf_with_an_html_named_entity_is_named_from_the_filename() {
    assert_eq!(
        lpath(
            "Outside - Ann.epub",
            Some(&opf("<dc:title>Caf&eacute;</dc:title>"))
        ),
        "Outside - Ann.epub"
    );
}

#[test]
fn other_formats_are_named_by_the_filename_pattern() {
    assert_eq!(
        lpath("Plain Text - Bob Writer.txt", None),
        "Plain Text - Bob Writer.txt"
    );
}

#[test]
fn the_extension_is_lowercased() {
    assert_eq!(lpath("Shout - Ann.EPUB", None), "Shout - Ann.epub");
}

#[test]
fn the_length_cap_ignores_the_readers_extension_path_lengths() {
    let long = lpath(
        &format!("{title} - Ann.epub", title = "x".repeat(400)),
        None,
    );
    assert_eq!(long.len(), Lpath::MAX_BYTES);
}
