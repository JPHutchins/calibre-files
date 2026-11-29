// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The addresses to show a user whose reader connects to a fixed address.

use core::net::{IpAddr, Ipv4Addr};
use std::net::UdpSocket;

use calibre_files_book::Text;

use crate::SourcePolicy;
use crate::event::Address;

/// TEST-NET-1: connecting a UDP socket to it sends nothing, but picks the outgoing interface.
const UNROUTED: (Ipv4Addr, u16) = (Ipv4Addr::new(192, 0, 2, 1), 9);

/// Every local IPv4 address a reader could connect from, the primary one first.
pub(crate) fn addresses() -> Box<[Address]> {
    let primary = primary();
    let (first, rest): (Vec<Address>, Vec<Address>) = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(address)
                if !address.is_loopback() && SourcePolicy::default().allows(address) =>
            {
                Some(Address {
                    address,
                    interface: Text::sanitized(&interface.name).0,
                    primary: Some(address) == primary,
                })
            }
            IpAddr::V4(_) | IpAddr::V6(_) => None,
        })
        .partition(|address| address.primary);
    first.into_iter().chain(rest).collect()
}

fn primary() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect(UNROUTED).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(address) => Some(address),
        IpAddr::V6(_) => None,
    }
}
