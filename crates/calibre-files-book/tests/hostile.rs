// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Hostile books: each one falls back to the filename, with the trace that says which bound bit,
//! and the whole extraction allocates far less than the hostile file claims.

#![allow(clippy::unwrap_used, clippy::arithmetic_side_effects)]

mod common;

use std::alloc::System;
use std::io::Cursor;
use std::sync::Mutex;

use calibre_files_book::{BookTrace, Bound, FallbackReason, extract};
use common::{Member, archive, archive_with_tail, eocd, epub, epub_with_opf, opf};
use rstest::rstest;
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

/// Regions count every thread's allocations, so whole tests take turns, fixture building included.
static MEASURING: Mutex<()> = Mutex::new(());

const ALLOCATION_BUDGET: usize = 4 * 1024 * 1024;
const KEPT_ALLOCATION_BUDGET: usize = 8 * 1024 * 1024;
const GIB: u32 = 1 << 30;

fn bound(bound: Bound, observed: u64, limit: u64) -> Vec<BookTrace> {
    vec![
        BookTrace::BoundHit {
            bound,
            observed,
            limit,
        },
        BookTrace::FilenameFallback {
            reason: FallbackReason::Bound(bound),
        },
    ]
}

fn fallback(reason: FallbackReason) -> Vec<BookTrace> {
    vec![BookTrace::FilenameFallback { reason }]
}

fn opf_member(xml: &str) -> Member {
    Member::deflated("OEBPS/content.opf", xml.as_bytes())
}

struct Hostile {
    book: Vec<u8>,
    traces: Vec<BookTrace>,
}

fn falling_back(book: Vec<u8>, reason: FallbackReason) -> Hostile {
    Hostile {
        book,
        traces: fallback(reason),
    }
}

fn ratio_bomb() -> Hostile {
    Hostile {
        book: epub(opf_member(&" ".repeat(65_536)).declaring(GIB)),
        traces: bound(Bound::OpfBytes, u64::from(GIB), 1_048_576),
    }
}

fn ratio_bomb_under_the_opf_cap() -> Hostile {
    let member = opf_member(&" ".repeat(1_000_000));
    let ratio = u64::from(member.uncompressed / member.compressed);
    Hostile {
        book: epub(member),
        traces: bound(Bound::CompressionRatio, ratio, 100),
    }
}

fn lying_size() -> Hostile {
    falling_back(
        epub(opf_member(&opf(&" ".repeat(4_000_000))).declaring(500)),
        FallbackReason::CorruptEntry,
    )
}

fn oversized_opf() -> Hostile {
    let member = Member::stored(
        "OEBPS/content.opf",
        opf(&"<dc:title>t</dc:title>".repeat(65_536)).as_bytes(),
    );
    let size = u64::from(member.uncompressed);
    Hostile {
        book: epub(member),
        traces: bound(Bound::OpfBytes, size, 1_048_576),
    }
}

fn entry_count() -> Hostile {
    Hostile {
        book: archive(
            &(0..=10_000)
                .map(|index| Member::stored(&format!("{index:x}"), b""))
                .collect::<Vec<_>>(),
        ),
        traces: bound(Bound::ArchiveEntries, 10_001, 10_000),
    }
}

fn forged_entry_count() -> Hostile {
    falling_back(
        archive_with_tail(
            &[Member::stored("mimetype", b"application/epub+zip")],
            |_, size, offset| eocd(u16::MAX, size, offset),
        ),
        FallbackReason::NoContainer,
    )
}

fn forged_directory_size() -> Hostile {
    falling_back(
        archive_with_tail(
            &[Member::stored("mimetype", b"application/epub+zip")],
            |entries, _, offset| eocd(entries, u32::MAX - 64, offset),
        ),
        FallbackReason::NoContainer,
    )
}

fn forged_earlier_eocd() -> Hostile {
    falling_back(
        archive_with_tail(
            &[Member::stored(
                "decoy",
                &[eocd(u16::MAX, u32::MAX - 64, 0), zip64(u64::MAX, u64::MAX)].concat(),
            )],
            |_, _, _| eocd(1, u32::MAX, u32::MAX),
        ),
        FallbackReason::NotZip,
    )
}

fn zip64_locator() -> Hostile {
    falling_back(
        archive_with_tail(
            &[Member::stored("mimetype", b"application/epub+zip")],
            |entries, size, offset| {
                let record_offset = u64::from(offset) + u64::from(size);
                [
                    zip64(u64::from(u32::MAX) << 8, u64::MAX >> 8),
                    [
                        &b"PK\x06\x07"[..],
                        &0_u32.to_le_bytes(),
                        &record_offset.to_le_bytes(),
                        &1_u32.to_le_bytes(),
                    ]
                    .concat(),
                    eocd(entries, u32::MAX, u32::MAX),
                ]
                .concat()
            },
        ),
        FallbackReason::NotZip,
    )
}

