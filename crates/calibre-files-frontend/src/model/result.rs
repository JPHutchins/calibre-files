// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{BookFile, InvalidInputs};

use super::{Model, Session, Stage};
use crate::boundary::Output;
use crate::view::{Choosing, View};

/// The list of books behind a send and its result. What is heard of the reader changes it, too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Aside {
    pub(super) choosing: Choosing,
    /// The books of the send, as the list names them.
    pub(super) sent: Box<[BookFile]>,
}

impl Model {
    /// A session that ended with the send is followed by another.
    pub(super) fn back(self) -> (Self, Vec<Output>) {
        use crate::boundary::Begin;
        use crate::pick::PickStatus;
        use crate::view::{Confirming, Reader, Run};

        let (&Stage::Result { asks }, Some(aside), 0) = (&self.stage, &self.aside, self.stops)
        else {
            return (self, Vec::new());
        };
        let choosing = self.without_the_delivered(aside);
        let (reading, sought) = match &choosing.picking.status {
            PickStatus::Reading(place) => (
                Some(Output::Read(place.clone())),
                aside.sent.first().cloned(),
            ),
            PickStatus::Ready | PickStatus::Unreadable { .. } => (None, None),
        };
        let ended = self.session == Session::None;
        let model = Self {
            aside: None,
            stage: Stage::Choosing {
                rising: false,
                sought,
            },
            ..self.seen(|view| View {
                run: Run::Underway,
                choosing: Some(choosing),
                books: Box::new([]),
                replacement: Confirming::NotAsked,
                ..view
            })
        };
        let (model, next) = if ended {
            (
                Self {
                    session: Session::Awaited,
                    listens_early: true,
                    ..model.without_reader(Reader::Unheard)
                },
                vec![Output::Begin(Begin::Listening)],
            )
        } else if asks {
            model.asked_about_the_reader()
        } else {
            (model, Vec::new())
        };
        (model, reading.into_iter().chain(next).collect())
    }

    pub(super) fn without_the_missing(self, inputs: &InvalidInputs) -> Self {
        use calibre_files_core::ProblemKind;

        let missing: Vec<BookFile> = self
            .view
            .books
            .iter()
            .zip(self.aside.iter().flat_map(|aside| &aside.sent))
            .filter(|(book, _)| {
                inputs.problems.iter().any(|problem| {
                    problem.book == book.file
                        && matches!(problem.kind, ProblemKind::NotFound | ProblemKind::NotAFile)
                })
            })
            .map(|(_, listed)| listed.clone())
            .collect();
        self.listing(|choosing| choosing.without_ticks(&missing))
    }

    fn without_the_delivered(&self, Aside { choosing, sent }: &Aside) -> Choosing {
        use calibre_files_core::{BookOutcome, Fate};

        use crate::view::BookState;

        let delivered: Vec<BookFile> = self
            .view
            .books
            .iter()
            .zip(sent)
            .filter(|(book, _)| {
                matches!(
                    book.state,
                    BookState::Finished {
                        outcome: BookOutcome::Sent(Fate::Delivered),
                        ..
                    }
                )
            })
            .map(|(_, listed)| listed.clone())
            .collect();
        Choosing {
            halted: None,
            ..choosing.clone().without_ticks(&delivered)
        }
    }

    pub(super) fn asked_about_the_reader(self) -> (Self, Vec<Output>) {
        if let Stage::Result { .. } = self.stage {
            (
                Self {
                    stage: Stage::Result { asks: true },
                    ..self
                },
                Vec::new(),
            )
        } else {
            let question = self.confirmation();
            self.asked(question)
        }
    }

    pub(super) fn list(&self) -> Option<&Choosing> {
        self.view
            .choosing
            .as_ref()
            .or(self.aside.as_ref().map(|aside| &aside.choosing))
    }

    pub(super) fn listing(self, change: impl Fn(Choosing) -> Choosing) -> Self {
        Self {
            aside: self.aside.map(|aside| Aside {
                choosing: change(aside.choosing),
                ..aside
            }),
            view: View {
                choosing: self.view.choosing.map(change),
                ..self.view
            },
            ..self
        }
    }
}

impl Choosing {
    fn without_ticks(self, of: &[BookFile]) -> Self {
        use crate::pick::Picking;

        Self {
            picking: Picking {
                ticked: self
                    .picking
                    .ticked
                    .into_iter()
                    .filter(|file| !of.contains(file))
                    .collect(),
                ..self.picking
            },
            ..self
        }
    }
}
