// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};

use crate::PeerText;

/// Answers `GET_BOOK_COUNT`; that many [`ListedBook`]s follow it unasked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BookCountReply {
    pub count: u64,
}

/// A book the reader says it has, by its own list. `None` is a field without a text.
///
/// ```
/// use calibre_files_protocol::ListedBook;
///
/// let listed = |json| serde_json::from_str::<ListedBook>(json).ok();
/// let text = |text: &str| Some(text.into());
/// assert_eq!(
///     listed(r#"{"priKey":1,"uuid":"u","lpath":"a.epub","last_modified":null}"#),
///     Some(ListedBook { lpath: text("a.epub"), uuid: text("u") })
/// );
/// assert_eq!(
///     listed(r#"{"uuid":null,"lpath":["a.epub"]}"#),
///     Some(ListedBook { lpath: None, uuid: None })
/// );
/// assert_eq!(listed("{}"), Some(ListedBook { lpath: None, uuid: None }));
/// assert_eq!(listed(r#""a.epub""#), None);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedBook {
    #[serde(default, deserialize_with = "text")]
    pub lpath: Option<PeerText>,
    #[serde(default, deserialize_with = "text")]
    pub uuid: Option<PeerText>,
}

impl BookCountReply {
    pub(super) const UNUSED: [&str; 2] = ["1.willStream", "1.willScan"];
}

impl ListedBook {
    pub(super) const UNUSED: [&str; 2] = ["1.priKey", "1.last_modified"];
}

fn text<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<PeerText>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Text(PeerText),
        Other(IgnoredAny),
    }

    Value::deserialize(deserializer).map(|value| match value {
        Value::Text(text) => Some(text),
        Value::Other(IgnoredAny) => None,
    })
}
