// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Answering a reader that looks for calibre on the network.

use core::net::{Ipv4Addr, SocketAddr};
use std::io;
use std::net::UdpSocket;

use async_io::Async;
use calibre_files_protocol::{HELLO_MAX_BYTES, parse_hello};

use crate::event::EventKind;
use crate::hooks::Hooks;
use crate::run::io_kind;
use crate::trace::{CoreTrace, DropReason};

use super::{Fixed, Loop, Next};

/// Discovery sources remembered for `DeviceDiscovered`; later ones are traced only.
const MAX_DISCOVERED: usize = 64;

pub(super) async fn receive(socket: &Async<UdpSocket>) -> io::Result<(Box<[u8]>, SocketAddr)> {
    let mut datagram = [0_u8; HELLO_MAX_BYTES + 1];
    let (length, source) = socket.recv_from(&mut datagram).await?;
    Ok((datagram.get(..length).unwrap_or_default().into(), source))
}

pub(super) async fn discovered<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    datagram: &[u8],
    from: Ipv4Addr,
    port: u16,
) -> Next {
    if parse_hello(datagram).is_err() {
        crate::trace::core(CoreTrace::DatagramIgnored {
            from,
            length: datagram.len(),
        });
        return Next::Continue(state);
    }
    let answered = fixed.sources.allows(from);
    match (&fixed.discovery, &fixed.announcement, answered) {
        (Some(socket), Some(announcement), true) => {
            match socket.send_to(announcement, (from, port)).await {
                Ok(_) => crate::trace::core(CoreTrace::Answered { to: from }),
                Err(error) => crate::trace::core(CoreTrace::Io {
                    kind: io_kind(&error),
                }),
            }
        }
        _ => crate::trace::core(CoreTrace::Dropped {
            from,
            reason: DropReason::FilteredSource,
        }),
    }
    let first = !state.discovered.contains(&from) && state.discovered.len() < MAX_DISCOVERED;
    if first {
        fixed.emit(EventKind::DeviceDiscovered { from, answered });
    }
    Next::Continue(Loop {
        discovered: state
            .discovered
            .iter()
            .copied()
            .chain(first.then_some(from))
            .collect(),
        ..state
    })
}
