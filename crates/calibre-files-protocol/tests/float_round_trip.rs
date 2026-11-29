// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A number the reader sends decodes to the float nearest it, so decoding what was encoded gives
//! the same reply back.

#![allow(clippy::unwrap_used)]

mod common;

use calibre_files_protocol::{FreeSpaceReply, decode_answer};
use common::frame;
use rstest::rstest;

/// A `FREE_SPACE` answer the reply fuzz target found: an 80-digit integer between newlines, byte
/// for byte.
fn eighty_digit_free_space() -> Vec<u8> {
    [
        &b"[0,"[..],
        &[b'\n'; 14],
        b"[",
        &[b'2'; 80],
        &[b'\n'; 8],
        b"]",
        &[b'\n'; 3],
        b"]",
        &[b'\n'; 2],
    ]
    .concat()
}

/// Another the nightly fuzz job found: a negative 32-digit integer between tabs, byte for byte.
fn negative_thirty_two_digit_free_space() -> Vec<u8> {
    [&b"[0,\r[-"[..], &[b'3'; 31], b"1", &[b'\t'; 5], b"]\t]\r"].concat()
}

#[rstest]
#[case::eighty_digits(eighty_digit_free_space(), 113)]
#[case::negative_thirty_two_digits(negative_thirty_two_digit_free_space(), 47)]
fn a_free_space_survives_decode_encode_decode(#[case] body: Vec<u8>, #[case] length: usize) {
    assert_eq!(body.len(), length);
    let decoded = decode_answer::<FreeSpaceReply>(&frame(&body))
        .unwrap()
        .message;
    let encoded = serde_json::to_vec(&decoded).unwrap();
    let again = decode_answer::<FreeSpaceReply>(&frame(&encoded))
        .unwrap()
        .message;
    assert_eq!(again, decoded);
}
