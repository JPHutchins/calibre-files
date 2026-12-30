// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Device text arrives sanitized by the core and is written as is.

use core::fmt::{self, Formatter};

use calibre_files_core::{
    Address, AttemptFailure, BookOutcome, DiscoveryStatus, Fate, HandshakeFailure, InputProblem,
    LeftOut, ProblemKind, SessionError, StartFailure, StartSendError,
};

use super::name::file_name;
use super::{EndReason, Notice, Numbered};
use crate::view::OnReader;

const UNKNOWN: &str = "it isn't known whether the reader has a different version";

impl fmt::Display for Notice {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Listening { port, addresses } => {
                write!(
                    formatter,
                    "Listening on port {port}{at}.",
                    at = at(addresses)
                )
            }
            Self::Discovery { port, status } => discovery(formatter, *port, *status),
            Self::ReaderFound { from } => write!(formatter, "Found a reader at {from}."),
            Self::ReaderIgnored { from } => write!(
                formatter,
                "Ignored a reader at {from}: its address isn't one calibre-files answers."
            ),
            Self::Connected { from, identity } => write!(
                formatter,
                "Connected to \"{name}\" at {from} ({version}).",
                name = identity.name.as_str(),
                version = identity.app_version.as_str()
            ),
            Self::AttemptEnded { from, reason } => attempt_ended(formatter, *from, reason),
            Self::Sending {
                book,
                length,
                on_reader,
            } => write!(
                formatter,
                "Sending {book} ({size}){mark}.",
                size = size(length.get()),
                mark = match on_reader {
                    Some(OnReader::Same) => ", already on the reader with the same contents",
                    Some(OnReader::Different) | None => "",
                }
            ),
            Self::Progress { book, sent, length } => write!(
                formatter,
                "{percent}% of {short}.",
                percent = tenths(*sent, length.get()).saturating_mul(10),
                short = book.short()
            ),
            Self::Finished { book, outcome } => finished(formatter, book, outcome),
            Self::DifferentVersion { book } => {
                write!(formatter, "The reader has a different version of {book}.")
            }
            Self::Joined { books } => {
                write!(formatter, "{books} more book(s) joined this send.")
            }
            Self::NobodyAnswered => formatter.write_str("Nobody answered in time."),
            Self::KeptUnasked { book, why } => write!(
                formatter,
                "Skipped {book}: {reason}. --replace sends it anyway.",
                reason = match why {
                    LeftOut::DifferentOnReader => "the reader has a different version",
                    LeftOut::ListUnread(_) => UNKNOWN,
                }
            ),
            Self::Stopping => formatter.write_str("stopping; press Ctrl+C again to stop at once"),
            Self::FirewallHint { tcp, discovery } => write!(
                formatter,
                "Nothing has reached calibre-files yet. If KOReader is trying to connect, a \
                 firewall may be blocking it: allow calibre-files on private networks for TCP \
                 port {tcp}{udp} (Windows asks the first time it runs).",
                udp = discovery.map_or_else(String::new, |udp| format!(" and UDP port {udp}"))
            ),
            Self::Ended(reason) => ended(formatter, reason),
            Self::Tally { delivered, of } => {
                write!(formatter, "Delivered {delivered} of {of} book(s).")
            }
            Self::StoppedRespondingAfterEvery => formatter.write_str(
                "warning: the reader stopped responding after receiving every book; all of them \
                 are on the reader",
            ),
            Self::PartialBook { file } => write!(
                formatter,
                "The reader may still be waiting for the rest of {name}: disconnect it in \
                 KOReader. Sending it again the same way replaces the partial \
                 file.",
                name = file_name(file)
            ),
            Self::NotStarted(error) => not_started(formatter, error),
            Self::Problem(problem) => problem_with(formatter, problem),
        }
    }
}

fn at(addresses: &[Address]) -> String {
    let shown: Vec<String> = addresses
        .iter()
        .filter(|address| address.primary)
        .chain(addresses.iter().filter(|address| !address.primary))
        .map(|address| {
            format!(
                "{ip} ({interface})",
                ip = address.address,
                interface = address.interface.as_str()
            )
        })
        .collect();
    if shown.is_empty() {
        String::new()
    } else {
        format!(" at {list}", list = shown.join(", "))
    }
}

fn discovery(formatter: &mut Formatter<'_>, port: u16, status: DiscoveryStatus) -> fmt::Result {
    match status {
        DiscoveryStatus::Answering { .. } => {
            formatter.write_str("Waiting for a reader: choose \"Connect to calibre\" in KOReader.")
        }
        DiscoveryStatus::Unavailable => write!(
            formatter,
            "Discovery is unavailable (another program, such as calibre, holds its ports): set \
             the reader's calibre address to one of the addresses above, port {port}."
        ),
        DiscoveryStatus::Off => write!(
            formatter,
            "Discovery is off: set the reader's calibre address to one of the addresses above, \
             port {port}."
        ),
    }
}

