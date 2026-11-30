// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A reader that answers like KOReader's calibre plugin, with a few scripted variations, and
//! records what it was sent.

use core::net::Ipv4Addr;
use std::io;
use std::net::UdpSocket;
use std::time::Duration;

use async_io::Async;
use futures_lite::{AsyncRead, AsyncReadExt, AsyncWrite, StreamExt, stream};
use sha1::{Digest, Sha1};
use sha2::Sha256;

use crate::wire::{
    self, DeviceInfo, DeviceInformationReply, ExtensionPathLengths, FromServer,
    InitializationInfoReply, NoopArgs, Reply, SentMetadata, WireError, decode, read_frame,
    write_reply,
};

const KOREADER_EXTENSIONS: [&str; 21] = [
    "epub", "fb2", "mobi", "azw", "xps", "doc", "docx", "djv", "djvu", "pdf", "cbz", "htm", "html",
    "xhtml", "pdb", "prc", "rtf", "txt", "md", "chm", "zip",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderScript {
    pub device_name: Box<str>,
    pub version: Box<str>,
    pub password: Option<Box<str>>,
    pub accepted_extensions: Box<[Box<str>]>,
    /// Lpaths answered with `ERROR`, as a reader that refuses the book.
    pub refused: Box<[Box<str>]>,
    /// Open the connection with the empty `OK` a reconnecting KOReader still owes.
    pub opens_with_stale_reply: bool,
    /// Answer `SEND_BOOK`, then hold the link without reading the book, as a reader that hangs.
    pub stalls_on_book: Option<Duration>,
    /// Answer `SEND_BOOK`, wait this long, then read the book, as a reader that pauses.
    pub pauses_on_book: Option<Duration>,
    /// Read each book in pieces, waiting before each, as a slow reader.
    pub trickles_on_book: Option<Trickle>,
    /// Leave the eject unanswered this long, then close, as a reader that stops responding once
    /// it has every book.
    pub holds_eject: Option<Duration>,
}

/// A book read `piece` bytes at a time, with `gap` before each piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trickle {
    pub piece: usize,
    pub gap: Duration,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReceivedBook {
    pub this_book: u32,
    pub total_books: u32,
    pub length: u64,
    pub sha256: [u8; 32],
    pub metadata: SentMetadata,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Ejected,
    /// The server closed the link without an eject.
    Closed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Received {
    pub books: Box<[ReceivedBook]>,
    pub messages: Box<[Box<str>]>,
    pub ending: Ending,
    /// Every message the server sent, in order.
    pub heard: Box<[Heard]>,
}

/// One message from the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// With the challenge it carried and the hash answered.
    InitializationInfo {
        challenge: Option<Box<str>>,
        answer: Box<str>,
    },
    DeviceInformation,
    SendBook,
    FreeSpace,
    Noop,
    Eject,
    Message,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderError {
    Wire(WireError),
    NotAnAnnouncement,
}

/// One message handled.
enum Step {
    Answered,
    Book(ReceivedBook),
    Message(Box<str>),
    End(Ending),
}

impl Default for ReaderScript {
    fn default() -> Self {
        Self {
            device_name: "KOReader (Linux)".into(),
            version: "v2026.07.1".into(),
            password: None,
            accepted_extensions: KOREADER_EXTENSIONS
                .iter()
                .map(|&extension| extension.into())
                .collect(),
            refused: Box::new([]),
            opens_with_stale_reply: false,
            stalls_on_book: None,
            pauses_on_book: None,
            trickles_on_book: None,
            holds_eject: None,
        }
    }
}

impl From<WireError> for ReaderError {
    fn from(error: WireError) -> Self {
        Self::Wire(error)
    }
}

impl From<io::Error> for ReaderError {
    fn from(error: io::Error) -> Self {
        Self::Wire(error.into())
    }
}

/// Broadcast `hello` to `host` on every port and return the session port the first answer
/// announces.
///
/// # Errors
///
/// When the socket fails, or the answer isn't calibre's announcement.
pub async fn discover(host: Ipv4Addr, ports: &[u16]) -> Result<u16, ReaderError> {
    let socket = Async::<UdpSocket>::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    stream::iter(ports)
        .then(|port| socket.send_to(b"hello", (host, *port)))
        .try_collect::<_, _, Vec<_>>()
        .await?;
    announced_port(&answer(&socket, ports.len()).await?).ok_or(ReaderError::NotAnAnnouncement)
}

/// The first datagram, past the resets Windows reports for `hello`s sent to closed ports.
fn answer(socket: &Async<UdpSocket>, resets_left: usize) -> wire::Step<'_, io::Result<Box<[u8]>>> {
    Box::pin(async move {
        let mut datagram = [0_u8; 256];
        match socket.recv_from(&mut datagram).await {
            Ok((length, _)) => Ok(datagram.get(..length).unwrap_or_default().into()),
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset && resets_left > 0 => {
                answer(socket, resets_left.saturating_sub(1)).await
            }
            Err(error) => Err(error),
        }
    })
}

fn announced_port(announcement: &[u8]) -> Option<u16> {
    core::str::from_utf8(announcement)
        .ok()?
        .strip_prefix("calibre wireless device client (on ")?
        .split_once(");")?
        .1
        .rsplit_once(',')?
        .1
        .parse()
        .ok()
}

/// Answer one connection until the server ejects or closes it.
///
/// # Errors
///
/// When a frame is malformed, isn't what the server may send, or the link fails mid-frame.
pub async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    mut link: S,
    script: &ReaderScript,
) -> Result<Received, ReaderError> {
    if script.opens_with_stale_reply {
        write_reply(&mut link, &Reply::Empty).await?;
    }
    let handled: Vec<(Option<Heard>, Step)> = stream::unfold(Some(link), |link| async move {
        let mut link = link?;
        let handled = next(&mut link, script).await;
        let open = matches!(
            handled,
            Ok((_, Step::Answered | Step::Book(_) | Step::Message(_)))
        );
        Some((handled, open.then_some(link)))
    })
    .try_collect()
    .await?;
    let (heard, steps): (Vec<Option<Heard>>, Vec<Step>) = handled.into_iter().unzip();
    Ok(Received {
        heard: heard.into_iter().flatten().collect(),
        ending: steps
            .iter()
            .find_map(|step| match step {
                Step::End(ending) => Some(*ending),
                _ => None,
            })
            .unwrap_or(Ending::Closed),
        messages: steps
            .iter()
            .filter_map(|step| match step {
                Step::Message(message) => Some(message.clone()),
                _ => None,
            })
            .collect(),
        books: steps
            .into_iter()
            .filter_map(|step| match step {
                Step::Book(book) => Some(book),
                _ => None,
            })
            .collect(),
    })
}

