// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Strict, so a field the binary adds or renames fails here first.

use serde::Deserialize;
use serde::de::IgnoredAny;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub at: Option<String>,
    pub event: Option<Event>,
    pub summary: Option<Summary>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub session: u64,
    pub kind: Kind,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Kind {
    SessionCreated {
        books: usize,
    },
    Listening {
        port: u16,
        addresses: Vec<Address>,
        discovery: DiscoveryStatus,
    },
    DeviceDiscovered {
        from: String,
        answered: bool,
    },
    DeviceConnected {
        from: String,
        identity: Identity,
    },
    AttemptEnded {
        from: String,
        reason: IgnoredAny,
    },
    ConfirmationRequested {
        remaining: u64,
    },
    BooksCompared {
        same: Vec<u32>,
        different: Vec<u32>,
    },
    ReplacementRequested {
        question: ReplacementQuestion,
        remaining: u64,
    },
    ReplacementSettled {
        answer: ReplacementAnswer,
    },
    BookStarted {
        index: u32,
        lpath: String,
        length: u64,
    },
    Progress {
        index: u32,
        sent: u64,
        length: u64,
    },
    BookFinished {
        index: u32,
        outcome: Outcome,
    },
    SessionEnded {
        report: Report,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    #[serde(rename = "address")]
    pub ip: String,
    pub interface: String,
    pub primary: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DiscoveryStatus {
    Answering { port: u16 },
    Unavailable,
    Off,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub name: String,
    pub app_version: String,
    pub device_version: String,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Outcome {
    Sent(Fate),
    Unreadable(String),
    NoExtension,
    TooLarge,
    Unnameable,
    SameNameAs(u32),
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Fate {
    Delivered,
    Refused { message: String },
    SkippedUnacceptedExtension,
    LeftOut { why: LeftOut },
    PossiblyPartial,
    NotSent,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum LeftOut {
    DifferentOnReader,
    ListUnread(ListFault),
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ListFault {
    TooLong,
    Broken,
    Late,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ReplacementQuestion {
    Replace,
    SendAnyway { fault: ListFault },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ReplacementAnswer {
    Accepted,
    Declined,
    Unanswered,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub session: u64,
    pub reason: Reason,
    pub device: Option<Device>,
    pub books: Vec<BookReport>,
    pub attempts: u8,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub from: String,
    pub identity: Identity,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BookReport {
    pub book: String,
    pub lpath: Option<String>,
    pub outcome: Outcome,
}

/// The errors a variant carries are the core's own, checked by its tests.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Reason {
    Completed,
    NoDevice,
    AttemptsExhausted,
    Declined(String),
    Cancelled,
    Aborted,
    Failed(IgnoredAny),
    WriteTimedOut,
    Listener(String),
    NothingToSend,
    NotStarted(IgnoredAny),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub exit: u8,
    pub report: Option<Report>,
    pub error: Option<IgnoredAny>,
    pub invalid: Option<IgnoredAny>,
    pub stopped: Option<IgnoredAny>,
}
