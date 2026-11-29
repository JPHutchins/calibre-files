// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! An unknown field at any depth of any shipped reply is named by the lenient decode, which still
//! yields the message, and rejected by the strict check tests use.

#![allow(clippy::unwrap_used)]

mod common;

use calibre_files_protocol::{
    Answer, DecodeError, DeviceInformationReply, Empty, ErrorReply, FreeSpaceReply,
    InitializationInfoReply, JsonCategory, Opcode, decode_answer, decode_unprompted,
};
use common::{frame, strict};
use rstest::rstest;
use serde::de::DeserializeOwned;

const INITIALIZATION_INFO: &str = r#"{"appName":"KOReader","acceptedExtensions":["epub"],"cacheUsesLpaths":true,"canAcceptLibraryInfo":true,"canDeleteMultipleBooks":true,"canReceiveBookBinary":true,"canSendOkToSendbook":true,"canStreamBooks":true,"canStreamMetadata":true,"canUseCachedMetadata":true,"ccVersionNumber":"v2026.07.1","coverHeight":240,"deviceKind":"Linux","deviceName":"KOReader (Linux)","extensionPathLengths":{"epub":37},"passwordHash":"","maxBookContentPacketLen":4096,"useUuidFileNames":false,"versionOK":true"#;
const DEVICE_INFORMATION_HEAD: &str = r#"{"device_info":{"device_name":"KOReader (Linux)""#;
const DEVICE_INFORMATION_TAIL: &str = r#"},"device_version":"v2026.07.1","version":"v2026.07.1""#;

fn ignored_names<T: DeserializeOwned>(body: &str) -> Vec<String> {
    let decoded = decode_answer::<T>(&frame(body.as_bytes())).unwrap();
    let names = decoded
        .ignored
        .names
        .iter()
        .map(|name| name.as_str().to_owned())
        .collect();
    assert!(strict(decoded).is_err());
    names
}

#[rstest]
#[case::initialization_info_args(
    ignored_names::<InitializationInfoReply>(&format!(r#"[0,{INITIALIZATION_INFO},"isNew":1}}]"#)),
    "1.isNew"
)]
#[case::device_information_args(
    ignored_names::<DeviceInformationReply>(&format!(r#"[0,{DEVICE_INFORMATION_HEAD}{DEVICE_INFORMATION_TAIL},"isNew":1}}]"#)),
    "1.isNew"
)]
#[case::device_information_device_info(
    ignored_names::<DeviceInformationReply>(&format!(r#"[0,{DEVICE_INFORMATION_HEAD},"isNew":[1]{DEVICE_INFORMATION_TAIL}}}]"#)),
    "1.device_info.isNew"
)]
#[case::free_space(ignored_names::<FreeSpaceReply>(r#"[0,{"free_space_on_device":1,"isNew":{}}]"#), "1.isNew")]
#[case::empty(ignored_names::<Empty>(r#"[0,{"isNew":null}]"#), "1.isNew")]
#[case::error(ignored_names::<Empty>(r#"[20,{"message":"no","isNew":"x"}]"#), "1.isNew")]
fn an_unknown_field_is_named_and_rejected_strictly(
    #[case] names: Vec<String>,
    #[case] expected: &str,
) {
    assert_eq!(names, [expected]);
}

#[test]
fn the_parting_noop_names_an_unknown_field() {
    let decoded =
        decode_unprompted::<Empty>(&frame(br#"[12,{"isNew":true}]"#), Opcode::Noop).unwrap();
    assert_eq!(decoded.ignored.count, 1);
    assert!(strict(decoded).is_err());
}

#[test]
fn the_lenient_decode_still_yields_the_message() {
    let decoded =
        decode_answer::<ErrorReply>(&frame(br#"[20,{"message":"no","isNew":"x"}]"#)).unwrap();
    assert!(matches!(decoded.message, Answer::Error(_)));
}

#[test]
fn ignored_names_are_capped_and_counted() {
    let body = format!(
        "[0,{{{fields}}}]",
        fields = (0..20)
            .map(|index| format!(r#""unknown{index}":0"#))
            .collect::<Vec<_>>()
            .join(",")
    );
    let ignored = decode_answer::<Empty>(&frame(body.as_bytes()))
        .unwrap()
        .ignored;
    assert_eq!(ignored.count, 20);
    assert_eq!(
        ignored.names.len(),
        calibre_files_protocol::IgnoredFields::MAX_NAMES
    );
}

#[test]
fn an_overlong_unknown_name_is_cut() {
    let body = format!(r#"[0,{{"{name}":0}}]"#, name = "n".repeat(1000));
    let ignored = decode_answer::<Empty>(&frame(body.as_bytes()))
        .unwrap()
        .ignored;
    assert_eq!(
        ignored.names.first().map(|name| name.as_str().len()),
        Some(calibre_files_protocol::FieldName::MAX_BYTES)
    );
}

#[rstest]
#[case::extra_element(b"[0,{},1]")]
#[case::missing_payload(b"[0]")]
fn a_reply_that_is_not_two_elements_fails_in_both_modes(#[case] body: &[u8]) {
    assert!(matches!(
        decode_answer::<Empty>(&frame(body)),
        Err(DecodeError::NotAMessage(_))
    ));
}

#[test]
fn an_unexpected_opcode_is_named() {
    assert_eq!(
        decode_answer::<Empty>(&frame(b"[12,{}]")),
        Err(DecodeError::UnexpectedOpcode { found: 12 })
    );
}

#[test]
fn a_known_field_of_the_wrong_type_fails() {
    assert!(matches!(
        decode_answer::<FreeSpaceReply>(&frame(br#"[0,{"free_space_on_device":"lots"}]"#)),
        Err(DecodeError::Payload(fault)) if fault.category == JsonCategory::Data
    ));
}

#[test]
fn a_repeated_key_in_a_keyed_object_fails() {
    let body =
        format!("[0,{INITIALIZATION_INFO}}}]").replace(r#"{"epub":37}"#, r#"{"epub":37,"epub":4}"#);
    assert!(decode_answer::<InitializationInfoReply>(&frame(body.as_bytes())).is_err());
}
