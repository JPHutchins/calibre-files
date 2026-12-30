// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::{AfterBooks, Password, Replacement};
use serde::{Deserialize, Serialize};

use crate::SourcePolicy;
use crate::api::Milliseconds;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendOptions {
    /// 0 asks the OS for a free port; `Listening` shows the one chosen.
    pub port: u16,
    pub connect_timeout: Milliseconds,
    pub admission: Admission,
    pub sources: SourcePolicy,
    pub discovery: Discovery,
    pub replace: Replace,
    #[serde(default)]
    pub after: AfterSend,
}

/// A password replaces the user's confirmation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Admission {
    Confirm { timeout: Milliseconds },
    Password(#[serde(deserialize_with = "password")] Password),
    Open,
}

/// Whether a book on the reader's own list, under the same name with other contents, is replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Replace {
    /// Without a question, also when the reader's list can't be read.
    Always,
    /// Without an answer in time, as for `Never`.
    Ask { timeout: Milliseconds },
    /// Such a book is left out, and so is every book when the reader's list can't be read.
    Never,
}

/// When it's off, only a reader set to this computer's address connects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Discovery {
    Answer,
    Off,
}

/// A stop ends the session either way, and so does a send that fails.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AfterSend {
    #[default]
    End,
    /// `SendEnded` tells how it went. The session is then as [`Listen`] starts one, with the reader
    /// still connected. When none of the books in [`StartSend`] can be sent, it ends nevertheless.
    ///
    /// [`StartSend`]: crate::StartSend
    /// [`Listen`]: crate::Listen
    GoOn,
}

impl From<AfterSend> for AfterBooks {
    fn from(after: AfterSend) -> Self {
        match after {
            AfterSend::End => Self::Eject,
            AfterSend::GoOn => Self::GoOn,
        }
    }
}

impl From<Replace> for Replacement {
    fn from(replace: Replace) -> Self {
        match replace {
            Replace::Always => Self::Always,
            Replace::Ask { timeout } => Self::Ask {
                timeout: timeout.into(),
            },
            Replace::Never => Self::Never,
        }
    }
}

fn password<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Password, D::Error> {
    let candidate = Box::<str>::deserialize(deserializer)?;
    Password::new(&candidate).ok_or_else(|| serde::de::Error::custom("not a valid password"))
}
