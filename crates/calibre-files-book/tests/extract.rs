// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used, clippy::arithmetic_side_effects)]

mod common;

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use calibre_files_book::{
    BOOK_UUID_NAMESPACE, BookTrace, Bound, Element, FallbackReason, Text, book_uuid, describe,
    extract,
};
use common::{epub_with_opf, opf};
use rstest::rstest;
use uuid::Uuid;

fn metadata_texts(book: Vec<u8>) -> Vec<(u16, String, String)> {
    extract(Cursor::new(book), "book.epub")
        .unwrap()
        .metadata
        .package
        .and_then(|package| package.metadata)
        .map_or_else(Vec::new, |tree| {
            tree.descendants.iter().map(summary).collect()
        })
}

fn summary(element: &Element) -> (u16, String, String) {
    (
        element.depth,
        element.name.qualified.as_str().into(),
        element.text.as_str().into(),
    )
}

#[test]
fn reads_the_metadata_subtree_in_document_order() {
    assert_eq!(
        metadata_texts(epub_with_opf(&opf(
            r#"<dc:title>The Hobbit</dc:title><dc:creator opf:role="aut" opf:file-as="Tolkien, J. R. R.">J. R. R. Tolkien</dc:creator><dc:language>en</dc:language>"#
        ))),
        [
            (1, "dc:title".into(), "The Hobbit".into()),
            (1, "dc:creator".into(), "J. R. R. Tolkien".into()),
            (1, "dc:language".into(), "en".into()),
        ]
    );
}

#[test]
fn resolves_namespaces_and_attributes() {
    let package = extract(
        Cursor::new(epub_with_opf(&opf(
            r#"<dc:creator opf:role="aut" opf:file-as="Doe,&#x20;Jane">Jane Doe</dc:creator>"#,
        ))),
        "book.epub",
    )
    .unwrap()
    .metadata
    .package
    .unwrap();
    assert_eq!(package.root.name.local.as_str(), "package");
    assert_eq!(
        package.root.name.namespace.as_ref().map(Text::as_str),
        Some("http://www.idpf.org/2007/opf")
    );
    let creator = &package.metadata.unwrap().descendants[0];
    assert_eq!(
        creator.name.namespace.as_ref().map(Text::as_str),
        Some("http://purl.org/dc/elements/1.1/")
    );
    let attributes: Vec<_> = creator
        .attributes
        .iter()
        .map(|attribute| {
            (
                attribute.name.namespace.as_ref().map(Text::as_str),
                attribute.name.local.as_str(),
                attribute.value.as_str(),
            )
        })
        .collect();
    assert_eq!(
        attributes,
        [
            (Some("http://www.idpf.org/2007/opf"), "role", "aut"),
            (Some("http://www.idpf.org/2007/opf"), "file-as", "Doe, Jane"),
        ]
    );
}

#[rstest]
#[case::references(r"<dc:title>A &amp; B &#233; &lt;</dc:title>", "A & B é <")]
#[case::cdata(r"<dc:title><![CDATA[<b>&]]></dc:title>", "<b>&")]
#[case::path_like(r"<dc:title>../../etc/passwd</dc:title>", "../../etc/passwd")]
#[case::escape_laden(
    "<dc:title>\u{1b}[31mRed\u{1b}[0m\u{7}\t\u{85}x</dc:title>",
    "[31mRed[0m  x"
)]
#[case::bidi_override("<dc:title>a\u{202e}b</dc:title>", "ab")]
fn sanitizes_text_for_display(#[case] metadata: &str, #[case] title: &str) {
    assert_eq!(
        metadata_texts(epub_with_opf(&opf(metadata))),
        [(1, "dc:title".into(), title.into())]
    );
}

