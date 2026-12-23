// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::time::Duration;
use std::time::Instant;

use calibre_files_frontend::{Action, Output, Question};

use super::confirm::Press;

/// A press meant for a question that the end took away mustn't close the end unread, and one from
/// before a question about the reader's books mustn't answer it.
pub const UNREAD: Duration = Duration::from_secs(1);
/// How soon after an ignored answer another one is taken for the same key, still held down.
const REPEATED: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default)]
pub struct AnswersAboutBooks {
    ignored_until: Option<Instant>,
}

impl AnswersAboutBooks {
    #[must_use]
    pub fn ignore(self, press: Press) -> bool {
        match press {
            Press::Action(Action::Answer(_)) | Press::Dismiss => self
                .ignored_until
                .is_some_and(|until| Instant::now() < until),
            Press::Action(Action::Stop) | Press::Redraw => false,
        }
    }

    #[must_use]
    pub fn after(self, outputs: &[Output], ignored_one: bool) -> Self {
        Self {
            ignored_until: outputs
                .iter()
                .any(|output| {
                    matches!(
                        output,
                        Output::Ask(Question::Replace { .. } | Question::SendAnyway { .. })
                    )
                })
                .then_some(UNREAD)
                .or(ignored_one.then_some(REPEATED))
                .and_then(|unheard| Instant::now().checked_add(unheard))
                .max(self.ignored_until),
        }
    }
}
