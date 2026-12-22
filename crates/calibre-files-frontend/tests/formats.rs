// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![allow(clippy::unwrap_used)]

use serde::Deserialize;

#[derive(Deserialize)]
struct Recorded {
    session: Session,
}

#[derive(Deserialize)]
struct Session {
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Event {
    message: Option<Message>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Message {
    Initialized((u8, Initialized)),
    Other(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Initialized {
    accepted_extensions: Vec<String>,
}

#[test]
fn every_recorded_reader_takes_exactly_these() {
    use calibre_files_frontend::KOREADER_EXTENSIONS;

    let recorded = [
        include_str!("../../../oracle/fixtures/discovery/stable.json"),
        include_str!("../../../oracle/fixtures/discovery/master_plugin.json"),
    ]
    .map(|text| {
        serde_json::from_str::<Recorded>(text)
            .unwrap()
            .session
            .events
            .into_iter()
            .filter_map(|event| match event.message {
                Some(Message::Initialized((_, reply))) => Some(reply.accepted_extensions),
                Some(Message::Other(_)) | None => None,
            })
            .collect::<Vec<_>>()
    });
    let these = [KOREADER_EXTENSIONS.map(str::to_owned).to_vec()];
    assert_eq!(recorded, [these.to_vec(), these.to_vec()]);
}
