// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The oracle's recorded fixtures, read strictly, and the strict side of decoding.

#![allow(dead_code, clippy::unwrap_used)]

pub mod calibre;
pub mod driver;

use std::path::Path;

use calibre_files_protocol::{Decoded, Frame, FrameDecoder, IgnoredFields};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

/// What the oracle writes in place of a value that differs between recordings.
pub const MASK: &str = "<masked>";
pub const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../oracle/fixtures");

/// What tests and CI require of every decoded message: no field this crate doesn't know.
pub fn strict<T>(decoded: Decoded<T>) -> Result<T, IgnoredFields> {
    if decoded.ignored.is_empty() {
        Ok(decoded.message)
    } else {
        Err(decoded.ignored)
    }
}

/// One frame carrying exactly `body`.
pub fn frame(body: &[u8]) -> Frame {
    let wire = [body.len().to_string().as_bytes(), body].concat();
    let fed = FrameDecoder::default().feed(&wire);
    assert_eq!(fed.frames.len(), 1, "one frame from {wire:?}");
    fed.frames.into_vec().remove(0).unwrap()
}

/// The fixture's JSON for one message, re-serialized compactly by `serde_json`.
pub fn minified(raw: &RawValue) -> Vec<u8> {
    transcoded(raw, serde_json::ser::CompactFormatter)
}

/// The JSON as Python's `json.dumps` writes it by default, with `", "` and `": "` separators.
pub fn python_default(raw: &RawValue) -> Vec<u8> {
    struct PythonDefault;
    impl serde_json::ser::Formatter for PythonDefault {
        fn begin_array_value<W: ?Sized + std::io::Write>(
            &mut self,
            writer: &mut W,
            first: bool,
        ) -> std::io::Result<()> {
            writer.write_all(if first { b"" } else { b", " })
        }
        fn begin_object_key<W: ?Sized + std::io::Write>(
            &mut self,
            writer: &mut W,
            first: bool,
        ) -> std::io::Result<()> {
            writer.write_all(if first { b"" } else { b", " })
        }
        fn begin_object_value<W: ?Sized + std::io::Write>(
            &mut self,
            writer: &mut W,
        ) -> std::io::Result<()> {
            writer.write_all(b": ")
        }
    }
    transcoded(raw, PythonDefault)
}

fn transcoded(raw: &RawValue, formatter: impl serde_json::ser::Formatter) -> Vec<u8> {
    let mut output = Vec::new();
    serde_transcode::transcode(
        &mut serde_json::Deserializer::from_str(raw.get()),
        &mut serde_json::Serializer::with_formatter(&mut output, formatter),
    )
    .unwrap();
    output
}

