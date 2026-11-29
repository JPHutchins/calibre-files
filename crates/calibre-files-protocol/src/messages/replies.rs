// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::{Deserialize, Serialize};

use super::KeyedSlice;
use crate::PeerText;

/// The reader's answer to `GET_INITIALIZATION_INFO`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools, reason = "the reader's wire schema")]
pub struct InitializationInfoReply {
    pub app_name: PeerText,
    pub accepted_extensions: Box<[PeerText]>,
    pub cache_uses_lpaths: bool,
    pub can_accept_library_info: bool,
    pub can_delete_multiple_books: bool,
    pub can_receive_book_binary: bool,
    pub can_send_ok_to_sendbook: bool,
    pub can_stream_books: bool,
    pub can_stream_metadata: bool,
    pub can_use_cached_metadata: bool,
    pub cc_version_number: PeerText,
    pub cover_height: u32,
    pub device_kind: PeerText,
    pub device_name: PeerText,
    pub extension_path_lengths: KeyedSlice<PeerText, u32>,
    pub password_hash: PasswordHash,
    pub max_book_content_packet_len: u32,
    pub use_uuid_file_names: bool,
    #[serde(rename = "versionOK")]
    pub version_ok: bool,
}

/// What the reader computed from the password challenge; never displayed or logged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PasswordHash(Box<str>);

/// The reader's answer to `GET_DEVICE_INFORMATION`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInformationReply {
    pub device_info: DeviceInfo,
    pub device_version: PeerText,
    pub version: PeerText,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_name: PeerText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_store_uuid: Option<PeerText>,
}

/// The reader's answer to `FREE_SPACE`, which serves only as a barrier: any number, or none, will do.
///
/// ```
/// use calibre_files_protocol::FreeSpaceReply;
///
/// for json in [r#"{"free_space_on_device":0}"#, r#"{"free_space_on_device":-1.5}"#, "{}"] {
///     assert!(serde_json::from_str::<FreeSpaceReply>(json).is_ok());
/// }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreeSpaceReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    free_space_on_device: Option<serde_json::Number>,
}

/// Proof that the reader answered a `FREE_SPACE` sent after the last book's bytes.
#[derive(Debug)]
pub(crate) struct FreeSpaceBarrier(());

/// The payload of an `ERROR` reply.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorReply {
    pub message: PeerText,
}

/// An empty JSON object, the payload of most `OK` replies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Empty {}

impl FreeSpaceBarrier {
    pub(crate) fn answered(_reply: &super::Answer<FreeSpaceReply>) -> Self {
        Self(())
    }
}

impl PasswordHash {
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Debug for PasswordHash {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str("PasswordHash(..)")
    }
}
