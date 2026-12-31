// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::BookFile;

use super::{Model, Stage};
use crate::boundary::{HandOver, Output};

type Step = (Model, Vec<Output>);

/// Books from outside, until whoever handed them over is told what became of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Arriving {
    None,
    Waiting(Box<[BookFile]>),
    /// The core was asked to add them to the send that is on.
    Asked(Box<[BookFile]>),
}

const TAKEN: Output = Output::HandedOver(HandOver::Taken);
const REFUSED: Output = Output::HandedOver(HandOver::Refused);

impl Model {
    pub(super) fn handed(self, books: Box<[BookFile]>) -> Step {
        match self.arriving {
            Arriving::None => (
                Self {
                    arriving: Arriving::Waiting(books),
                    ..self
                },
                Vec::new(),
            ),
            Arriving::Waiting(_) | Arriving::Asked(_) => (self, vec![REFUSED]),
        }
    }

    /// A send that ended in the meantime no longer keeps the books from being sent next.
    pub(super) fn not_added(self) -> Step {
        match (self.arriving, &self.stage) {
            (Arriving::Asked(_), Stage::Running) => (
                Self {
                    arriving: Arriving::None,
                    ..self
                },
                vec![REFUSED],
            ),
            (Arriving::Asked(books), _) => (
                Self {
                    arriving: Arriving::Waiting(books),
                    ..self
                },
                Vec::new(),
            ),
            (arriving @ (Arriving::None | Arriving::Waiting(_)), _) => {
                (Self { arriving, ..self }, Vec::new())
            }
        }
    }

    pub(super) fn added(self, books: &[BookFile]) -> Step {
        (
            Self {
                arriving: Arriving::None,
                ..self.with_more(books)
            },
            vec![TAKEN],
        )
    }

    pub(super) fn arrived(self) -> Step {
        use calibre_files_core::AddBooks;

        use super::Session;
        use crate::boundary::CoreRequest;

        match (self.arriving.clone(), &self.stage) {
            (Arriving::None, _) => (self, Vec::new()),
            (Arriving::Waiting(_) | Arriving::Asked(_), Stage::Over) => self.taking(REFUSED),
            (Arriving::Waiting(_), _) if self.stops > 0 => self.taking(REFUSED),
            (Arriving::Waiting(books), Stage::Choosing { .. }) => {
                let (model, taken) = self.taking(TAKEN);
                let (model, chosen) = model.chose(books);
                (model, chosen.into_iter().chain(taken).collect())
            }
            (Arriving::Waiting(books), Stage::Result { .. }) => {
                let (model, taken) = self.taking(TAKEN);
                let (model, back) = model.back();
                let (model, chosen) = model.chose(books);
                (model, back.into_iter().chain(chosen).chain(taken).collect())
            }
            (Arriving::Waiting(books), Stage::Checking | Stage::Ready) => {
                let joining = self.not_there_yet(&books);
                let (model, taken) = self.with_more(&joining).taking(TAKEN);
                (model, joined(&joining).into_iter().chain(taken).collect())
            }
            (Arriving::Waiting(books), Stage::Running) => {
                let joining = self.not_there_yet(&books);
                match self.session {
                    _ if joining.is_empty() => self.taking(TAKEN),
                    Session::None | Session::Awaited => (self, Vec::new()),
                    Session::Known(session) => (
                        Self {
                            arriving: Arriving::Asked(books),
                            ..self
                        },
                        vec![Output::Request(CoreRequest::Add(AddBooks {
                            session,
                            books: joining,
                        }))],
                    ),
                }
            }
            (Arriving::Asked(_), _)
            | (Arriving::Waiting(_), Stage::UnstartedEnded | Stage::UnstartedRefused(_)) => {
                (self, Vec::new())
            }
        }
    }

    fn taking(self, answer: Output) -> Step {
        (
            Self {
                arriving: Arriving::None,
                ..self
            },
            vec![answer],
        )
    }

    fn not_there_yet(&self, books: &[BookFile]) -> Box<[BookFile]> {
        books
            .iter()
            .filter(|book| {
                !self.view.books.iter().any(|there| there.file == **book)
                    && !self.aside.iter().any(|aside| aside.sent.contains(book))
            })
            .cloned()
            .collect()
    }

    fn with_more(self, books: &[BookFile]) -> Self {
        use super::result::Aside;
        use crate::view::{Book, View};

        let model = self.seen(|view| View {
            books: view
                .books
                .into_iter()
                .chain(books.iter().cloned().map(Book::waiting))
                .collect(),
            ..view
        });
        Self {
            aside: model.aside.map(|aside| Aside {
                sent: aside
                    .sent
                    .into_iter()
                    .chain(books.iter().cloned())
                    .collect(),
                ..aside
            }),
            ..model
        }
    }
}

fn joined(books: &[BookFile]) -> Option<Output> {
    use crate::notice::Notice;

    (!books.is_empty()).then_some(Output::Notice(Notice::Joined { books: books.len() }))
}