pub fn read<T: DeserializeOwned>(path: &Path) -> T {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// A recorded connection, as the oracle's proxy saw it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub name: String,
    pub server: Server,
    pub koreader_version: String,
    pub koreader_variant: Variant,
    pub events: Box<[Box<RawValue>]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Server {
    Calibre,
    Oracle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Variant {
    Stable,
    MasterPlugin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    ServerToClient,
    ClientToServer,
}

pub struct RecordedFrame {
    pub length: u64,
    pub message: Box<RawValue>,
    pub sender: Sender,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sender {
    Server(Server),
    Reader,
}

/// One recorded event, by its `kind`.
pub enum Event {
    Chunk,
    Raw {
        length: u64,
    },
    Close,
    Request {
        message: Box<RawValue>,
    },
    Answer {
        kind: AnswerKind,
        message: Box<RawValue>,
    },
    ClientNoop {
        message: Box<RawValue>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum AnswerKind {
    #[serde(rename = "initialization_info_answer")]
    InitializationInfo,
    #[serde(rename = "device_information_answer")]
    DeviceInformation,
    #[serde(rename = "empty_answer")]
    Empty,
    #[serde(rename = "free_space_answer")]
    FreeSpace,
    #[serde(rename = "book_count_answer")]
    BookCount,
    #[serde(rename = "book_id_answer")]
    BookId,
    #[serde(rename = "book_metadata_answer")]
    BookMetadata,
    #[serde(rename = "stale_reply")]
    StaleReply,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Chunk,
    Raw,
    Close,
    Request,
    ClientNoop,
    #[serde(untagged)]
    Answer(AnswerKind),
}

#[derive(Deserialize)]
struct Head {
    kind: Kind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChunkEvent {
    #[serde(rename = "kind")]
    _kind: String,
    #[serde(rename = "t_ms")]
    _t_ms: f64,
    #[serde(rename = "direction")]
    _direction: Direction,
    #[serde(rename = "size")]
    _size: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEvent {
    #[serde(rename = "kind")]
    _kind: String,
    #[serde(rename = "t_ms")]
    _t_ms: f64,
    length: u64,
    #[serde(rename = "sha256")]
    _sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseEvent {
    #[serde(rename = "kind")]
    _kind: String,
    #[serde(rename = "t_ms")]
    _t_ms: f64,
    #[serde(rename = "direction")]
    _direction: Direction,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageEvent {
    #[serde(rename = "kind")]
    _kind: String,
    #[serde(rename = "t_ms")]
    _t_ms: f64,
    length: u64,
    message: Box<RawValue>,
}

impl Session {
    pub fn events(&self) -> impl Iterator<Item = Event> + '_ {
        self.events.iter().map(|raw| event(raw))
    }

    /// Each recorded frame's payload, the length the recording gives it, and who sent it.
    pub fn frames(&self) -> impl Iterator<Item = RecordedFrame> + '_ {
        self.events.iter().filter_map(|raw| {
            let sender = match serde_json::from_str::<Head>(raw.get()).unwrap().kind {
                Kind::Request => Sender::Server(self.server),
                Kind::ClientNoop | Kind::Answer(_) => Sender::Reader,
                Kind::Chunk | Kind::Raw | Kind::Close => return None,
            };
            let event = serde_json::from_str::<MessageEvent>(raw.get()).unwrap();
            Some(RecordedFrame {
                length: event.length,
                message: event.message,
                sender,
            })
        })
    }
}

fn event(raw: &RawValue) -> Event {
    let parse = |raw: &RawValue| {
        serde_json::from_str::<MessageEvent>(raw.get())
            .unwrap()
            .message
    };
    match serde_json::from_str::<Head>(raw.get()).unwrap().kind {
        Kind::Chunk => serde_json::from_str::<ChunkEvent>(raw.get())
            .map(|_| Event::Chunk)
            .unwrap(),
        Kind::Raw => Event::Raw {
            length: serde_json::from_str::<RawEvent>(raw.get()).unwrap().length,
        },
        Kind::Close => serde_json::from_str::<CloseEvent>(raw.get())
            .map(|_| Event::Close)
            .unwrap(),
        Kind::Request => Event::Request {
            message: parse(raw),
        },
        Kind::ClientNoop => Event::ClientNoop {
            message: parse(raw),
        },
        Kind::Answer(kind) => Event::Answer {
            kind,
            message: parse(raw),
        },
    }
}

/// A probe fixture: its checks, how the reader answered each connection, and the connections.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeFile {
    pub probe: String,
    pub variant: Variant,
    pub checks: Box<[Check]>,
    pub outcomes: Box<[Outcome]>,
    pub sessions: Box<[Session]>,
    pub unscripted_connections: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub name: String,
    pub expected: bool,
    pub observed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub init: Reply,
    #[serde(default)]
    pub password_hash: Option<String>,
    #[serde(default)]
    pub device_information: Option<Reply>,
    #[serde(default)]
    pub closed_by_koreader: Option<bool>,
    #[serde(default)]
    pub held: Option<Held>,
    #[serde(default)]
    pub keepalives_answered: Option<u32>,
    #[serde(default)]
    pub stale_reply: Option<Reply>,
    #[serde(default)]
    pub set_calibre_device_info: Option<Reply>,
    pub send_book: Box<[Reply]>,
    #[serde(default)]
    pub free_space: Option<Reply>,
    pub listed: Box<[String]>,
    pub listed_titles: Box<[String]>,
    #[serde(default)]
    pub eject: Option<Reply>,
}

/// How the reader kept a link the server held open after the handshake.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    Connected,
    PartingNoop,
    Closed,
    Unanswered,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub kind: ReplyKind,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum ReplyKind {
    #[serde(rename = "OK")]
    Ok,
    #[serde(rename = "ERROR")]
    Error,
    #[serde(rename = "SILENT")]
    Silent,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveryFile {
    pub koreader_hello: String,
    pub koreader_source_port: u16,
    pub calibre_broadcast_port: u16,
    pub announcement: Announcement,
    pub session: Session,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Announcement {
    pub host: String,
    pub content_server_port: String,
    pub wireless_port: u16,
}

/// Every recorded connection in a fixture file, whichever of the three kinds it is.
pub fn sessions(path: &Path) -> Box<[Session]> {
    match path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
    {
        Some("sessions") => Box::new([read::<Session>(path)]),
        Some("probes") => read::<ProbeFile>(path).sessions,
        _ => Box::new([read::<DiscoveryFile>(path).session]),
    }
}
