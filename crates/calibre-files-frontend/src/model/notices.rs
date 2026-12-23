// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{BookIndex, DiscoveryStatus, EventKind};

use super::Model;
use crate::boundary::Output;
use crate::notice::{Notice, Numbered};
use crate::view::Reader;

impl Model {
    pub(super) fn notices(&self, kind: &EventKind) -> Vec<Notice> {
        match kind {
            EventKind::Listening {
                port,
                addresses,
                discovery,
            } => vec![
                Notice::Listening {
                    port: *port,
                    addresses: addresses.clone(),
                },
                Notice::Discovery {
                    port: *port,
                    status: *discovery,
                },
            ],
            EventKind::DeviceDiscovered {
                from,
                answered: true,
            } => vec![Notice::ReaderFound { from: *from }],
            EventKind::DeviceDiscovered {
                from,
                answered: false,
            } => vec![Notice::ReaderIgnored { from: *from }],
            EventKind::DeviceConnected { from, identity } => vec![Notice::Connected {
                from: *from,
                identity: identity.clone(),
            }],
            EventKind::AttemptEnded { from, reason } => vec![Notice::AttemptEnded {
                from: *from,
                reason: reason.clone(),
            }],
            EventKind::SessionCreated { .. }
            | EventKind::ConfirmationRequested { .. }
            | EventKind::BooksCompared { .. }
            | EventKind::ReplacementRequested { .. }
            | EventKind::ReplacementSettled { .. }
            | EventKind::SessionEnded { .. } => Vec::new(),
            EventKind::BookStarted { index, length, .. } => vec![Notice::Sending {
                book: self.numbered(*index),
                length: *length,
            }],
            EventKind::Progress {
                index,
                sent,
                length,
            } => vec![Notice::Progress {
                book: self.numbered(*index),
                sent: *sent,
                length: *length,
            }],
            EventKind::BookFinished { index, outcome } => vec![Notice::Finished {
                book: self.numbered(*index),
                outcome: outcome.clone(),
            }],
        }
    }

    pub(super) fn hint(&self) -> Option<Output> {
        self.view
            .listening
            .as_ref()
            .filter(|_| self.view.reader == Reader::Unheard)
            .map(|listening| {
                Output::Notice(Notice::FirewallHint {
                    tcp: listening.port,
                    discovery: match listening.discovery {
                        DiscoveryStatus::Answering { port } => Some(port),
                        DiscoveryStatus::Unavailable | DiscoveryStatus::Off => None,
                    },
                })
            })
    }

    fn numbered(&self, index: BookIndex) -> Numbered {
        Numbered {
            index,
            of: self.view.books.len(),
            file: usize::try_from(index.0)
                .ok()
                .and_then(|place| self.view.books.get(place))
                .map(|book| book.file.clone()),
        }
    }
}