fn attempt_ended(
    formatter: &mut Formatter<'_>,
    from: core::net::Ipv4Addr,
    reason: &AttemptFailure,
) -> fmt::Result {
    match reason {
        AttemptFailure::ReaderLeft => formatter.write_str("The reader disconnected."),
        AttemptFailure::Handshake(HandshakeFailure::PasswordMismatch) => {
            write!(formatter, "A reader at {from} sent the wrong password.")
        }
        AttemptFailure::Handshake(HandshakeFailure::Refused { message }) => write!(
            formatter,
            "A reader at {from} refused the connection: {message}",
            message = message.as_str()
        ),
        AttemptFailure::Handshake(HandshakeFailure::Protocol(error)) => write!(
            formatter,
            "A connection from {from} failed: {failure}.",
            failure = failure_of(error)
        ),
    }
}

fn finished(formatter: &mut Formatter<'_>, book: &Numbered, outcome: &BookOutcome) -> fmt::Result {
    match outcome {
        BookOutcome::Sent(Fate::Delivered) => {
            write!(formatter, "Delivered {short}.", short = book.short())
        }
        BookOutcome::Sent(Fate::Refused { message }) => write!(
            formatter,
            "The reader refused {book}: {message}",
            message = message.as_str()
        ),
        BookOutcome::Sent(Fate::SkippedUnacceptedExtension) => write!(
            formatter,
            "Skipped {book}: the reader doesn't accept its format."
        ),
        BookOutcome::Sent(Fate::LeftOut {
            why: LeftOut::DifferentOnReader,
        }) => write!(
            formatter,
            "Skipped {book}: the reader keeps its different version."
        ),
        BookOutcome::Sent(Fate::LeftOut {
            why: LeftOut::ListUnread(_),
        }) => write!(formatter, "Skipped {book}: {UNKNOWN}."),
        BookOutcome::Sent(Fate::PossiblyPartial) => {
            write!(formatter, "{book} may be incomplete on the reader.")
        }
        BookOutcome::Sent(Fate::NotSent) => write!(formatter, "{book} wasn't sent."),
        BookOutcome::Unreadable(kind) => write!(formatter, "{book} couldn't be read ({kind:?})."),
        BookOutcome::NoExtension => write!(formatter, "{book} has no file extension."),
        BookOutcome::TooLarge => write!(formatter, "{book} is too large to send."),
        BookOutcome::Unnameable => {
            write!(formatter, "{book} couldn't be given a name on the reader.")
        }
        BookOutcome::SameNameAs(first) => write!(
            formatter,
            "Skipped {book}: it would get the same name on the reader as {first}.",
            first = Numbered {
                index: *first,
                of: book.of,
                file: None
            }
            .short()
        ),
    }
}

fn ended(formatter: &mut Formatter<'_>, reason: &EndReason) -> fmt::Result {
    match reason {
        EndReason::NoReader => formatter.write_str("No reader connected in time."),
        EndReason::GaveUp { attempts } => write!(
            formatter,
            "Gave up after {attempts} failed connection attempts."
        ),
        EndReason::Declined => formatter.write_str("Declined."),
        EndReason::Unanswered => formatter.write_str("Nobody answered the confirmation in time."),
        EndReason::Cancelled => formatter.write_str("Cancelled."),
        EndReason::StoppedAtOnce => formatter.write_str("Stopped at once."),
        EndReason::Failed(error) => write!(
            formatter,
            "The connection failed: {failure}.",
            failure = failure_of(error)
        ),
        EndReason::StoppedReceiving => formatter.write_str("The reader stopped receiving."),
        EndReason::ListenerFailed(kind) => write!(formatter, "Listening failed ({kind:?})."),
        EndReason::NothingToSend => formatter.write_str("None of these books can be sent."),
    }
}

fn not_started(formatter: &mut Formatter<'_>, error: &StartSendError) -> fmt::Result {
    match error {
        StartSendError::SessionBusy => formatter.write_str("a send is already running"),
        StartSendError::NoBooks => formatter.write_str("no books to send"),
        StartSendError::TooManyBooks { most } => {
            write!(formatter, "too many books: at most {most} at once")
        }
        StartSendError::NotStarted(StartFailure::PortInUse { port }) => write!(
            formatter,
            "port {port} is in use, perhaps by calibre: close it, or choose another with --port"
        ),
        StartSendError::NotStarted(StartFailure::Bind { port, kind }) => {
            write!(formatter, "couldn't listen on port {port} ({kind:?})")
        }
        StartSendError::NotStarted(StartFailure::Entropy) => {
            formatter.write_str("the OS couldn't supply randomness for the password challenge")
        }
        StartSendError::NotStarted(StartFailure::Helper { kind }) => write!(
            formatter,
            "couldn't start the thread that reads books ({kind:?})"
        ),
    }
}

