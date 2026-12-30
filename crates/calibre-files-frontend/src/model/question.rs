// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::{BookIndex, ReplacementAnswer, ReplacementQuestion};

use super::Model;
use crate::boundary::{Answer, Output, Question};
use crate::view::{Confirming, OnReader, View};

impl Model {
    pub(super) fn asked(self, question: Question) -> (Self, Vec<Output>) {
        (
            self.confirming(&question, Confirming::Asking(question.clone())),
            vec![Output::Ask(question)],
        )
    }

    pub(super) fn asks_about_the_readers_books(&self) -> bool {
        self.stops == 0 && self.view.replacement == Confirming::NotAsked
    }

    pub(super) fn answered(self, question: &Question, answer: Answer) -> (Self, Vec<Output>) {
        use calibre_files_core::{AnswerReplacement, ConfirmDevice};

        use crate::boundary::CoreRequest;

        let accept = answer == Answer::Yes;
        let request = self.session.known().map(|session| {
            Output::Request(match question {
                Question::Send { .. } => CoreRequest::Confirm(ConfirmDevice { session, accept }),
                Question::Replace { .. } => CoreRequest::Replace(AnswerReplacement {
                    session,
                    question: ReplacementQuestion::Replace,
                    accept,
                }),
                Question::SendAnyway { fault } => CoreRequest::Replace(AnswerReplacement {
                    session,
                    question: ReplacementQuestion::SendAnyway { fault: *fault },
                    accept,
                }),
            })
        });
        (
            self.confirming(question, Confirming::Answered(answer)),
            request.into_iter().collect(),
        )
    }

    fn confirming(self, question: &Question, confirming: Confirming) -> Self {
        self.seen(|view| match question {
            Question::Send { .. } => View {
                confirmation: confirming,
                ..view
            },
            Question::Replace { .. } | Question::SendAnyway { .. } => View {
                replacement: confirming,
                ..view
            },
        })
    }

    pub(super) fn settled(self, answer: ReplacementAnswer) -> Self {
        self.seen(|view| View {
            replacement: match answer {
                ReplacementAnswer::Accepted => Confirming::Answered(Answer::Yes),
                ReplacementAnswer::Declined => Confirming::Answered(Answer::No),
                ReplacementAnswer::Unanswered => Confirming::Unanswered,
            },
            ..view
        })
    }

    pub(super) fn compared(self, same: &[BookIndex], different: &[BookIndex]) -> Self {
        use crate::view::Book;

        self.seen(|view| View {
            books: view
                .books
                .into_iter()
                .zip(0..)
                .map(|(book, place)| Book {
                    on_reader: if same.binary_search(&BookIndex(place)).is_ok() {
                        Some(OnReader::Same)
                    } else if different.binary_search(&BookIndex(place)).is_ok() {
                        Some(OnReader::Different)
                    } else {
                        None
                    },
                    ..book
                })
                .collect(),
            ..view
        })
    }

    pub(super) fn confirmation(&self) -> Question {
        use core::net::Ipv4Addr;

        use calibre_files_core::DeviceText;

        use crate::view::{BookState, Reader};

        let (from, device) = match &self.view.reader {
            Reader::Connected { from, identity } => (*from, identity.name.clone()),
            Reader::Unheard
            | Reader::Heard { .. }
            | Reader::Gone { .. }
            | Reader::Failed { .. } => (Ipv4Addr::UNSPECIFIED, DeviceText::default()),
        };
        Question::Send {
            books: self.view.choosing.is_none().then(|| {
                self.view
                    .books
                    .iter()
                    .filter(|book| !matches!(book.state, BookState::Finished { .. }))
                    .count()
            }),
            device,
            from,
        }
    }

    pub(super) fn replacement(&self, question: ReplacementQuestion) -> Question {
        match question {
            ReplacementQuestion::Replace => Question::Replace {
                books: self
                    .view
                    .books
                    .iter()
                    .filter(|book| book.on_reader == Some(OnReader::Different))
                    .map(|book| book.file.clone())
                    .collect(),
            },
            ReplacementQuestion::SendAnyway { fault } => Question::SendAnyway { fault },
        }
    }
}