#[test]
fn caps_text_and_traces_the_cut() {
    let extracted = extract(
        Cursor::new(epub_with_opf(&opf(&format!(
            "<dc:title>{title}</dc:title>",
            title = "x".repeat(5_000)
        )))),
        "book.epub",
    )
    .unwrap();
    assert_eq!(
        &*extracted.traces,
        [BookTrace::BoundHit {
            bound: Bound::TextChars,
            observed: 5_000,
            limit: 1_024,
        }]
    );
    assert_eq!(
        extracted
            .metadata
            .package
            .unwrap()
            .metadata
            .unwrap()
            .descendants[0]
            .text
            .as_str()
            .len(),
        Text::MAX_CHARS
    );
}

#[rstest]
#[case::pdf("book.pdf")]
#[case::no_extension("book")]
fn other_formats_are_filename_only(#[case] file_name: &str) {
    let extracted = extract(Cursor::new(epub_with_opf(&opf(""))), file_name).unwrap();
    assert_eq!(extracted.metadata.package, None);
    assert_eq!(
        &*extracted.traces,
        [BookTrace::FilenameFallback {
            reason: FallbackReason::NotEpub,
        }]
    );
    assert_eq!(extracted.metadata.file_name.as_str(), file_name);
}

#[test]
fn the_uuid_is_v5_of_the_sha256_of_the_bytes() {
    assert_eq!(
        extract(Cursor::new(b"abc"), "book.txt")
            .unwrap()
            .metadata
            .uuid,
        Uuid::new_v5(
            &BOOK_UUID_NAMESPACE,
            &[
                0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
                0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
                0xf2, 0x00, 0x15, 0xad,
            ],
        )
    );
}

#[test]
fn elements_after_the_root_element_are_ignored() {
    let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Kept</dc:title></metadata></package><meta name="calibre:title_sort" content="Injected"/>"#;
    assert_eq!(
        metadata_texts(epub_with_opf(opf)),
        [(1, "dc:title".into(), "Kept".into())]
    );
}

#[test]
fn a_decomposed_rootfile_path_finds_its_entry() {
    let path = "OEBPS/cafe\u{301}.opf";
    let container = common::CONTAINER.replace("OEBPS/content.opf", path);
    let book = common::archive(&[
        common::Member::stored("mimetype", b"application/epub+zip"),
        common::Member::stored("META-INF/container.xml", container.as_bytes()),
        common::Member::stored(path, opf("<dc:title>Found</dc:title>").as_bytes()),
    ]);
    assert_eq!(
        metadata_texts(book),
        [(1, "dc:title".into(), "Found".into())]
    );
}

struct Counting {
    book: Cursor<Vec<u8>>,
    read: usize,
}

impl Read for Counting {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.book.read(buffer)?;
        self.read += read;
        Ok(read)
    }
}

impl Seek for Counting {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.book.seek(position)
    }
}

#[rstest]
#[case::the_metadata_of_an_epub("book.epub", 512 * 1024)]
#[case::nothing_of_another_format("book.txt", 0)]
fn a_book_is_described_as_when_it_is_extracted_but_without_reading_it_all(
    #[case] file_name: &str,
    #[case] most: usize,
) {
    let mut book = Counting {
        book: Cursor::new(common::archive(&[
            common::Member::stored("OEBPS/chapter.xhtml", &vec![b' '; 4 * 1024 * 1024]),
            common::Member::stored("META-INF/container.xml", common::CONTAINER.as_bytes()),
            common::Member::stored(
                "OEBPS/content.opf",
                opf("<dc:title>Found</dc:title>").as_bytes(),
            ),
        ])),
        read: 0,
    };
    let described = describe(&mut book, file_name);
    assert!(book.read <= most, "{read}", read = book.read);
    let extracted = extract(&mut book, file_name).unwrap();
    assert_eq!(described.file_name, extracted.metadata.file_name);
    assert_eq!(described.package, extracted.metadata.package);
    assert_eq!(described.traces, extracted.traces);
    assert_eq!(book_uuid(&mut book), Ok(extracted.metadata.uuid));
}
