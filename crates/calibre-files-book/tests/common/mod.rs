// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Zip archives assembled byte by byte, so a test can declare whatever sizes and counts it likes.

#![allow(dead_code)]

use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;

pub const STORE: u16 = 0;
pub const DEFLATE: u16 = 8;

pub struct Member {
    pub name: String,
    pub method: u16,
    pub body: Vec<u8>,
    pub crc: u32,
    pub compressed: u32,
    pub uncompressed: u32,
}

impl Member {
    pub fn stored(name: &str, data: &[u8]) -> Self {
        Self {
            name: name.into(),
            method: STORE,
            body: data.to_vec(),
            crc: rawzip::crc32(data),
            compressed: u32::try_from(data.len()).unwrap(),
            uncompressed: u32::try_from(data.len()).unwrap(),
        }
    }

    pub fn deflated(name: &str, data: &[u8]) -> Self {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(data).unwrap();
        let body = encoder.finish().unwrap();
        Self {
            name: name.into(),
            method: DEFLATE,
            crc: rawzip::crc32(data),
            compressed: u32::try_from(body.len()).unwrap(),
            uncompressed: u32::try_from(data.len()).unwrap(),
            body,
        }
    }

    pub fn declaring(self, uncompressed: u32) -> Self {
        Self {
            uncompressed,
            ..self
        }
    }
}

pub fn eocd(entries: u16, directory_size: u32, directory_offset: u32) -> Vec<u8> {
    [
        &b"PK\x05\x06"[..],
        &0_u16.to_le_bytes(),
        &0_u16.to_le_bytes(),
        &entries.to_le_bytes(),
        &entries.to_le_bytes(),
        &directory_size.to_le_bytes(),
        &directory_offset.to_le_bytes(),
        &0_u16.to_le_bytes(),
    ]
    .concat()
}

/// Local headers and bodies, then the central directory, then `tail` in place of the EOCD.
pub fn archive_with_tail(
    members: &[Member],
    tail: impl FnOnce(u16, u32, u32) -> Vec<u8>,
) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut offsets = Vec::new();
    for member in members {
        offsets.push(u32::try_from(bytes.len()).unwrap());
        bytes.extend_from_slice(&header(*b"PK\x03\x04", member, None));
        bytes.extend_from_slice(&member.body);
    }
    let directory_offset = u32::try_from(bytes.len()).unwrap();
    for (member, offset) in members.iter().zip(offsets) {
        bytes.extend_from_slice(&header(*b"PK\x01\x02", member, Some(offset)));
    }
    let directory_size = u32::try_from(bytes.len()).unwrap() - directory_offset;
    let tail = tail(
        u16::try_from(members.len()).unwrap(),
        directory_size,
        directory_offset,
    );
    bytes.extend_from_slice(&tail);
    bytes
}

pub fn archive(members: &[Member]) -> Vec<u8> {
    archive_with_tail(members, eocd)
}

fn header(signature: [u8; 4], member: &Member, central_offset: Option<u32>) -> Vec<u8> {
    let name = member.name.as_bytes();
    let common = [
        &20_u16.to_le_bytes()[..],
        &0_u16.to_le_bytes(),
        &member.method.to_le_bytes(),
        &0_u16.to_le_bytes(),
        &0x21_u16.to_le_bytes(),
        &member.crc.to_le_bytes(),
        &member.compressed.to_le_bytes(),
        &member.uncompressed.to_le_bytes(),
        &u16::try_from(name.len()).unwrap().to_le_bytes(),
        &0_u16.to_le_bytes(),
    ]
    .concat();
    match central_offset {
        None => [&signature[..], &common, name].concat(),
        Some(offset) => [
            &signature[..],
            &20_u16.to_le_bytes(),
            &common,
            &0_u16.to_le_bytes(),
            &0_u16.to_le_bytes(),
            &0_u16.to_le_bytes(),
            &0_u32.to_le_bytes(),
            &offset.to_le_bytes(),
            name,
        ]
        .concat(),
    }
}

pub const CONTAINER: &str = r#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#;

pub fn opf(metadata: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf">{metadata}</metadata><manifest/><spine/></package>"#
    )
}

pub fn epub(opf: Member) -> Vec<u8> {
    archive(&[
        Member::stored("mimetype", b"application/epub+zip"),
        Member::deflated("META-INF/container.xml", CONTAINER.as_bytes()),
        opf,
    ])
}

pub fn epub_with_opf(opf_xml: &str) -> Vec<u8> {
    epub(Member::deflated("OEBPS/content.opf", opf_xml.as_bytes()))
}
