// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use async_channel::{Receiver, Sender};
use calibre_files_protocol::{BookIndex, Millis};

use crate::Core;
use crate::api::{BookFile, Deadline, ExtendError, SessionId, Stopped};
use crate::control::{Control, respond};
use crate::helper::Lease;
use crate::hooks::Hooks;
use crate::prepare::Prepared;
use crate::trace::CoreTrace;

pub(crate) enum Reading {
    Finished(SoFar),
    Stopped {
        so_far: SoFar,
        cancel: Sender<Stopped>,
    },
}

#[derive(Default)]
pub(crate) struct SoFar {
    /// The first books, in order.
    pub(crate) prepared: Vec<Prepared>,
    pub(crate) extensions: Vec<Extension>,
}

pub(crate) type Extension = (Millis, Sender<Result<Deadline, ExtendError>>);

enum Heard {
    Asked(Control),
    Read(Prepared),
    AllRead,
}

/// Requests are heard ahead of the books, and a stop doesn't wait for the book in hand.
pub(crate) async fn read<H: Hooks>(
    core: &Core<H>,
    id: SessionId,
    helper: &Lease<'_, H>,
    books: &[BookFile],
    control: &Receiver<Control>,
) -> Reading {
    use futures_lite::{StreamExt, stream};

    use crate::prepare::{Reader, prepare};

    let reader = Reader::default();
    let read = stream::iter(books.iter().cloned())
        .then(|book| async {
            let prepared = prepare(helper, book, &reader).await;
            core.hooks().prepared();
            Heard::Read(prepared)
        })
        .chain(stream::once(Heard::AllRead));
    core::pin::pin!(control.clone().map(Heard::Asked).or(read).map(Ok))
        .try_fold(SoFar::default(), |so_far, heard| {
            so_far.hear(core, id, heard)
        })
        .await
        .map_or_else(core::convert::identity, Reading::Finished)
}

impl SoFar {
    /// An answer is refused, since nothing can have been asked yet.
    fn hear<H: Hooks>(
        mut self,
        core: &Core<H>,
        id: SessionId,
        heard: Heard,
    ) -> Result<Self, Reading> {
        use crate::api::{AnswerError, BookOutcome, ConfirmError};
        use crate::event::EventKind;
        use crate::trace::RefusedRequest;

        match heard {
            Heard::Asked(Control::Cancel { reply }) => {
                core.trace_core(CoreTrace::CancelReceived);
                Err(Reading::Stopped {
                    so_far: self,
                    cancel: reply,
                })
            }
            Heard::Asked(Control::Extend { by, reply }) => {
                self.extensions.push((by, reply));
                Ok(self)
            }
            Heard::Asked(Control::Confirm { reply, .. }) => {
                core.trace_core(CoreTrace::RequestRefused {
                    request: RefusedRequest::Confirm,
                });
                respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
                Ok(self)
            }
            Heard::Asked(Control::AnswerReplacement { reply, .. }) => {
                core.trace_core(CoreTrace::RequestRefused {
                    request: RefusedRequest::AnswerReplacement,
                });
                respond(&reply, Err(AnswerError::NotAsked));
                Ok(self)
            }
            Heard::Read(book) => {
                book.traces.iter().for_each(|trace| core.trace(trace));
                let named = match self.same_name(&book) {
                    None => book,
                    Some(first) => {
                        let index = BookIndex::of(self.prepared.len());
                        let outcome = BookOutcome::SameNameAs(first);
                        core.trace_core(CoreTrace::SameName { book: index, first });
                        core.emit(
                            id,
                            EventKind::BookFinished {
                                index,
                                outcome: outcome.clone(),
                            },
                        );
                        Prepared {
                            book: Err(outcome),
                            ..book
                        }
                    }
                };
                self.prepared.push(named);
                Ok(self)
            }
            Heard::AllRead => Err(Reading::Finished(self)),
        }
    }

    fn same_name(&self, book: &Prepared) -> Option<BookIndex> {
        let named = book.book.as_ref().ok()?;
        self.prepared
            .iter()
            .position(|earlier| {
                earlier
                    .book
                    .as_ref()
                    .is_ok_and(|earlier| earlier.lpath.is_same_file_as(&named.lpath))
            })
            .map(BookIndex::of)
    }
}

pub(crate) fn extended(asked: Millis, extensions: Vec<Extension>) -> Millis {
    use crate::api::DeadlineKind;

    let timeout = Millis(
        extensions
            .iter()
            .fold(asked.0, |timeout, (by, _)| timeout.saturating_add(by.0)),
    );
    for (_, reply) in extensions {
        respond(
            &reply,
            Ok(Deadline {
                which: DeadlineKind::Connect,
                remaining: timeout.into(),
            }),
        );
    }
    timeout
}

pub(crate) fn refuse_extensions<H: Hooks>(core: &Core<H>, extensions: Vec<Extension>) {
    use crate::trace::RefusedRequest;

    for (_, reply) in extensions {
        core.trace_core(CoreTrace::RequestRefused {
            request: RefusedRequest::Extend,
        });
        respond(&reply, Err(ExtendError::NothingToExtend));
    }
}
