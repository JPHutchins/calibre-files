// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::future::Future;
use core::pin::Pin;
use std::io;

use futures_lite::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize, Serializer};

use crate::script::Listed;

/// What a recursive async step returns.
pub(crate) type Step<'link, T> = Pin<Box<dyn Future<Output = T> + 'link>>;

const MAX_PREFIX_DIGITS: usize = 6;

const OK: u8 = 0;
const GET_DEVICE_INFORMATION: u8 = 3;
const FREE_SPACE: u8 = 5;
const GET_BOOK_COUNT: u8 = 6;
const SEND_BOOK: u8 = 8;
const GET_INITIALIZATION_INFO: u8 = 9;
const NOOP: u8 = 12;
const DISPLAY_MESSAGE: u8 = 17;
const ERROR: u8 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
    Closed,
    Truncated,
    PrefixTooLong,
    NotAPrefix { byte: u8 },
    Json { category: JsonCategory },
    UnexpectedOpcode { opcode: u8 },
    Io { kind: io::ErrorKind },
}

/// `serde_json::error::Category`, which isn't `PartialEq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonCategory {
    Io,
    Syntax,
    Data,
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FromServer {
    GetInitializationInfo(InitializationInfoArgs),
    GetDeviceInformation,
    GetBookCount(BookCountArgs),
    SendBook(SendBookArgs),
    FreeSpace,
    Noop(NoopArgs),
    DisplayMessage(DisplayMessageArgs),
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InitializationInfoArgs {
    pub(crate) calibre_version: [u16; 3],
    #[serde(rename = "passwordChallenge", default)]
    pub(crate) password_challenge: Option<Box<str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "calibre's wire schema")]
pub(crate) struct BookCountArgs {
    pub(crate) can_stream: bool,
    pub(crate) can_scan: bool,
    pub(crate) will_use_cached_metadata: bool,
    pub(crate) supports_sync: bool,
    pub(crate) can_support_book_format_sync: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "calibre's wire schema")]
pub(crate) struct SendBookArgs {
    pub(crate) lpath: Box<str>,
    pub(crate) length: u64,
    pub(crate) this_book: u32,
    pub(crate) total_books: u32,
    pub(crate) will_stream_books: bool,
    pub(crate) will_stream_binary: bool,
    pub(crate) wants_send_ok_to_sendbook: bool,
    pub(crate) can_support_lpath_changes: bool,
    pub(crate) metadata: SentMetadata,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SentMetadata {
    pub uuid: Box<str>,
    pub lpath: Box<str>,
    pub last_modified: Box<str>,
    pub size: u64,
    pub title: Box<str>,
    pub authors: Box<[Box<str>]>,
    pub author_sort: Box<str>,
    pub tags: Box<[Box<str>]>,
    pub series: Option<Box<str>>,
    pub series_index: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoopArgs {
    #[serde(default)]
    pub(crate) ejecting: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DisplayMessageArgs {
    pub(crate) message_kind: u8,
    pub(crate) message: Box<str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

pub(crate) enum Reply<'a> {
    InitializationInfo(InitializationInfoReply<'a>),
    DeviceInformation(DeviceInformationReply<'a>),
    BookCount { count: u64 },
    Listed(&'a Listed),
    FreeSpace,
    Empty,
    Error { message: &'a str },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[expect(clippy::struct_excessive_bools, reason = "KOReader's wire schema")]
pub(crate) struct InitializationInfoReply<'a> {
    pub(crate) app_name: &'a str,
    pub(crate) accepted_extensions: &'a [Box<str>],
    pub(crate) cache_uses_lpaths: bool,
    pub(crate) can_accept_library_info: bool,
    pub(crate) can_delete_multiple_books: bool,
    pub(crate) can_receive_book_binary: bool,
    pub(crate) can_send_ok_to_sendbook: bool,
    pub(crate) can_stream_books: bool,
    pub(crate) can_stream_metadata: bool,
    pub(crate) can_use_cached_metadata: bool,
    pub(crate) cc_version_number: &'a str,
    pub(crate) cover_height: u32,
    pub(crate) device_kind: &'a str,
    pub(crate) device_name: &'a str,
    pub(crate) extension_path_lengths: ExtensionPathLengths<'a>,
    pub(crate) password_hash: &'a str,
    pub(crate) max_book_content_packet_len: u32,
    pub(crate) use_uuid_file_names: bool,
    #[serde(rename = "versionOK")]
    pub(crate) version_ok: bool,
}

pub(crate) struct ExtensionPathLengths<'a> {
    pub(crate) extensions: &'a [Box<str>],
    pub(crate) length: u32,
}

#[derive(Serialize)]
pub(crate) struct DeviceInformationReply<'a> {
    pub(crate) device_info: DeviceInfo<'a>,
    pub(crate) device_version: &'a str,
    pub(crate) version: &'a str,
}

#[derive(Serialize)]
pub(crate) struct DeviceInfo<'a> {
    pub(crate) device_name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BookCountReply {
    will_stream: bool,
    will_scan: bool,
    count: u64,
}

#[derive(Serialize)]
struct FreeSpaceReply {
    free_space_on_device: u64,
}

#[derive(Serialize)]
struct ErrorReply<'a> {
    message: &'a str,
}

#[derive(Serialize)]
struct EmptyReply {}

impl Serialize for ExtensionPathLengths<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(
            self.extensions
                .iter()
                .map(|extension| (extension, self.length)),
        )
    }
}

impl From<io::Error> for WireError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => Self::Truncated,
            kind => Self::Io { kind },
        }
    }
}