async fn next<S: AsyncRead + AsyncWrite + Unpin>(
    link: &mut S,
    script: &ReaderScript,
) -> Result<(Option<Heard>, Step), ReaderError> {
    let message = match read_frame(link).await {
        Err(WireError::Closed) => return Ok((None, Step::End(Ending::Closed))),
        frame => decode(&frame?)?,
    };
    let heard = match &message {
        FromServer::GetInitializationInfo(arguments) => Heard::InitializationInfo {
            challenge: arguments.password_challenge.clone(),
            answer: password_hash(script, arguments.password_challenge.as_deref()).into(),
        },
        FromServer::GetDeviceInformation => Heard::DeviceInformation,
        FromServer::SendBook(_) => Heard::SendBook,
        FromServer::FreeSpace => Heard::FreeSpace,
        FromServer::Noop(NoopArgs { ejecting: false }) => Heard::Noop,
        FromServer::Noop(NoopArgs { ejecting: true }) => Heard::Eject,
        FromServer::DisplayMessage(_) => Heard::Message,
    };
    Ok((Some(heard), handle(link, script, message).await?))
}

async fn handle<S: AsyncRead + AsyncWrite + Unpin>(
    link: &mut S,
    script: &ReaderScript,
    message: FromServer,
) -> Result<Step, ReaderError> {
    use async_io::Timer;

    match message {
        FromServer::GetInitializationInfo(arguments) => {
            let password_hash = password_hash(script, arguments.password_challenge.as_deref());
            answered(
                link,
                &Reply::InitializationInfo(initialization_info(script, &password_hash)),
            )
            .await
        }
        FromServer::GetDeviceInformation => {
            answered(
                link,
                &Reply::DeviceInformation(DeviceInformationReply {
                    device_info: DeviceInfo {
                        device_name: &script.device_name,
                    },
                    device_version: &script.version,
                    version: &script.version,
                }),
            )
            .await
        }
        FromServer::SendBook(book) if script.refused.contains(&book.lpath) => {
            answered(
                link,
                &Reply::Error {
                    message: "refused by the scripted reader",
                },
            )
            .await
        }
        FromServer::SendBook(_) if let Some(stall) = script.stalls_on_book => {
            write_reply(link, &Reply::Empty).await?;
            Timer::after(stall).await;
            Ok(Step::End(Ending::Closed))
        }
        FromServer::SendBook(book) => {
            write_reply(link, &Reply::Empty).await?;
            if let Some(pause) = script.pauses_on_book {
                Timer::after(pause).await;
            }
            let mut bytes = vec![0_u8; usize::try_from(book.length).unwrap_or(usize::MAX)];
            match script.trickles_on_book {
                Some(Trickle { piece, gap }) => {
                    for part in bytes.chunks_mut(piece.max(1)) {
                        Timer::after(gap).await;
                        link.read_exact(part).await?;
                    }
                }
                None => link.read_exact(&mut bytes).await?,
            }
            Ok(Step::Book(ReceivedBook {
                this_book: book.this_book,
                total_books: book.total_books,
                length: book.length,
                sha256: Sha256::digest(&bytes).into(),
                metadata: book.metadata,
            }))
        }
        FromServer::FreeSpace => answered(link, &Reply::FreeSpace).await,
        FromServer::Noop(NoopArgs { ejecting: false }) => answered(link, &Reply::Empty).await,
        FromServer::Noop(NoopArgs { ejecting: true }) if let Some(hold) = script.holds_eject => {
            Timer::after(hold).await;
            Ok(Step::End(Ending::Closed))
        }
        FromServer::Noop(NoopArgs { ejecting: true }) => {
            write_reply(link, &Reply::Empty).await?;
            Ok(Step::End(Ending::Ejected))
        }
        FromServer::DisplayMessage(message) => Ok(Step::Message(message.message)),
    }
}

