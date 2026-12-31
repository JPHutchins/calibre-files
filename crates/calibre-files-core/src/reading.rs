// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use async_channel::{Receiver, Sender};
use calibre_files_protocol::Millis;

use crate::Core;
use crate::api::{BookFile, Deadline, ExtendError, SessionId, Stopped};
use crate::control::{Control, respond};
use crate::helper::Lease;
use crate::hooks::Hooks;
use crate::picked::Picked;
use crate::prepare::Prepared;
use crate::trace::CoreTrace;

pub(crate) enum Reading {
    Finished(SoFar),
    Stopped {
        so_far: SoFar,
        cancel: Sender<Stopped>,
    },
}

pub(crate) struct SoFar {
    pub(crate) picked: Picked,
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
    books: Box<[BookFile]>,
    control: &Receiver<Control>,
) -> Option<Reading> {
    use core::convert::identity;

    use futures_lite::{StreamExt, stream};

    let first = SoFar {
        picked: Picked::being_read(books, helper),
        extensions: Vec::new(),
    };
    stream::unfold(Some(first), |so_far| async move {
        let so_far = so_far?;
        let heard = so_far.next(core, control).await;
        Some(match so_far.hear(core, id, helper, heard) {
            Ok(so_far) => (None, Some(so_far)),
            Err(reading) => (Some(*reading), None),
        })
    })
    .boxed_local()
    .find_map(identity)
    .await
}

impl SoFar {
    async fn next<H: Hooks>(&self, core: &Core<H>, control: &Receiver<Control>) -> Heard {
        use futures_lite::{FutureExt, future};

        async {
            match control.recv().await {
                Ok(control) => Heard::Asked(control),
                Err(_) => future::pending().await,
            }
        }
        .or(async {
            if self.picked.all_read() {
                Heard::AllRead
            } else {
                Heard::Read(self.picked.next(core).await)
            }
        })
        .await
    }

    /// An answer is refused, since nothing can have been asked yet.
    fn hear<H: Hooks>(
        mut self,
        core: &Core<H>,
        id: SessionId,
        helper: &Lease<'_, H>,
        heard: Heard,
    ) -> Result<Self, Box<Reading>> {
        use crate::api::{Added, AnswerError, ConfirmError, MarkError, SendChosenError};
        use crate::trace::RefusedRequest;

        let refused = |request| core.trace_core(CoreTrace::RequestRefused { request });
        match heard {
            Heard::Asked(Control::Cancel { reply }) => {
                core.trace_core(CoreTrace::CancelReceived);
                Err(Box::new(Reading::Stopped {
                    so_far: Self {
                        picked: self.picked.given_up(),
                        ..self
                    },
                    cancel: reply,
                }))
            }
            Heard::Asked(Control::Extend { by, reply }) => {
                self.extensions.push((by, reply));
                Ok(self)
            }
            Heard::Asked(Control::Confirm { reply, .. }) => {
                refused(RefusedRequest::Confirm);
                respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
                Ok(self)
            }
            Heard::Asked(Control::AnswerReplacement { reply, .. }) => {
                refused(RefusedRequest::AnswerReplacement);
                respond(&reply, Err(AnswerError::NotAsked));
                Ok(self)
            }
            Heard::Asked(Control::SendChosen { reply, .. }) => {
                refused(RefusedRequest::SendChosen);
                respond(&reply, Err(SendChosenError::AlreadyChosen));
                Ok(self)
            }
            Heard::Asked(Control::AddBooks { books, reply }) => {
                if let Some(error) = self.picked.cannot_add(&books) {
                    refused(RefusedRequest::AddBooks);
                    respond(&reply, Err(error));
                    return Ok(self);
                }
                respond(&reply, Ok(Added));
                Ok(Self {
                    picked: self.picked.adding(core, id, helper, books),
                    ..self
                })
            }
            Heard::Asked(Control::MarkBooks { reply, .. }) => {
                refused(RefusedRequest::MarkBooks);
                respond(&reply, Err(MarkError::ListNotRead));
                Ok(self)
            }
            Heard::Read(book) => Ok(Self {
                picked: self.picked.with(core, id, helper, book),
                ..self
            }),
            Heard::AllRead => Err(Box::new(Reading::Finished(self))),
        }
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