fn zip64(entries: u64, directory_size: u64) -> Vec<u8> {
    [
        &b"PK\x06\x06"[..],
        &44_u64.to_le_bytes(),
        &45_u16.to_le_bytes(),
        &45_u16.to_le_bytes(),
        &0_u32.to_le_bytes(),
        &0_u32.to_le_bytes(),
        &entries.to_le_bytes(),
        &entries.to_le_bytes(),
        &directory_size.to_le_bytes(),
        &0_u64.to_le_bytes(),
    ]
    .concat()
}

fn billion_laughs() -> Hostile {
    falling_back(
        epub_with_opf(concat!(
            r#"<?xml version="1.0"?><!DOCTYPE package [<!ENTITY a "aaaaaaaaaa">"#,
            r#"<!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;"><!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;">]>"#,
            r#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata><dc:title xmlns:dc="http://purl.org/dc/elements/1.1/">&c;</dc:title></metadata></package>"#,
        )),
        FallbackReason::Dtd,
    )
}

fn external_entity() -> Hostile {
    falling_back(
        epub_with_opf(concat!(
            r#"<?xml version="1.0"?><!DOCTYPE package [<!ENTITY x SYSTEM "file:///etc/passwd">]>"#,
            r#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata>&x;</metadata></package>"#,
        )),
        FallbackReason::Dtd,
    )
}

fn undeclared_entity() -> Hostile {
    falling_back(
        epub_with_opf(&opf("<dc:title>&x;</dc:title>")),
        FallbackReason::BadXml,
    )
}

fn no_container() -> Hostile {
    falling_back(
        archive(&[
            Member::stored("mimetype", b"application/epub+zip"),
            opf_member(&opf("")),
        ]),
        FallbackReason::NoContainer,
    )
}

fn no_opf() -> Hostile {
    falling_back(
        archive(&[
            Member::stored("mimetype", b"application/epub+zip"),
            Member::stored("META-INF/container.xml", common::CONTAINER.as_bytes()),
        ]),
        FallbackReason::NoOpf,
    )
}

fn oversized_container() -> Hostile {
    Hostile {
        book: archive(&[
            Member::stored("mimetype", b"application/epub+zip"),
            Member::deflated("META-INF/container.xml", " ".repeat(70_000).as_bytes()),
        ]),
        traces: bound(Bound::ContainerBytes, 70_000, 65_536),
    }
}

fn long_entry_names() -> Hostile {
    let name = |index: u8| format!("{index:02}{tail}", tail = "n".repeat(65_533));
    Hostile {
        book: archive(
            &(0..17)
                .map(|index| Member::stored(&name(index), b""))
                .collect::<Vec<_>>(),
        ),
        traces: bound(Bound::CentralDirectoryBytes, 17 * 65_535, 1_048_576),
    }
}

fn deep_nesting() -> Hostile {
    Hostile {
        book: epub_with_opf(&opf(&format!(
            "{open}{close}",
            open = "<x>".repeat(100),
            close = "</x>".repeat(100)
        ))),
        traces: bound(Bound::Depth, 64, 64),
    }
}

