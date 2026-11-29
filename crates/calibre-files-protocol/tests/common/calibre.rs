// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What real calibre sends, and the reader answers, that calibre-files never sends or reads:
//! test-only types, so every recorded frame still decodes strictly.

use calibre_files_protocol::{
    DecodeError, Empty, Frame, KeyedSlice, Opcode, decode_answer, decode_unprompted, opcode_of,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::strict;

/// A field calibre may leave out, send as `null`, or set.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Field<T> {
    #[default]
    Absent,
    Null,
    Value(T),
}

impl<T> Field<T> {
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Value(value) => Some(value),
            Self::Absent | Self::Null => None,
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Field<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<T>::deserialize(deserializer).map(|value| value.map_or(Self::Null, Self::Value))
    }
}

impl<T: Serialize> Serialize for Field<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Absent | Self::Null => serializer.serialize_none(),
            Self::Value(value) => value.serialize(serializer),
        }
    }
}

/// A map seen only empty so far: anything inside it is an unknown field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unobserved {}

/// Any message a server sent in a recording, real calibre's or the oracle's.
#[derive(Clone, Debug, PartialEq)]
pub enum AnyRequest {
    GetInitializationInfo(InitializationInfoArgs),
    GetDeviceInformation(Empty),
    SetCalibreDeviceInfo(DriveInfo),
    FreeSpace(Empty),
    SetLibraryInfo(Box<LibraryInfoArgs>),
    GetBookCount(BookCountArgs),
    Noop(NoopArgs),
    SendBook(Box<SendBookArgs>),
    SendBooklists(BooklistsArgs),
    DisplayMessage(DisplayMessageArgs),
}

/// Why a recorded server frame isn't an [`AnyRequest`].
#[derive(Debug)]
pub enum RequestError {
    Decode(DecodeError),
    Unknown(calibre_files_protocol::IgnoredFields),
    Opcode(u8),
}

impl AnyRequest {
    pub fn decode(frame: &Frame) -> Result<Self, RequestError> {
        let opcode = opcode_of(frame).map_err(RequestError::Decode)?;
        match Opcode::try_from(opcode).map_err(RequestError::Opcode)? {
            Opcode::GetInitializationInfo => {
                args(frame, Opcode::GetInitializationInfo).map(Self::GetInitializationInfo)
            }
            Opcode::GetDeviceInformation => {
                args(frame, Opcode::GetDeviceInformation).map(Self::GetDeviceInformation)
            }
            Opcode::SetCalibreDeviceInfo => {
                args(frame, Opcode::SetCalibreDeviceInfo).map(Self::SetCalibreDeviceInfo)
            }
            Opcode::FreeSpace => args(frame, Opcode::FreeSpace).map(Self::FreeSpace),
            Opcode::SetLibraryInfo => args(frame, Opcode::SetLibraryInfo).map(Self::SetLibraryInfo),
            Opcode::GetBookCount => args(frame, Opcode::GetBookCount).map(Self::GetBookCount),
            Opcode::Noop => args(frame, Opcode::Noop).map(Self::Noop),
            Opcode::SendBook => args(frame, Opcode::SendBook).map(Self::SendBook),
            Opcode::SendBooklists => args(frame, Opcode::SendBooklists).map(Self::SendBooklists),
            Opcode::DisplayMessage => args(frame, Opcode::DisplayMessage).map(Self::DisplayMessage),
            other => Err(RequestError::Opcode(u8::from(other))),
        }
    }

    pub fn opcode(&self) -> Opcode {
        match self {
            Self::GetInitializationInfo(_) => Opcode::GetInitializationInfo,
            Self::GetDeviceInformation(_) => Opcode::GetDeviceInformation,
            Self::SetCalibreDeviceInfo(_) => Opcode::SetCalibreDeviceInfo,
            Self::FreeSpace(_) => Opcode::FreeSpace,
            Self::SetLibraryInfo(_) => Opcode::SetLibraryInfo,
            Self::GetBookCount(_) => Opcode::GetBookCount,
            Self::Noop(_) => Opcode::Noop,
            Self::SendBook(_) => Opcode::SendBook,
            Self::SendBooklists(_) => Opcode::SendBooklists,
            Self::DisplayMessage(_) => Opcode::DisplayMessage,
        }
    }
}

