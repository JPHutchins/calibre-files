// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Answering a reader that looks for calibre on the network.

use core::net::{Ipv4Addr, SocketAddr};
use std::io;
use std::net::UdpSocket;

use async_io::Async;

use crate::hooks::Hooks;

use super::{Fixed, Loop, Next};

/// Discovery sources remembered for `DeviceDiscovered`; later ones are traced only.
const MAX_DISCOVERED: usize = 64;

/// Every datagram arrives whole, so one too long for a hello is told apart from a failed receive
/// on every OS: Windows fails a receive that would truncate.
pub(super) async fn receive(socket: &Async<UdpSocket>) -> io::Result<(Box<[u8]>, SocketAddr)> {
    const MOST_DATAGRAM_BYTES: usize = 65_536;

    let mut datagram = vec![0_u8; MOST_DATAGRAM_BYTES];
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
    use calibre_files_protocol::parse_hello;

    use crate::event::EventKind;
    use crate::run::io_kind;
    use crate::trace::{CoreTrace, DropReason};

    if parse_hello(datagram).is_err() {
        fixed.core.trace_core(CoreTrace::DatagramIgnored {
            from,
            length: datagram.len(),
        });
        return Next::Continue(state);
    }
    let answered = fixed.sources.allows(from);
    match (&fixed.discovery, &fixed.announcement, answered) {
        (Some(socket), Some(announcement), true) => {
            match socket.send_to(announcement, (from, port)).await {
                Ok(_) => fixed.core.trace_core(CoreTrace::Answered { to: from }),
                Err(error) => fixed.core.trace_core(CoreTrace::Io {
                    kind: io_kind(&error),
                }),
            }
        }
        _ => fixed.core.trace_core(CoreTrace::Dropped {
            from,
            reason: DropReason::FilteredSource,
        }),
    }
    let seen = seen(&state.discovered, from);
    match seen {
        Seen::First => fixed.emit(EventKind::DeviceDiscovered { from, answered }),
        Seen::Again => {}
        Seen::Unreported => fixed
            .core
            .trace_core(CoreTrace::DiscoveredUnreported { from }),
    }
    Next::Continue(Loop {
        discovered: remembered(&state.discovered, from, seen),
        ..state
    })
}

/// Whether a source that said hello gets its own `DeviceDiscovered`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    First,
    Again,
    Unreported,
}

fn seen(discovered: &[Ipv4Addr], from: Ipv4Addr) -> Seen {
    if discovered.contains(&from) {
        Seen::Again
    } else if discovered.len() < MAX_DISCOVERED {
        Seen::First
    } else {
        Seen::Unreported
    }
}

fn remembered(discovered: &[Ipv4Addr], from: Ipv4Addr, seen: Seen) -> Box<[Ipv4Addr]> {
    discovered
        .iter()
        .copied()
        .chain((seen == Seen::First).then_some(from))
        .collect()
}

#[cfg(test)]
mod tests {
    use core::net::Ipv4Addr;

    use super::{MAX_DISCOVERED, Seen, remembered, seen};

    #[test]
    fn the_first_64_sources_are_reported_and_the_65th_is_not() {
        assert_eq!(MAX_DISCOVERED, 64);
        let (discovered, seens) = (1..=65_u8).map(|last| Ipv4Addr::new(192, 0, 2, last)).fold(
            (Box::<[Ipv4Addr]>::default(), Vec::new()),
            |(discovered, seens), from| {
                let seen = seen(&discovered, from);
                (
                    remembered(&discovered, from, seen),
                    seens.into_iter().chain([seen]).collect(),
                )
            },
        );
        assert_eq!(seens.len(), 65);
        assert!(seens.iter().take(64).all(|seen| *seen == Seen::First));
        assert_eq!(seens.last(), Some(&Seen::Unreported));
        assert_eq!(discovered.len(), 64);
        assert_eq!(seen(&discovered, Ipv4Addr::new(192, 0, 2, 1)), Seen::Again);
    }
}