fn problem_with(formatter: &mut Formatter<'_>, problem: &InputProblem) -> fmt::Result {
    use std::path::Path;

    use super::name::shown_path;

    let book = shown_path(Path::new(&*problem.book.0));
    match problem.kind {
        ProblemKind::NotFound => write!(formatter, "{book}: not found"),
        ProblemKind::NotAFile => write!(formatter, "{book}: not a file"),
        ProblemKind::Unreadable(kind) => write!(formatter, "{book}: can't be read ({kind:?})"),
        ProblemKind::NoExtension => write!(
            formatter,
            "{book}: no file extension, so the reader can't tell its format"
        ),
    }
}

fn failure_of(error: &SessionError) -> String {
    match error {
        SessionError::Frame(_) => "a malformed frame".to_owned(),
        SessionError::Decode { .. } => "a reply that couldn't be read".to_owned(),
        SessionError::ReplyTimeout { awaiting } => format!("no reply to {awaiting:?} in time"),
        SessionError::PeerClosed { .. } => "the reader closed the connection".to_owned(),
        SessionError::UnexpectedFrame { opcode } => format!("an unexpected message ({opcode})"),
        SessionError::Refused { message, .. } => {
            format!("the reader refused: {message}", message = message.as_str())
        }
        SessionError::OutOfOrderInput { .. } => "an internal ordering error".to_owned(),
        SessionError::StreamFailed => "reading a book failed".to_owned(),
        SessionError::Encoding { .. } => "a message couldn't be encoded".to_owned(),
        SessionError::RepeatedStaleReply => {
            "a reply owed to an earlier connection arrived twice".to_owned()
        }
    }
}

impl Numbered {
    #[must_use]
    pub fn short(&self) -> String {
        format!(
            "{place}/{of}",
            place = u64::from(self.index.0).saturating_add(1),
            of = self.of
        )
    }
}

impl fmt::Display for Numbered {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{short}, {name}",
            short = self.short(),
            name = self.file.as_ref().map_or_else(String::new, file_name)
        )
    }
}

/// ```
/// # use calibre_files_frontend::tenths;
/// assert_eq!(tenths(99, 1000), 0);
/// assert_eq!(tenths(250, 1000), 2);
/// assert_eq!(tenths(2000, 1000), 10);
/// assert_eq!(tenths(0, 0), 10);
/// ```
#[must_use]
pub fn tenths(sent: u64, length: u64) -> u64 {
    sent.saturating_mul(10)
        .checked_div(length)
        .unwrap_or(10)
        .min(10)
}

/// Rounded down, so only a whole book is 100.
///
/// ```
/// # use calibre_files_frontend::percent;
/// assert_eq!(percent(0, 1000), 0);
/// assert_eq!(percent(729, 1000), 72);
/// assert_eq!(percent(999_999, 1_000_000), 99);
/// assert_eq!(percent(2000, 1000), 100);
/// assert_eq!(percent(0, 0), 100);
/// ```
#[must_use]
pub fn percent(sent: u64, length: u64) -> u64 {
    sent.saturating_mul(100)
        .checked_div(length)
        .unwrap_or(100)
        .min(100)
}

/// ```
/// # use calibre_files_frontend::size;
/// assert_eq!(size(999), "999 bytes");
/// assert_eq!(size(612_400), "612 KB");
/// assert_eq!(size(4_250_000), "4.2 MB");
/// assert_eq!(size(1_500_000_000), "1.5 GB");
/// ```
#[must_use]
pub fn size(bytes: u64) -> String {
    const KILO: u64 = 1_000;
    const MEGA: u64 = 1_000_000;
    const GIGA: u64 = 1_000_000_000;
    match bytes {
        ..KILO => format!("{bytes} bytes"),
        KILO..MEGA => format!("{kilo} KB", kilo = bytes / KILO),
        MEGA..GIGA => format!(
            "{whole}.{tenth} MB",
            whole = bytes / MEGA,
            tenth = bytes % MEGA / (MEGA / 10)
        ),
        GIGA.. => format!(
            "{whole}.{tenth} GB",
            whole = bytes / GIGA,
            tenth = bytes % GIGA / (GIGA / 10)
        ),
    }
}