async fn answered<S: AsyncWrite + Unpin>(
    link: &mut S,
    reply: &Reply<'_>,
) -> Result<Step, ReaderError> {
    write_reply(link, reply).await?;
    Ok(Step::Answered)
}

/// KOReader's answer to a challenge: the hex SHA-1 of the password then the challenge, or empty
/// without either.
fn password_hash(script: &ReaderScript, challenge: Option<&str>) -> String {
    script
        .password
        .as_deref()
        .zip(challenge)
        .map_or_else(String::new, |(password, challenge)| {
            Sha1::digest(format!("{password}{challenge}"))
                .iter()
                .fold(String::new(), |hex, byte| hex + &format!("{byte:02x}"))
        })
}

fn initialization_info<'a>(
    script: &'a ReaderScript,
    password_hash: &'a str,
) -> InitializationInfoReply<'a> {
    InitializationInfoReply {
        app_name: "KOReader",
        accepted_extensions: &script.accepted_extensions,
        cache_uses_lpaths: true,
        can_accept_library_info: true,
        can_delete_multiple_books: true,
        can_receive_book_binary: true,
        can_send_ok_to_sendbook: true,
        can_stream_books: true,
        can_stream_metadata: true,
        can_use_cached_metadata: true,
        cc_version_number: &script.version,
        cover_height: 240,
        device_kind: "Linux",
        device_name: &script.device_name,
        extension_path_lengths: ExtensionPathLengths {
            extensions: &script.accepted_extensions,
            length: 37,
        },
        password_hash,
        max_book_content_packet_len: 4096,
        use_uuid_file_names: false,
        version_ok: true,
    }
}

#[cfg(test)]
mod tests {
    use rstest::rstest;

    use super::{ReaderScript, announced_port, password_hash};
    use crate::DEFAULT_PORT;

    #[rstest]
    #[case(
        format!("calibre wireless device client (on calibre-files);0,{DEFAULT_PORT}"),
        Some(DEFAULT_PORT)
    )]
    #[case("calibre wireless device client (on host;name);8080,9091".into(), Some(9091))]
    #[case(format!("calibre-files;0,{DEFAULT_PORT}"), None)]
    #[case("calibre wireless device client (on calibre-files);0,".into(), None)]
    fn announcements_give_their_session_port(
        #[case] announcement: String,
        #[case] port: Option<u16>,
    ) {
        assert_eq!(announced_port(announcement.as_bytes()), port);
    }

    #[test]
    fn the_password_hash_is_sha1_of_password_then_challenge() {
        let script = ReaderScript {
            password: Some("secret".into()),
            ..ReaderScript::default()
        };
        assert_eq!(
            password_hash(&script, Some("12345")),
            "40ec7247ab11ff90928ea4b3d3763b8310db1213"
        );
        assert_eq!(password_hash(&script, None), "");
        assert_eq!(password_hash(&ReaderScript::default(), Some("12345")), "");
    }
}
