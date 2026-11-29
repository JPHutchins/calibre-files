// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used)]

mod common;

use std::io::Cursor;

use calibre_files_book::extract;
use calibre_files_naming::{Extension, NamingTrace, name};
use common::epub;
use rstest::rstest;

fn traces(title: &str, file_name: &str) -> Vec<NamingTrace> {
    let opf = format!(
        r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>{title}</dc:title><dc:creator>Ann</dc:creator></metadata></package>"#
    );
    let metadata = extract(Cursor::new(epub(Some(&opf))), file_name)
        .unwrap()
        .metadata;
    name(&metadata, &Extension::from_file_name(file_name).unwrap())
        .unwrap()
        .traces
        .into_vec()
}

#[rstest]
#[case::double_dot_is_sanitized_not_shortened("Wait.. What", false)]
#[case::long_title_is_shortened(&"x".repeat(300), true)]
fn shortening_is_traced_only_when_it_happens(#[case] title: &str, #[case] shortened: bool) {
    assert_eq!(
        traces(title, "book.epub")
            .iter()
            .any(|trace| matches!(trace, NamingTrace::Shortened { .. })),
        shortened
    );
}

#[test]
fn non_ascii_text_is_traced_as_transliterated() {
    assert!(
        traces("测试", "book.epub").contains(&NamingTrace::Transliterated { non_ascii_chars: 2 })
    );
}

#[test]
fn a_missing_title_is_traced_as_taken_from_the_filename() {
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata/></package>"#;
    let metadata = extract(Cursor::new(epub(Some(opf))), "Name - Ann.epub")
        .unwrap()
        .metadata;
    let named = name(&metadata, &Extension::from_file_name("x.epub").unwrap()).unwrap();
    assert_eq!(
        &*named.traces,
        [
            NamingTrace::TitleFromFilename,
            NamingTrace::AuthorsFromFilename
        ]
    );
}
