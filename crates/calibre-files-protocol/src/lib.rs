// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

mod discovery;
mod frame;
mod lpath;
mod messages;
mod text;

pub use discovery::{DiscoveryError, HELLO_MAX_BYTES, Hello, announcement, parse_hello};
pub use frame::{Fed, Frame, FrameDecoder, FrameError, FrameLength};
pub use lpath::{Lpath, LpathError};
pub use messages::{
    Answer, Authors, BookLength, BookUuid, DecodeError, Decoded, DeviceInfo,
    DeviceInformationReply, Empty, ErrorReply, FieldName, FreeSpaceReply, IgnoredFields,
    InitializationInfoReply, JsonCategory, JsonFault, KeyedSlice, Opcode, PasswordHash, Timestamp,
    WireMetadata, WireText, WireTextError, decode_answer, decode_unprompted, opcode_of,
};
pub use text::{DeviceText, PeerText};
