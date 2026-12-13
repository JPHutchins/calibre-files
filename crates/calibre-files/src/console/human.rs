// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! One sentence per event, for a person at a terminal. Device text arrives sanitized by the core
//! and is printed as is.

use std::path::Path;

use calibre_files_core::{
    AttemptFailure, BookFile, BookOutcome, DiscoveryStatus, EventKind, InputProblem, ProblemKind,
    ReportReason, SessionReport, StartFailure, StartSendError,
};
use calibre_files_protocol::{BookIndex, DeclineReason, Fate, HandshakeFailure, SessionError};

use super::Verbosity;
use calibre_files_frontend::Delivered;

/// The lines `kind` prints; `percent` is the progress the gate let through, if any.
#[must_use]
pub fn event(
    kind: &EventKind,
    books: &[BookFile],
    percent: Option<u64>,
    verbosity: Verbosity,
) -> Vec<String> {
    let numbered = |index: BookIndex| Numbered { index, books };
    match kind {
        EventKind::Listening {
            port,
            addresses,
            discovery,
        } => {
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
            let at = if shown.is_empty() {
                String::new()
            } else {
                format!(" at {list}", list = shown.join(", "))
            };
            vec![
                format!("Listening on port {port}{at}."),
                match discovery {
                    DiscoveryStatus::Answering { .. } => {
                        "Waiting for a reader: choose \"Connect to calibre\" in KOReader."
                            .to_owned()
                    }
                    DiscoveryStatus::Unavailable => format!(
                        "Discovery is unavailable (another program, such as calibre, holds its \
                         ports): set the reader's calibre address to one of the addresses above, \
                         port {port}."
                    ),
                    DiscoveryStatus::Off => format!(
                        "Discovery is off: set the reader's calibre address to one of the \
                         addresses above, port {port}."
                    ),
                },
            ]
        }
        EventKind::DeviceDiscovered {
            from,
            answered: true,
        } => vec![format!("Found a reader at {from}.")],
        EventKind::DeviceDiscovered {
            from,
            answered: false,
        } => vec![format!(
            "Ignored a reader at {from}: its address isn't one calibre-files answers."
        )],
        EventKind::DeviceConnected { from, identity } => vec![format!(
            "Connected to \"{name}\" at {from} ({version}).",
            name = identity.name.as_str(),
            version = identity.app_version.as_str()
        )],
        EventKind::AttemptEnded {
            reason: AttemptFailure::ReaderLeft,
            ..
        } => vec!["The reader disconnected.".to_owned()],
        EventKind::AttemptEnded {
            from,
            reason: AttemptFailure::Handshake(failure),
        } => vec![match failure {
            HandshakeFailure::PasswordMismatch => {
                format!("A reader at {from} sent the wrong password.")
            }
            HandshakeFailure::Refused { message } => format!(
                "A reader at {from} refused the connection: {message}",
                message = message.as_str()
            ),
            HandshakeFailure::Protocol(error) => format!(
                "A connection from {from} failed: {failure}.",
                failure = failure_of(error)
            ),
        }],
        EventKind::ConfirmationRequested { .. } | EventKind::SessionEnded { .. } => Vec::new(),
        EventKind::BookStarted { index, length, .. } => vec![format!(
            "Sending {book} ({size}).",
            book = numbered(*index),
            size = size(length.get())
        )],
        EventKind::Progress { index, .. } => percent
            .filter(|_| verbosity == Verbosity::Progress)
            .map(|percent| format!("{percent}% of {book}.", book = numbered(*index).short()))
            .into_iter()
            .collect(),
        EventKind::BookFinished { index, outcome } => {
            vec![finished(&numbered(*index), outcome)]
        }
    }
}

fn finished(book: &Numbered<'_>, outcome: &BookOutcome) -> String {
    match outcome {
        BookOutcome::Sent(Fate::Delivered) => format!("Delivered {short}.", short = book.short()),
        BookOutcome::Sent(Fate::Refused { message }) => format!(
            "The reader refused {book}: {message}",
            message = message.as_str()
        ),
        BookOutcome::Sent(Fate::SkippedUnacceptedExtension) => {
            format!("Skipped {book}: the reader doesn't accept its format.")
        }
        BookOutcome::Sent(Fate::PossiblyPartial) => {
            format!("{book} may be incomplete on the reader.")
        }
        BookOutcome::Sent(Fate::NotSent) => format!("{book} wasn't sent."),
        BookOutcome::Unreadable(kind) => format!("{book} couldn't be read ({kind:?})."),
        BookOutcome::NoExtension => format!("{book} has no file extension."),
        BookOutcome::TooLarge => format!("{book} is too large to send."),
        BookOutcome::Unnameable => format!("{book} couldn't be given a name on the reader."),
    }
}

