// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod name;
mod sentence;

use core::net::Ipv4Addr;

use calibre_files_core::{
    Address, AttemptFailure, BookFile, BookIndex, BookLength, BookOutcome, DeviceIdentity,
    DiscoveryStatus, InputProblem, IoKind, SessionError, StartSendError,
};
use serde::{Deserialize, Serialize};

pub(crate) use name::last_part;
pub use name::{file_name, shown_path};
pub use sentence::{percent, size, tenths};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Notice {
    /// ```
    /// # use calibre_files_book::Text;
    /// # use calibre_files_core::Address;
    /// # use calibre_files_frontend::Notice;
    /// let at = |address: &str, interface: &str, primary| Address {
    ///     address: address.parse().unwrap(),
    ///     interface: Text::from(interface.to_owned()),
    ///     primary,
    /// };
    /// let addresses = Box::new([at("172.20.0.1", "eth0", false), at("192.168.1.20", "wlan0", true)]);
    /// assert_eq!(
    ///     Notice::Listening { port: 9090, addresses }.to_string(),
    ///     "Listening on port 9090 at 192.168.1.20 (wlan0), 172.20.0.1 (eth0)."
    /// );
    /// let nowhere = Notice::Listening { port: 9090, addresses: Box::new([]) };
    /// assert_eq!(nowhere.to_string(), "Listening on port 9090.");
    /// ```
    Listening {
        port: u16,
        addresses: Box<[Address]>,
    },
    /// ```
    /// # use calibre_files_core::DiscoveryStatus;
    /// # use calibre_files_frontend::Notice;
    /// let said = |status| Notice::Discovery { port: 9090, status }.to_string();
    /// assert_eq!(
    ///     said(DiscoveryStatus::Answering { port: 54982 }),
    ///     "Waiting for a reader: choose \"Connect to calibre\" in KOReader."
    /// );
    /// assert_eq!(
    ///     said(DiscoveryStatus::Unavailable),
    ///     "Discovery is unavailable (another program, such as calibre, holds its ports): set the \
    ///      reader's calibre address to one of the addresses above, port 9090."
    /// );
    /// assert_eq!(
    ///     said(DiscoveryStatus::Off),
    ///     "Discovery is off: set the reader's calibre address to one of the addresses above, port \
    ///      9090."
    /// );
    /// ```
    Discovery {
        port: u16,
        status: DiscoveryStatus,
    },
    /// ```
    /// # use calibre_files_frontend::Notice;
    /// let from = "192.168.1.42".parse().unwrap();
    /// assert_eq!(Notice::ReaderFound { from }.to_string(), "Found a reader at 192.168.1.42.");
    /// ```
    ReaderFound {
        from: Ipv4Addr,
    },
    /// ```
    /// # use calibre_files_frontend::Notice;
    /// let from = "192.168.1.42".parse().unwrap();
    /// assert_eq!(
    ///     Notice::ReaderIgnored { from }.to_string(),
    ///     "Ignored a reader at 192.168.1.42: its address isn't one calibre-files answers."
    /// );
    /// ```
    ReaderIgnored {
        from: Ipv4Addr,
    },
    /// ```
    /// # use calibre_files_core::{DeviceIdentity, DeviceText};
    /// # use calibre_files_frontend::Notice;
    /// # use calibre_files_protocol::PeerText;
    /// let text = |raw| DeviceText::from(&PeerText::from(raw));
    /// let identity = DeviceIdentity {
    ///     name: text("Kobo Libra"),
    ///     app_version: text("v2026.07.1"),
    ///     device_version: text("v2026.07.1"),
    /// };
    /// let from = "192.168.1.42".parse().unwrap();
    /// assert_eq!(
    ///     Notice::Connected { from, identity }.to_string(),
    ///     "Connected to \"Kobo Libra\" at 192.168.1.42 (v2026.07.1)."
    /// );
    /// ```
    Connected {
        from: Ipv4Addr,
        identity: DeviceIdentity,
    },
    /// ```
    /// # use calibre_files_core::{AttemptFailure, DeviceText, HandshakeFailure, SessionError};
    /// # use calibre_files_frontend::Notice;
    /// # use calibre_files_protocol::PeerText;
    /// let from = "192.168.1.42".parse().unwrap();
    /// let said = |reason| Notice::AttemptEnded { from, reason }.to_string();
    /// assert_eq!(said(AttemptFailure::ReaderLeft), "The reader disconnected.");
    /// assert_eq!(
    ///     said(AttemptFailure::Handshake(HandshakeFailure::PasswordMismatch)),
    ///     "A reader at 192.168.1.42 sent the wrong password."
    /// );
    /// let message = DeviceText::from(&PeerText::from("Not now"));
    /// assert_eq!(
    ///     said(AttemptFailure::Handshake(HandshakeFailure::Refused { message })),
    ///     "A reader at 192.168.1.42 refused the connection: Not now"
    /// );
    /// assert_eq!(
    ///     said(AttemptFailure::Handshake(HandshakeFailure::Protocol(SessionError::StreamFailed))),
    ///     "A connection from 192.168.1.42 failed: reading a book failed."
    /// );
    /// ```
    AttemptEnded {
        from: Ipv4Addr,
        reason: AttemptFailure,
    },
    /// ```
    /// # use calibre_files_core::{BookFile, BookIndex, BookLength};
    /// # use calibre_files_frontend::{Notice, Numbered};
    /// let book = Numbered { index: BookIndex(1), of: 2, file: Some(BookFile("/b/Dune.epub".into())) };
    /// let length = BookLength::new(4_250_000).unwrap();
    /// assert_eq!(Notice::Sending { book, length }.to_string(), "Sending 2/2, Dune.epub (4.2 MB).");
    /// ```
    Sending {
        book: Numbered,
        length: BookLength,
    },
    /// ```
    /// # use calibre_files_core::{BookIndex, BookLength};
    /// # use calibre_files_frontend::{Notice, Numbered};
    /// let book = Numbered { index: BookIndex(0), of: 2, file: None };
    /// let length = BookLength::new(1000).unwrap();
    /// assert_eq!(Notice::Progress { book: book.clone(), sent: 199, length }.to_string(), "10% of 1/2.");
    /// let empty = BookLength::new(0).unwrap();
    /// assert_eq!(Notice::Progress { book, sent: 0, length: empty }.to_string(), "100% of 1/2.");
    /// ```
    Progress {
        book: Numbered,
        sent: u64,
        length: BookLength,
    },
    /// ```
    /// # use calibre_files_core::{BookFile, BookIndex, BookOutcome, DeviceText, Fate, IoKind};
    /// # use calibre_files_core::{LeftOut, ListFault};
    /// # use calibre_files_frontend::{Notice, Numbered};
    /// # use calibre_files_protocol::PeerText;
    /// let book = Numbered { index: BookIndex(1), of: 2, file: Some(BookFile("/b/Dune.epub".into())) };
    /// let said = |outcome| Notice::Finished { book: book.clone(), outcome }.to_string();
    /// assert_eq!(said(BookOutcome::Sent(Fate::Delivered)), "Delivered 2/2.");
    /// let message = DeviceText::from(&PeerText::from("Disk full"));
    /// assert_eq!(
    ///     said(BookOutcome::Sent(Fate::Refused { message })),
    ///     "The reader refused 2/2, Dune.epub: Disk full"
    /// );
    /// assert_eq!(
    ///     said(BookOutcome::Sent(Fate::SkippedUnacceptedExtension)),
    ///     "Skipped 2/2, Dune.epub: the reader doesn't accept its format."
    /// );
    /// assert_eq!(
    ///     said(BookOutcome::Sent(Fate::LeftOut { why: LeftOut::DifferentOnReader })),
    ///     "Skipped 2/2, Dune.epub: the reader keeps its different version."
    /// );
    /// assert_eq!(
    ///     said(BookOutcome::Sent(Fate::LeftOut { why: LeftOut::ListUnread(ListFault::Late) })),
    ///     "Skipped 2/2, Dune.epub: it isn't known whether the reader has a different version."
    /// );
    /// assert_eq!(
    ///     said(BookOutcome::Sent(Fate::PossiblyPartial)),
    ///     "2/2, Dune.epub may be incomplete on the reader."
    /// );
    /// assert_eq!(said(BookOutcome::Sent(Fate::NotSent)), "2/2, Dune.epub wasn't sent.");
    /// assert_eq!(
    ///     said(BookOutcome::Unreadable(IoKind::PermissionDenied)),
    ///     "2/2, Dune.epub couldn't be read (PermissionDenied)."
    /// );
    /// assert_eq!(said(BookOutcome::NoExtension), "2/2, Dune.epub has no file extension.");
    /// assert_eq!(said(BookOutcome::TooLarge), "2/2, Dune.epub is too large to send.");
    /// assert_eq!(
    ///     said(BookOutcome::Unnameable),
    ///     "2/2, Dune.epub couldn't be given a name on the reader."
    /// );
    /// ```
    Finished {
        book: Numbered,
        outcome: BookOutcome,
    },
    /// ```
    /// # use calibre_files_frontend::Notice;
    /// assert_eq!(Notice::Stopping.to_string(), "stopping; press Ctrl+C again to stop at once");
    /// ```
    Stopping,
    /// ```
    /// # use calibre_files_frontend::Notice;
    /// assert_eq!(
    ///     Notice::FirewallHint { tcp: 9090, discovery: Some(54982) }.to_string(),
    ///     "Nothing has reached calibre-files yet. If KOReader is trying to connect, a firewall may \
    ///      be blocking it: allow calibre-files on private networks for TCP port 9090 and UDP port \
    ///      54982 (Windows asks the first time it runs)."
    /// );
    /// let tcp_only = Notice::FirewallHint { tcp: 9090, discovery: None }.to_string();
    /// assert!(tcp_only.contains("for TCP port 9090 (Windows"));
    /// ```
    FirewallHint {
        tcp: u16,
        discovery: Option<u16>,
    },
    Ended(EndReason),
    /// ```
    /// # use calibre_files_frontend::Notice;
    /// assert_eq!(Notice::Tally { delivered: 1, of: 2 }.to_string(), "Delivered 1 of 2 book(s).");
    /// ```
    Tally {
        delivered: usize,
        of: usize,
    },
    /// ```
    /// # use calibre_files_frontend::Notice;
    /// assert_eq!(
    ///     Notice::StoppedRespondingAfterEvery.to_string(),
    ///     "warning: the reader stopped responding after receiving every book; all of them are on \
    ///      the reader"
    /// );
    /// ```
    StoppedRespondingAfterEvery,
    /// ```
    /// # use calibre_files_core::BookFile;
    /// # use calibre_files_frontend::Notice;
    /// assert_eq!(
    ///     Notice::PartialBook { file: BookFile("/b/Dune.epub".into()) }.to_string(),
    ///     "The reader may still be waiting for the rest of Dune.epub: disconnect it in KOReader. \
    ///      Sending it again replaces the partial file."
    /// );
    /// ```
    PartialBook {
        file: BookFile,
    },
    /// ```
    /// # use calibre_files_core::{IoKind, StartFailure, StartSendError};
    /// # use calibre_files_frontend::Notice;
    /// let said = |error| Notice::NotStarted(error).to_string();
    /// assert_eq!(said(StartSendError::SessionBusy), "a send is already running");
    /// assert_eq!(said(StartSendError::NoBooks), "no books to send");
    /// assert_eq!(
    ///     said(StartSendError::TooManyBooks { most: 10_000 }),
    ///     "too many books: at most 10000 at once"
    /// );
    /// let failed = |failure| said(StartSendError::NotStarted(failure));
    /// assert_eq!(
    ///     failed(StartFailure::PortInUse { port: 9090 }),
    ///     "port 9090 is in use, perhaps by calibre: close it, or choose another with --port"
    /// );
    /// assert_eq!(
    ///     failed(StartFailure::Bind { port: 9090, kind: IoKind::PermissionDenied }),
    ///     "couldn't listen on port 9090 (PermissionDenied)"
    /// );
    /// assert_eq!(
    ///     failed(StartFailure::Entropy),
    ///     "the OS couldn't supply randomness for the password challenge"
    /// );
    /// assert_eq!(
    ///     failed(StartFailure::Helper { kind: IoKind::Other }),
    ///     "couldn't start the thread that reads books (Other)"
    /// );
    /// ```
    NotStarted(StartSendError),
    /// ```
    /// # use calibre_files_core::{BookFile, InputProblem, IoKind, ProblemKind};
    /// # use calibre_files_frontend::Notice;
    /// let said = |kind| Notice::Problem(InputProblem { book: BookFile("/b/Dune".into()), kind }).to_string();
    /// assert_eq!(said(ProblemKind::NotFound), "/b/Dune: not found");
    /// assert_eq!(said(ProblemKind::NotAFile), "/b/Dune: not a file");
    /// assert_eq!(
    ///     said(ProblemKind::Unreadable(IoKind::PermissionDenied)),
    ///     "/b/Dune: can't be read (PermissionDenied)"
    /// );
    /// assert_eq!(
    ///     said(ProblemKind::NoExtension),
    ///     "/b/Dune: no file extension, so the reader can't tell its format"
    /// );
    /// ```
    Problem(InputProblem),
}

