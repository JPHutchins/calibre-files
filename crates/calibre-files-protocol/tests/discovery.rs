// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The recorded `hello` is answered, and the answer reads, the way the reader's discovery pattern
//! `calibre wireless device client %(on (.-)%);(%d+),(%d+)$` reads it, as the session's port.

#![allow(clippy::unwrap_used)]

mod common;

use core::num::NonZeroU16;
use std::path::PathBuf;

use calibre_files_protocol::{Hello, announcement, parse_hello};
use common::{DiscoveryFile, read};
use proptest::prelude::*;
use rstest::rstest;

/// The reader's three captures: the name, the content port, and the port it connects to.
fn koreader_reads(reply: &str) -> Option<(&str, &str, &str)> {
    let (_, after) = reply.split_once("calibre wireless device client (on ")?;
    let (name, ports) = after.rsplit_once(");")?;
    let (content, wireless) = ports.split_once(',')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (digits(content) && digits(wireless)).then_some((name, content, wireless))
}

#[rstest]
fn the_recorded_hello_is_recognized(
    #[files("../../oracle/fixtures/discovery/*.json")] path: PathBuf,
) {
    let recorded: DiscoveryFile = read(&path);
    assert_eq!(parse_hello(recorded.koreader_hello.as_bytes()), Ok(Hello));
}

#[rstest]
fn calibres_recorded_announcement_reads_as_its_port(
    #[files("../../oracle/fixtures/discovery/*.json")] path: PathBuf,
) {
    let recorded: DiscoveryFile = read(&path);
    let calibre = format!(
        "calibre wireless device client (on {host});{content},{port}",
        host = recorded.announcement.host,
        content = recorded.announcement.content_server_port,
        port = recorded.calibre_broadcast_port,
    );
    assert_eq!(
        koreader_reads(&calibre).map(|(_, _, port)| port.to_owned()),
        Some(recorded.calibre_broadcast_port.to_string())
    );
}

#[test]
fn the_bare_name_without_calibres_greeting_does_not_read() {
    assert_eq!(koreader_reads("calibre-files;0,9090"), None);
}

proptest! {
    #[test]
    fn our_announcement_reads_as_the_session_port(port in 1..=u16::MAX) {
        let reply = announcement(NonZeroU16::new(port).unwrap());
        let read = koreader_reads(core::str::from_utf8(&reply).unwrap());
        prop_assert_eq!(
            read.map(|(name, content, wireless)| (name.to_owned(), content.to_owned(), wireless.to_owned())),
            Some(("calibre-files".to_owned(), "0".to_owned(), port.to_string()))
        );
    }

    #[test]
    fn nothing_but_hello_is_answered(datagram in prop::collection::vec(any::<u8>(), 0..64)) {
        prop_assert_eq!(parse_hello(&datagram).is_ok(), datagram == b"hello");
    }
}
