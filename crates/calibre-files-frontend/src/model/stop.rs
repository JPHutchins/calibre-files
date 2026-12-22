// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{Cancel, SessionId};

use super::{Model, Stage, end};
use crate::boundary::{CoreRequest, Output};
use crate::notice::Notice;

impl Model {
    pub(super) fn stopped(self) -> (Self, Vec<Output>) {
        if self.stage == Stage::Checking && self.session.is_none() {
            let books = self.view.books.len();
            return self.over(end::stopped(books));
        }
        let first = (self.stops == 0).then_some(Output::Notice(Notice::Stopping));
        let request = self.session.map(|session| request(session, self.stops));
        (
            Self {
                stops: self.stops.saturating_add(1),
                ..self
            },
            first.into_iter().chain(request).collect(),
        )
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
