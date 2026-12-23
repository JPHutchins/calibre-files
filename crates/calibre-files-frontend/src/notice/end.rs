// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{IoKind, SessionError};
use serde::{Deserialize, Serialize};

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
