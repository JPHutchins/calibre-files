// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{Cancel, SessionId};

use super::{Model, Session, Stage, end};
use crate::boundary::{CoreRequest, Output};
use crate::notice::Notice;

impl Model {
    pub(super) fn stopped(self) -> (Self, Vec<Output>) {
        if matches!(self.stage, Stage::Choosing { .. }) {
            return self.quit();
        }
        if self.stage == Stage::Checking && self.session == Session::None {
            let books = self.view.books.len();
            return self.counted().over(end::stopped(books));
        }
        let first = (self.stops == 0).then_some(Output::Notice(Notice::Stopping));
        let let_go_already = self.stops == 0 && matches!(self.stage, Stage::Leaving(_));
        let request = self
            .session
            .known()
            .filter(|_| !let_go_already)
            .map(|session| request(session, self.stops));
        (
            self.counted().unasked(),
            first.into_iter().chain(request).collect(),
        )
    }

    /// The core takes no answer about the reader's books once it is stopping.
    fn unasked(self) -> Self {
        use crate::view::{Confirming, View};

        self.seen(|view| View {
            replacement: match view.replacement {
                Confirming::Asking(_) => Confirming::Unanswered,
                settled @ (Confirming::NotAsked
                | Confirming::Answered(_)
                | Confirming::Unanswered) => settled,
            },
            ..view
        })
    }

    pub(super) fn counted(self) -> Self {
        Self {
            stops: self.stops.saturating_add(1),
            ..self
        }
    }
}

pub(super) fn request(session: SessionId, earlier: u8) -> Output {
    let cancel = Cancel { session };
    Output::Request(if earlier == 0 {
        CoreRequest::Cancel(cancel)
    } else {
        CoreRequest::Abort(cancel)
    })
}