fn args<T: DeserializeOwned>(frame: &Frame, opcode: Opcode) -> Result<T, RequestError> {
    strict(decode_unprompted::<T>(frame, opcode).map_err(RequestError::Decode)?)
        .map_err(RequestError::Unknown)
}

/// Decode a reply strictly, as the payload type its request implies.
pub fn answer<T: DeserializeOwned>(
    frame: &Frame,
) -> Result<calibre_files_protocol::Answer<T>, RequestError> {
    strict(decode_answer::<T>(frame).map_err(RequestError::Decode)?).map_err(RequestError::Unknown)
}

impl Serialize for AnyRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::GetInitializationInfo(args) => (self.opcode(), args).serialize(serializer),
            Self::GetDeviceInformation(args) | Self::FreeSpace(args) => {
                (self.opcode(), args).serialize(serializer)
            }
            Self::SetCalibreDeviceInfo(args) => (self.opcode(), args).serialize(serializer),
            Self::SetLibraryInfo(args) => (self.opcode(), args).serialize(serializer),
            Self::GetBookCount(args) => (self.opcode(), args).serialize(serializer),
            Self::Noop(args) => (self.opcode(), args).serialize(serializer),
            Self::SendBook(args) => (self.opcode(), args).serialize(serializer),
            Self::SendBooklists(args) => (self.opcode(), args).serialize(serializer),
            Self::DisplayMessage(args) => (self.opcode(), args).serialize(serializer),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InitializationInfoArgs {
    pub calibre_version: [u16; 3],
    #[serde(
        rename = "passwordChallenge",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub password_challenge: Field<String>,
    #[serde(
        rename = "serverProtocolVersion",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub server_protocol_version: Field<u32>,
    #[serde(
        rename = "validExtensions",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub valid_extensions: Field<Box<[String]>>,
    #[serde(
        rename = "currentLibraryName",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub current_library_name: Field<String>,
    #[serde(
        rename = "currentLibraryUUID",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub current_library_uuid: Field<String>,
    #[serde(
        rename = "pubdateFormat",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub pubdate_format: Field<String>,
    #[serde(
        rename = "timestampFormat",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub timestamp_format: Field<String>,
    #[serde(
        rename = "lastModifiedFormat",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub last_modified_format: Field<String>,
    #[serde(
        rename = "canSupportUpdateBooks",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub can_support_update_books: Field<bool>,
    #[serde(
        rename = "canSupportLpathChanges",
        default,
        skip_serializing_if = "Field::is_absent"
    )]
    pub can_support_lpath_changes: Field<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DriveInfo {
    pub device_name: Option<String>,
    pub device_store_uuid: Option<String>,
    pub location_code: String,
    pub prefix: String,
    pub calibre_version: String,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub last_library_uuid: Field<String>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub date_last_connected: Field<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryInfoArgs {
    #[serde(rename = "libraryName")]
    pub library_name: Option<String>,
    #[serde(rename = "libraryUuid")]
    pub library_uuid: String,
    #[serde(rename = "fieldMetadata")]
    pub field_metadata: KeyedSlice<String, FieldMetadata>,
    #[serde(rename = "otherInfo")]
    pub other_info: OtherInfo,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[expect(clippy::struct_excessive_bools, reason = "calibre's wire schema")]
pub struct FieldMetadata {
    pub table: Option<String>,
    pub column: Option<String>,
    pub datatype: Option<String>,
    pub is_multiple: IsMultiple,
    pub kind: String,
    pub name: Option<String>,
    pub search_terms: Box<[String]>,
    pub is_custom: bool,
    pub is_category: bool,
    pub is_csp: bool,
    pub label: String,
    pub display: Display,
    pub is_editable: bool,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub rec_index: Field<u32>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub link_column: Field<String>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub category_sort: Field<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IsMultiple {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub cache_to_list: Field<String>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub ui_to_list: Field<String>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub list_to_ui: Field<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Display {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub date_format: Field<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OtherInfo {
    pub id_link_rules: KeyedSlice<String, Unobserved>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools, reason = "calibre's wire schema")]
pub struct BookCountArgs {
    pub can_stream: bool,
    pub can_scan: bool,
    pub will_use_cached_metadata: bool,
    pub supports_sync: bool,
    pub can_support_book_format_sync: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoopArgs {
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub ejecting: Field<bool>,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub count: Field<u32>,
    #[serde(rename = "priKey", default, skip_serializing_if = "Field::is_absent")]
    pub pri_key: Field<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools, reason = "calibre's wire schema")]
pub struct SendBookArgs {
    pub lpath: String,
    pub length: u64,
    pub this_book: u32,
    pub total_books: u32,
    pub will_stream_books: bool,
    pub will_stream_binary: bool,
    pub wants_send_ok_to_sendbook: bool,
    pub can_support_lpath_changes: bool,
    #[serde(default, skip_serializing_if = "Field::is_absent")]
    pub metadata: Field<BookMetadata>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BooklistsArgs {
    pub count: u32,
    pub collections: KeyedSlice<String, Unobserved>,
    pub will_stream_metadata: bool,
    pub supports_sync: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayMessageArgs {
    pub message_kind: u8,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thumbnail(pub u32, pub u32, pub String);

macro_rules! optional {
    ($(#[$attribute:meta])* pub struct $name:ident { $($field:ident: $type:ty $(= $rename:literal)?,)* }) => {
        $(#[$attribute])*
        pub struct $name {
            $(
                #[serde(default, skip_serializing_if = "Field::is_absent" $(, rename = $rename)?)]
                pub $field: Field<$type>,
            )*
        }
    };
}

optional! {
    /// calibre's `JsonCodec` encoding of a book; every field optional, since probes send subsets.
    #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
    pub struct BookMetadata {
        uuid: String,
        lpath: String,
        last_modified: String,
        size: u64,
        title: String,
        authors: Box<[String]>,
        author_sort: String,
        tags: Box<[String]>,
        series: String,
        series_index: f64,
        thumbnail: Thumbnail,
        author_sort_map: KeyedSlice<String, String>,
        user_categories: KeyedSlice<String, Unobserved>,
        identifiers: KeyedSlice<String, String>,
        db_id: u64,
        user_metadata: KeyedSlice<String, Unobserved>,
        rating: f64,
        languages: Box<[String]>,
        pubdate: String,
        mime: String,
        timestamp: String,
        rights: String,
        cover: String,
        application_id: u64,
        link_maps: KeyedSlice<String, Unobserved>,
        pages: u64,
        publication_type: String,
        publisher: String,
        title_sort: String,
        book_producer: String,
        comments: String,
        series_sort: String = "_series_sort_",
    }
}

optional! {
    /// A book as the reader keeps it, and its reply to a `priKey` NOOP.
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct KeptMetadata {
        uuid: String,
        lpath: String,
        last_modified: String,
        size: u64,
        title: String,
        authors: Box<[String]>,
        author_sort: String,
        tags: Box<[String]>,
        series: String,
        series_index: f64,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BookCountReply {
    pub count: u32,
    #[serde(rename = "willStream")]
    pub will_stream: bool,
    #[serde(rename = "willScan")]
    pub will_scan: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BookIdReply {
    #[serde(rename = "priKey")]
    pub pri_key: u32,
    pub uuid: Option<String>,
    pub lpath: Option<String>,
    pub last_modified: Option<String>,
}
