// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod discovery;
mod frame;
mod lpath;
mod messages;
mod session;
mod text;
mod trace;

pub use discovery::{DiscoveryError, HELLO_MAX_BYTES, Hello, announcement, parse_hello};
pub use frame::{Fed, Frame, FrameDecoder, FrameError, FrameLength};
pub use lpath::{Lpath, LpathError};
pub use messages::{
    Answer, Authors, BookCountReply, BookLength, BookTooLarge, BookUuid, DecodeError, Decoded,
    DeviceInfo, DeviceInformationReply, Empty, ErrorReply, FieldName, FreeSpaceReply,
    IgnoredFields, InitializationInfoReply, JsonCategory, JsonFault, KeyedSlice, ListedBook,
    Opcode, PasswordHash, Series, SeriesIndex, Timestamp, WireMetadata, WireText, WireTextError,
    decode_answer, decode_unprompted, opcode_of,
};
pub use messages::{CALIBRE_VERSION, CalibreVersion, Challenge, OutgoingBook};
pub use session::{
    AfterBooks, Authentication, BOOK_DEADLINE, BookIndex, BookOutcome, Books, CONFIRMATION_TIMEOUT,
    Confirmation, Decision, DeclineReason, DeviceIdentity, EndReason, Fate, HandshakeFailure,
    Input, InputKind, KEEPALIVE_INTERVAL, LIST_DEADLINE, LeftOut, ListFault, Listed, MAX_LISTED,
    Millis, OnReader, Output, Password, Plan, REPLY_DEADLINE, Replacement, ReplacementAnswer,
    ReplacementQuestion, Session, SessionEnd, SessionError, Version,
};
pub use text::{DeviceText, PeerText, sanitized};
pub use trace::{Phase, ProtocolTrace};