/// The closing lines of a session: why it ended, unless it simply completed, and the count.
#[must_use]
pub fn summary(report: &SessionReport) -> Vec<String> {
    let every = Delivered::of(report) == Delivered::Every;
    let reason = match &report.reason {
        ReportReason::Completed => None,
        ReportReason::Failed(_) | ReportReason::WriteTimedOut if every => None,
        ReportReason::NoDevice => Some("No reader connected in time.".to_owned()),
        ReportReason::AttemptsExhausted => Some(format!(
            "Gave up after {attempts} failed connection attempts.",
            attempts = report.attempts
        )),
        ReportReason::Declined(DeclineReason::User) => Some("Declined.".to_owned()),
        ReportReason::Declined(DeclineReason::Timeout) => {
            Some("Nobody answered the confirmation in time.".to_owned())
        }
        ReportReason::Cancelled => Some("Cancelled.".to_owned()),
        ReportReason::Aborted => Some("Stopped at once.".to_owned()),
        ReportReason::Failed(error) => Some(format!(
            "The connection failed: {failure}.",
            failure = failure_of(error)
        )),
        ReportReason::WriteTimedOut => Some("The reader stopped receiving.".to_owned()),
        ReportReason::Listener(kind) => Some(format!("Listening failed ({kind:?}).")),
        ReportReason::NothingToSend => Some("None of these books can be sent.".to_owned()),
        ReportReason::NotStarted(failure) => {
            Some(format!("{failure}.", failure = start_failure(failure)))
        }
    };
    let delivered = report
        .books
        .iter()
        .filter(|book| book.outcome == BookOutcome::Sent(Fate::Delivered))
        .count();
    reason
        .into_iter()
        .chain([format!(
            "Delivered {delivered} of {all} book(s).",
            all = report.books.len()
        )])
        .collect()
}

/// Why the session didn't start, for stderr.
#[must_use]
pub fn refused(error: &StartSendError) -> String {
    match error {
        StartSendError::SessionBusy => "a send is already running".to_owned(),
        StartSendError::NoBooks => "no books to send".to_owned(),
        StartSendError::TooManyBooks { most } => {
            format!("too many books: at most {most} at once")
        }
        StartSendError::NotStarted(failure) => start_failure(failure),
    }
}

fn start_failure(failure: &StartFailure) -> String {
    match failure {
        StartFailure::PortInUse { port } => format!(
            "port {port} is in use, perhaps by calibre: close it, or choose another with --port"
        ),
        StartFailure::Bind { port, kind } => format!("couldn't listen on port {port} ({kind:?})"),
        StartFailure::Entropy => {
            "the OS couldn't supply randomness for the password challenge".to_owned()
        }
        StartFailure::Helper { kind } => {
            format!("couldn't start the thread that reads books ({kind:?})")
        }
    }
}

/// Why one book can't be sent, for stderr.
#[must_use]
pub fn problem(problem: &InputProblem) -> String {
    let book = &problem.book.0;
    match problem.kind {
        ProblemKind::NotFound => format!("{book}: not found"),
        ProblemKind::NotAFile => format!("{book}: not a file"),
        ProblemKind::Unreadable(kind) => format!("{book}: can't be read ({kind:?})"),
        ProblemKind::NoExtension => {
            format!("{book}: no file extension, so the reader can't tell its format")
        }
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

/// A book as `2/3, Name.epub`, by its place in the command line.
struct Numbered<'a> {
    index: BookIndex,
    books: &'a [BookFile],
}

impl Numbered<'_> {
    fn short(&self) -> String {
        format!(
            "{place}/{all}",
            place = u64::from(self.index.0).saturating_add(1),
            all = self.books.len()
        )
    }
}

impl core::fmt::Display for Numbered<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let name = usize::try_from(self.index.0)
            .ok()
            .and_then(|index| self.books.get(index))
            .map_or("", file_name);
        write!(formatter, "{short}, {name}", short = self.short())
    }
}

/// The name of the book's file, without its folder.
///
/// ```
/// # use calibre_files::console::human::file_name;
/// # use calibre_files_core::BookFile;
/// assert_eq!(file_name(&BookFile("/books/Dune - Herbert.epub".into())), "Dune - Herbert.epub");
/// ```
#[must_use]
pub fn file_name(book: &BookFile) -> &str {
    Path::new(&*book.0)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&book.0)
}

/// ```
/// # use calibre_files::console::human::size;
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