fn many_attributes() -> Hostile {
    let attributes = (0..33)
        .map(|index| format!(r#" a{index}="v""#))
        .collect::<Vec<_>>()
        .concat();
    Hostile {
        book: epub_with_opf(&opf(&format!("<dc:title{attributes}>t</dc:title>"))),
        traces: bound(Bound::Attributes, 33, 32),
    }
}

fn many_metadata_elements() -> Hostile {
    Hostile {
        book: epub_with_opf(&opf(&"<x/>".repeat(5_000))),
        traces: bound(Bound::MetadataElements, 4_096, 4_096),
    }
}

/// `count` elements of 32 attributes each, then one of `last`.
fn attributed_elements(count: usize, last: usize) -> String {
    let element = |attributes: usize| {
        format!(
            "<x{attributes}/>",
            attributes = (0..attributes)
                .map(|index| format!(r#" a{index}="v""#))
                .collect::<Vec<_>>()
                .concat()
        )
    };
    [element(32).repeat(count), element(last)].concat()
}

/// `count` series-typed collections of 4 attributes each: `belongs-to-collection` and its refine.
fn collections(count: usize) -> String {
    (0..count)
        .map(|index| {
            format!(
                r##"<meta property="belongs-to-collection" id="c{index}">s{index}</meta><meta refines="#c{index}" property="collection-type">series</meta>"##
            )
        })
        .collect::<Vec<_>>()
        .concat()
}

fn stored_opf(metadata: &str) -> Vec<u8> {
    epub(Member::stored(
        "OEBPS/content.opf",
        opf(metadata).as_bytes(),
    ))
}

/// The package root's `version` and `unique-identifier`, which count toward the total.
const ROOT_ATTRIBUTES: u64 = 2;

fn attributes_past_the_total() -> Hostile {
    Hostile {
        book: stored_opf(&attributed_elements(127, 32)),
        traces: bound(Bound::TotalAttributes, ROOT_ATTRIBUTES + 128 * 32, 4_096),
    }
}

fn collections_past_the_attribute_total() -> Hostile {
    Hostile {
        book: stored_opf(&collections(2_047)),
        traces: bound(Bound::TotalAttributes, ROOT_ATTRIBUTES + 1_024 * 4, 4_096),
    }
}

fn not_a_zip() -> Hostile {
    falling_back(b"%PDF-1.7 not a zip".to_vec(), FallbackReason::NotZip)
}

#[rstest]
#[case::ratio_bomb(ratio_bomb)]
#[case::ratio_bomb_under_the_opf_cap(ratio_bomb_under_the_opf_cap)]
#[case::lying_size(lying_size)]
#[case::oversized_opf(oversized_opf)]
#[case::entry_count(entry_count)]
#[case::forged_entry_count(forged_entry_count)]
#[case::forged_directory_size(forged_directory_size)]
#[case::forged_earlier_eocd(forged_earlier_eocd)]
#[case::zip64_locator(zip64_locator)]
#[case::billion_laughs(billion_laughs)]
#[case::external_entity(external_entity)]
#[case::undeclared_entity(undeclared_entity)]
#[case::no_container(no_container)]
#[case::no_opf(no_opf)]
#[case::not_a_zip(not_a_zip)]
#[case::oversized_container(oversized_container)]
#[case::long_entry_names(long_entry_names)]
#[case::deep_nesting(deep_nesting)]
#[case::many_attributes(many_attributes)]
#[case::many_metadata_elements(many_metadata_elements)]
#[case::attributes_past_the_total(attributes_past_the_total)]
#[case::collections_past_the_attribute_total(collections_past_the_attribute_total)]
fn falls_back_within_the_allocation_budget(#[case] hostile: fn() -> Hostile) {
    let _turn = MEASURING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Hostile { book, traces } = hostile();
    let book = Cursor::new(book);
    let region = Region::new(GLOBAL);
    let extracted = extract(book, "hostile.epub").unwrap();
    let allocated = region.change().bytes_allocated;
    assert_eq!(extracted.metadata.package, None);
    assert_eq!(&*extracted.traces, traces.as_slice());
    assert!(allocated < ALLOCATION_BUDGET, "allocated {allocated} bytes");
}

fn kept(book: Vec<u8>, traces: Vec<BookTrace>) -> Hostile {
    Hostile { book, traces }
}

fn megabyte_series_name() -> Hostile {
    kept(
        stored_opf(&format!(
            r#"<meta name="calibre:series" content="{name}"/>"#,
            name = "s".repeat(1_000_000)
        )),
        vec![BookTrace::BoundHit {
            bound: Bound::TextChars,
            observed: 1_000_000,
            limit: 1_024,
        }],
    )
}

fn collections_at_the_attribute_total() -> Hostile {
    kept(stored_opf(&collections(1_023)), vec![])
}

fn attributes_at_the_total() -> Hostile {
    kept(stored_opf(&attributed_elements(127, 30)), vec![])
}

fn elements_at_the_cap() -> Hostile {
    kept(stored_opf(&"<x/>".repeat(4_094)), vec![])
}

#[rstest]
#[case::megabyte_series_name(megabyte_series_name)]
#[case::collections_at_the_attribute_total(collections_at_the_attribute_total)]
#[case::attributes_at_the_total(attributes_at_the_total)]
#[case::elements_at_the_cap(elements_at_the_cap)]
fn worst_case_kept_trees_stay_within_their_allocation_budget(#[case] hostile: fn() -> Hostile) {
    let _turn = MEASURING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Hostile { book, traces } = hostile();
    let book = Cursor::new(book);
    let region = Region::new(GLOBAL);
    let extracted = extract(book, "hostile.epub").unwrap();
    let allocated = region.change().bytes_allocated;
    assert!(extracted.metadata.package.is_some());
    assert_eq!(&*extracted.traces, traces.as_slice());
    assert!(
        allocated < KEPT_ALLOCATION_BUDGET,
        "allocated {allocated} bytes"
    );
}
