// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::num::NonZeroU16;

use serde::Serialize;

/// The reader's discovery broadcast, the only datagram calibre-files answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct Hello;

/// Why a datagram got no answer; its bytes are never kept.
///
/// ```
/// use calibre_files_protocol::{DiscoveryError, Hello, parse_hello};
///
/// assert_eq!(parse_hello(b"hello"), Ok(Hello));
/// assert_eq!(parse_hello(b"HELLO"), Err(DiscoveryError::Unrecognized { length: 5 }));
/// assert_eq!(parse_hello(b"hello\n"), Err(DiscoveryError::Unrecognized { length: 6 }));
/// assert_eq!(parse_hello(b""), Err(DiscoveryError::Unrecognized { length: 0 }));
/// assert_eq!(parse_hello(&[b'h'; 16]), Err(DiscoveryError::Unrecognized { length: 16 }));
/// assert_eq!(parse_hello(&[b'h'; 17]), Err(DiscoveryError::TooLong { length: 17 }));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum DiscoveryError {
    TooLong { length: usize },
    Unrecognized { length: usize },
}

pub const HELLO_MAX_BYTES: usize = 16;

/// # Errors
///
/// When the datagram is longer than [`HELLO_MAX_BYTES`], or anything but `hello`.
pub fn parse_hello(datagram: &[u8]) -> Result<Hello, DiscoveryError> {
    match datagram {
        _ if datagram.len() > HELLO_MAX_BYTES => Err(DiscoveryError::TooLong {
            length: datagram.len(),
        }),
        b"hello" => Ok(Hello),
        _ => Err(DiscoveryError::Unrecognized {
            length: datagram.len(),
        }),
    }
}

/// The reply to [`Hello`]: calibre's greeting with calibre-files' fixed name where calibre puts
/// its hostname, content port 0 since there is no content server, then the session's port.
///
/// ```
/// use core::num::NonZeroU16;
/// use calibre_files_protocol::announcement;
///
/// assert_eq!(
///     announcement(NonZeroU16::new(9090).unwrap()).as_ref(),
///     b"calibre wireless device client (on calibre-files);0,9090",
/// );
/// ```
#[must_use]
pub fn announcement(wireless_port: NonZeroU16) -> Box<[u8]> {
    format!("calibre wireless device client (on calibre-files);0,{wireless_port}")
        .into_bytes()
        .into_boxed_slice()
}
