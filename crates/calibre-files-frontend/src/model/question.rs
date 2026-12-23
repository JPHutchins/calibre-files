// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::net::Ipv4Addr;

use calibre_files_core::{ConfirmDevice, DeviceText};

use super::Model;
use crate::boundary::{Answer, CoreRequest, Output, Question};
use crate::view::{Confirming, Reader, View};

impl Model {
    pub(super) fn answered(self, answer: Answer) -> (Self, Vec<Output>) {
        let confirm = self.session.map(|session| {
            Output::Request(CoreRequest::Confirm(ConfirmDevice {
                session,
                accept: answer == Answer::Yes,
            }))
        });
        (
            self.seen(|view| View {
                confirmation: Confirming::Answered(answer),
                ..view
            }),
            confirm.into_iter().collect(),
        )
    }

    pub(super) fn question(&self) -> Question {
        let (from, device) = match &self.view.reader {
            Reader::Connected { from, identity } => (*from, identity.name.clone()),
            Reader::Unheard | Reader::Heard { .. } => {
                (Ipv4Addr::UNSPECIFIED, DeviceText::default())
            }
        };
        Question {
            books: self.view.books.len(),
            device,
            from,
        }
    }
}
