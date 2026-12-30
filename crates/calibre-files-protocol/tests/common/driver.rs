// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::{
    AfterBooks, Authentication, Authors, BookLength, BookUuid, Books, Confirmation, Input, Lpath,
    Millis, OutgoingBook, Output, Plan, Replacement, Session, SessionEnd, Timestamp, WireMetadata,
    WireText,
};

use super::calibre::AnyRequest;

pub const INITIALIZATION_INFO: &str = r#"{"appName":"KOReader","acceptedExtensions":["epub","pdf"],"cacheUsesLpaths":true,"canAcceptLibraryInfo":true,"canDeleteMultipleBooks":true,"canReceiveBookBinary":true,"canSendOkToSendbook":true,"canStreamBooks":true,"canStreamMetadata":true,"canUseCachedMetadata":true,"ccVersionNumber":"v2026.07.1","coverHeight":240,"deviceKind":"Linux","deviceName":"KOReader (Linux)","extensionPathLengths":{"epub":37},"passwordHash":"","maxBookContentPacketLen":4096,"useUuidFileNames":false,"versionOK":true}"#;
pub const DEVICE_INFORMATION: &str = r#"[0,{"device_info":{"device_name":"KOReader (Linux)"},"device_version":"v2026.07.1","version":"v2026.07.1"}]"#;
pub const OK: &str = "[0,{}]";
pub const FREE_SPACE: &str = r#"[0,{"free_space_on_device":1}]"#;

pub fn initialization_info() -> String {
    format!("[0,{INITIALIZATION_INFO}]")
}

pub fn error(message: &str) -> String {
    format!(r#"[20,{{"message":"{message}"}}]"#)
}

pub fn wire(body: &str) -> Vec<u8> {
    [body.len().to_string().as_bytes(), body.as_bytes()].concat()
}

pub fn book(lpath: &str, length: u64) -> OutgoingBook {
    OutgoingBook {
        lpath: Lpath::new(lpath).unwrap(),
        length: BookLength::new(length).unwrap(),
        metadata: WireMetadata {
            uuid: BookUuid::from_bytes([7; 16]),
            title: WireText::new("Plain Oracle Book").unwrap(),
            authors: Authors::new(Box::new([WireText::new("Ada Author").unwrap()])).unwrap(),
            author_sort: WireText::new("Author, Ada").unwrap(),
            last_modified: Timestamp::from_unix_seconds(1_767_225_600).unwrap(),
            series: None,
        },
    }
}

pub fn plan(lpaths: &[&str]) -> Plan {
    Plan {
        books: Some(Books::new(lpaths.iter().map(|lpath| book(lpath, 3)).collect()).unwrap()),
        authentication: Authentication::Open,
        confirmation: Confirmation::Skip,
        replacement: Replacement::Always,
        after: AfterBooks::Eject,
    }
}

pub struct Run {
    pub session: Session,
    pub steps: Vec<Vec<Output>>,
}

impl Run {
    pub fn start(plan: Plan) -> Self {
        let (session, outputs) = Session::start(plan, Millis(0));
        Self {
            session,
            steps: vec![outputs.into_vec()],
        }
    }

    pub fn handle(self, now: u64, input: Input<'_>) -> Self {
        let (session, outputs) = self.session.handle(Millis(now), input);
        Self {
            session,
            steps: self.steps.into_iter().chain([outputs.into_vec()]).collect(),
        }
    }

    pub fn reply(self, now: u64, body: &str) -> Self {
        self.handle(now, Input::Received(&wire(body)))
    }

    pub fn handshake(self) -> Self {
        self.reply(10, &initialization_info())
            .reply(20, DEVICE_INFORMATION)
    }

    pub fn last(&self) -> &[Output] {
        self.steps.last().map_or(&[], Vec::as_slice)
    }

    pub fn outputs(&self) -> impl Iterator<Item = &Output> {
        self.steps.iter().flatten()
    }

    pub fn end(&self) -> Option<&SessionEnd> {
        self.outputs().find_map(|output| match output {
            Output::End(end) => Some(end),
            _ => None,
        })
    }
}

pub fn sent(outputs: &[Output]) -> Vec<AnyRequest> {
    outputs
        .iter()
        .filter_map(|output| match output {
            Output::Send(frame) => Some(AnyRequest::decode(frame).unwrap()),
            _ => None,
        })
        .collect()
}
