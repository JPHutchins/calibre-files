// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The hint for when nothing reaches calibre-files: most likely a firewall, so name the ports.

use core::time::Duration;

/// How long after listening starts, with nothing heard from any reader, the hint is printed.
pub const AFTER: Duration = Duration::from_secs(15);

/// ```
/// # use calibre_files::console::hint::firewall;
/// assert_eq!(
///     firewall(9090, Some(54982)),
///     "Nothing has reached calibre-files yet. If KOReader is trying to connect, a firewall may \
///      be blocking it: allow calibre-files on private networks for TCP port 9090 and UDP port \
///      54982 (Windows asks the first time it runs)."
/// );
/// assert!(firewall(9090, None).contains("for TCP port 9090 (Windows"));
/// ```
#[must_use]
pub fn firewall(tcp: u16, discovery: Option<u16>) -> String {
    format!(
        "Nothing has reached calibre-files yet. If KOReader is trying to connect, a firewall may be \
         blocking it: allow calibre-files on private networks for TCP port {tcp}{udp} (Windows \
         asks the first time it runs).",
        udp = discovery.map_or_else(String::new, |udp| format!(" and UDP port {udp}"))
    )
}