/// Never for a session that simply completed.
///
/// ```
/// # use calibre_files_frontend::{EndReason, Notice};
/// let said = |reason| Notice::Ended(reason).to_string();
/// assert_eq!(said(EndReason::NoReader), "No reader connected in time.");
/// assert_eq!(
///     said(EndReason::GaveUp { attempts: 3 }),
///     "Gave up after 3 failed connection attempts."
/// );
/// assert_eq!(said(EndReason::Declined), "Declined.");
/// assert_eq!(said(EndReason::Unanswered), "Nobody answered the confirmation in time.");
/// assert_eq!(said(EndReason::Cancelled), "Cancelled.");
/// assert_eq!(said(EndReason::StoppedAtOnce), "Stopped at once.");
/// assert_eq!(said(EndReason::StoppedReceiving), "The reader stopped receiving.");
/// assert_eq!(
///     said(EndReason::ListenerFailed(calibre_files_core::IoKind::Other)),
///     "Listening failed (Other)."
/// );
/// assert_eq!(said(EndReason::NothingToSend), "None of these books can be sent.");
/// ```
///
/// ```
/// # use calibre_files_core::{DeviceText, SessionError};
/// # use calibre_files_frontend::{EndReason, Notice};
/// # use calibre_files_protocol::{DecodeError, FrameError, InputKind, Opcode, PeerText};
/// let said = |error| Notice::Ended(EndReason::Failed(error)).to_string();
/// let failed = |clause: &str| format!("The connection failed: {clause}.");
/// assert_eq!(said(SessionError::Frame(FrameError::EmptyPrefix)), failed("a malformed frame"));
/// let decode = SessionError::Decode {
///     awaiting: None,
///     error: DecodeError::UnexpectedOpcode { found: 99 },
/// };
/// assert_eq!(said(decode), failed("a reply that couldn't be read"));
/// assert_eq!(
///     said(SessionError::ReplyTimeout { awaiting: Opcode::Noop }),
///     failed("no reply to Noop in time")
/// );
/// assert_eq!(
///     said(SessionError::PeerClosed { awaiting: None }),
///     failed("the reader closed the connection")
/// );
/// assert_eq!(
///     said(SessionError::UnexpectedFrame { opcode: 99 }),
///     failed("an unexpected message (99)")
/// );
/// let message = DeviceText::from(&PeerText::from("Busy"));
/// assert_eq!(
///     said(SessionError::Refused { awaiting: Opcode::Noop, message }),
///     failed("the reader refused: Busy")
/// );
/// assert_eq!(
///     said(SessionError::OutOfOrderInput { input: InputKind::Confirm }),
///     failed("an internal ordering error")
/// );
/// assert_eq!(said(SessionError::StreamFailed), failed("reading a book failed"));
/// assert_eq!(
///     said(SessionError::Encoding { opcode: Opcode::Noop }),
///     failed("a message couldn't be encoded")
/// );
/// assert_eq!(
///     said(SessionError::RepeatedStaleReply),
///     failed("a reply owed to an earlier connection arrived twice")
/// );
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EndReason {
    NoReader,
    GaveUp { attempts: u8 },
    Declined,
    Unanswered,
    Cancelled,
    StoppedAtOnce,
    Failed(SessionError),
    StoppedReceiving,
    ListenerFailed(IoKind),
    NothingToSend,
}

/// ```
/// # use calibre_files_core::{BookFile, BookIndex};
/// # use calibre_files_frontend::Numbered;
/// let file = Some(BookFile("/books/Dune - Herbert.epub".into()));
/// let second = Numbered { index: BookIndex(1), of: 3, file };
/// assert_eq!(second.to_string(), "2/3, Dune - Herbert.epub");
/// assert_eq!(second.short(), "2/3");
/// assert_eq!(Numbered { file: None, ..second }.to_string(), "2/3, ");
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Numbered {
    pub index: BookIndex,
    pub of: usize,
    /// `None` for an index past the end of the command line.
    pub file: Option<BookFile>,
}
