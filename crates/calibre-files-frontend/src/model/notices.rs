// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{BookIndex, EventKind};

use super::Model;
use crate::boundary::Output;
use crate::notice::{Notice, Numbered};
use crate::view::{Book, Confirming};

impl Model {
    pub(super) fn notices(&self, kind: &EventKind) -> Vec<Notice> {
        use calibre_files_core::{BookOutcome, Fate, ReplacementAnswer, ReplacementQuestion};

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
            EventKind::BooksAdded { books } => vec![Notice::Joined { books: books.len() }],
            EventKind::SessionCreated { .. }
            | EventKind::ConfirmationRequested { .. }
            | EventKind::ReaderGone { .. }
            | EventKind::ListRead
            | EventKind::ListUnread { .. }
            | EventKind::BooksMarked { .. }
            | EventKind::BooksCompared { .. }
            | EventKind::ReplacementRequested {
                question: ReplacementQuestion::SendAnyway { .. },
                ..
            }
            | EventKind::ReplacementSettled {
                answer: ReplacementAnswer::Accepted | ReplacementAnswer::Declined,
            }
            | EventKind::SendEnded { .. }
            | EventKind::SessionEnded { .. } => Vec::new(),
            EventKind::ReplacementRequested {
                question: ReplacementQuestion::Replace,
                ..
            } => {
                if self.asks_about_the_readers_books() {
                    self.too_many_to_name()
                } else {
                    Vec::new()
                }
            }
            EventKind::ReplacementSettled {
                answer: ReplacementAnswer::Unanswered,
            } => vec![Notice::NobodyAnswered],
            EventKind::BookStarted { index, length, .. } => vec![Notice::Sending {
                book: self.numbered(*index),
                length: *length,
                on_reader: self.book_at(*index).and_then(|book| book.on_reader),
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
            EventKind::BookFinished {
                index,
                outcome: BookOutcome::Sent(Fate::LeftOut { why }),
            } if self.view.replacement == Confirming::NotAsked => vec![Notice::KeptUnasked {
                book: self.numbered(*index),
                why: *why,
            }],
            EventKind::BookFinished { index, outcome } => vec![Notice::Finished {
                book: self.numbered(*index),
                outcome: outcome.clone(),
            }],
        }
    }

    pub(super) fn hint(&self) -> Option<Output> {
        use calibre_files_core::DiscoveryStatus;

        use crate::view::Reader;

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
            file: self.book_at(index).map(|book| book.file.clone()),
        }
    }

    fn book_at(&self, index: BookIndex) -> Option<&Book> {
        self.view.books.get(usize::try_from(index.0).ok()?)
    }

    /// The books that the question to replace them only counts are named beside it, with the rest.
    fn too_many_to_name(&self) -> Vec<Notice> {
        use crate::boundary::Question;
        use crate::view::OnReader;

        let different: Vec<Notice> = (0..)
            .map(BookIndex)
            .zip(&self.view.books)
            .filter(|(_, book)| book.on_reader == Some(OnReader::Different))
            .map(|(index, _)| Notice::DifferentVersion {
                book: self.numbered(index),
            })
            .collect();
        if different.len() > Question::MOST_NAMED {
            different
        } else {
            Vec::new()
        }
    }
}