impl From<serde_json::Error> for WireError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json {
            category: match error.classify() {
                serde_json::error::Category::Io => JsonCategory::Io,
                serde_json::error::Category::Syntax => JsonCategory::Syntax,
                serde_json::error::Category::Data => JsonCategory::Data,
                serde_json::error::Category::Eof => JsonCategory::Eof,
            },
        }
    }
}

pub(crate) async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Box<[u8]>, WireError> {
    let length = read_prefix(reader, Vec::new()).await?;
    let mut rest = vec![0_u8; length.saturating_sub(1)];
    reader.read_exact(&mut rest).await?;
    Ok(b"[".iter().copied().chain(rest).collect())
}

/// Consumes the opening `[`.
fn read_prefix<R: AsyncRead + Unpin>(
    reader: &mut R,
    digits: Vec<u8>,
) -> Step<'_, Result<usize, WireError>> {
    Box::pin(async move {
        let mut byte = [0_u8];
        let [next] = match reader.read(&mut byte).await? {
            0 if digits.is_empty() => return Err(WireError::Closed),
            0 => return Err(WireError::Truncated),
            _ => byte,
        };
        match next {
            b'0'..=b'9' if digits.len() < MAX_PREFIX_DIGITS => {
                read_prefix(reader, digits.into_iter().chain([next]).collect()).await
            }
            b'0'..=b'9' => Err(WireError::PrefixTooLong),
            b'[' if !digits.is_empty() => core::str::from_utf8(&digits)
                .ok()
                .and_then(|digits| digits.parse().ok())
                .ok_or(WireError::NotAPrefix { byte: next }),
            _ => Err(WireError::NotAPrefix { byte: next }),
        }
    })
}

pub(crate) fn decode(json: &[u8]) -> Result<FromServer, WireError> {
    let (opcode, IgnoredAny) = serde_json::from_slice::<(u8, IgnoredAny)>(json)?;
    match opcode {
        GET_INITIALIZATION_INFO => body(json).map(FromServer::GetInitializationInfo),
        GET_DEVICE_INFORMATION => {
            body::<Empty>(json).map(|Empty {}| FromServer::GetDeviceInformation)
        }
        GET_BOOK_COUNT => body(json).map(FromServer::GetBookCount),
        SEND_BOOK => body(json).map(FromServer::SendBook),
        FREE_SPACE => body::<Empty>(json).map(|Empty {}| FromServer::FreeSpace),
        NOOP => body(json).map(FromServer::Noop),
        DISPLAY_MESSAGE => body(json).map(FromServer::DisplayMessage),
        opcode => Err(WireError::UnexpectedOpcode { opcode }),
    }
}

fn body<T: DeserializeOwned>(json: &[u8]) -> Result<T, WireError> {
    Ok(serde_json::from_slice::<(u8, T)>(json)?.1)
}

pub(crate) async fn write_reply<W: AsyncWrite + Unpin>(
    writer: &mut W,
    reply: &Reply<'_>,
) -> Result<(), WireError> {
    let json = match reply {
        Reply::InitializationInfo(info) => serde_json::to_string(&(OK, info)),
        Reply::DeviceInformation(info) => serde_json::to_string(&(OK, info)),
        Reply::BookCount { count } => serde_json::to_string(&(
            OK,
            BookCountReply {
                will_stream: true,
                will_scan: true,
                count: *count,
            },
        )),
        Reply::Listed(listed) => serde_json::to_string(&(OK, listed)),
        Reply::FreeSpace => serde_json::to_string(&(
            OK,
            FreeSpaceReply {
                free_space_on_device: 1 << 30,
            },
        )),
        Reply::Empty => serde_json::to_string(&(OK, EmptyReply {})),
        Reply::Error { message } => serde_json::to_string(&(ERROR, ErrorReply { message })),
    }?;
    writer
        .write_all(format!("{length}{json}", length = json.len()).as_bytes())
        .await?;
    Ok(writer.flush().await?)
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;
    use rstest::rstest;

    use super::{FromServer, JsonCategory, NoopArgs, WireError, decode, read_frame};

    #[rstest]
    #[case(b"6[3,{}]", Ok(b"[3,{}]".to_vec()))]
    #[case(b"", Err(WireError::Closed))]
    #[case(b"6[3,", Err(WireError::Truncated))]
    #[case(b"12", Err(WireError::Truncated))]
    #[case(b"1234567[", Err(WireError::PrefixTooLong))]
    #[case(b"[3,{}]", Err(WireError::NotAPrefix { byte: b'[' }))]
    #[case(b"6x", Err(WireError::NotAPrefix { byte: b'x' }))]
    fn frames_read_as_koreader_reads_them(
        #[case] bytes: &[u8],
        #[case] read: Result<Vec<u8>, WireError>,
    ) {
        assert_eq!(block_on(read_frame(&mut &bytes[..])).map(Vec::from), read);
    }

    #[rstest]
    #[case(b"[12,{}]", Ok(FromServer::Noop(NoopArgs { ejecting: false })))]
    #[case(b"[12,{\"ejecting\":true}]", Ok(FromServer::Noop(NoopArgs { ejecting: true })))]
    #[case(b"[5,{}]", Ok(FromServer::FreeSpace))]
    #[case(b"[5,{\"extra\":1}]", Err(WireError::Json { category: JsonCategory::Data }))]
    #[case(b"[1,{}]", Err(WireError::UnexpectedOpcode { opcode: 1 }))]
    fn server_messages_decode_strictly(
        #[case] json: &[u8],
        #[case] decoded: Result<FromServer, WireError>,
    ) {
        assert_eq!(decode(json), decoded);
    }
}
