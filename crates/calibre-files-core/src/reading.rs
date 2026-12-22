// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use async_channel::{Receiver, Sender};
use calibre_files_protocol::Millis;

use crate::Core;
use crate::api::{BookFile, Deadline, ExtendError, Stopped};
use crate::control::{Control, respond};
use crate::helper::Helper;
use crate::hooks::Hooks;
use crate::prepare::Prepared;
use crate::trace::CoreTrace;

pub(crate) async fn prepared<H: Hooks>(
    core: &Core<H>,
    helper: &Helper,
    books: &[BookFile],
) -> Vec<Prepared> {
    use futures_lite::{StreamExt, stream};

    use crate::prepare::prepare;

    let prepared: Vec<Prepared> = stream::iter(books.iter().cloned())
        .then(|book| async {
            let prepared = prepare(helper, book).await;
            core.hooks().prepared();
            prepared
        })
        .collect()
        .await;
    prepared
        .iter()
        .flat_map(|book| book.traces.iter())
        .for_each(|trace| core.trace(trace));
    prepared
}

pub(crate) fn early<H: Hooks>(core: &Core<H>, control: &Receiver<Control>) -> Early {
    use crate::api::ConfirmError;
    use crate::trace::RefusedRequest;

    core::iter::from_fn(|| control.try_recv().ok()).fold(Early::default(), |early, asked| {
        match asked {
            Control::Cancel { reply } => {
                core.trace_core(CoreTrace::CancelReceived);
                Early {
                    cancels: early.cancels.into_iter().chain([reply]).collect(),
                    ..early
                }
            }
            Control::Extend { by, reply } => Early {
                extensions: early.extensions.into_iter().chain([(by, reply)]).collect(),
                ..early
            },
            Control::Confirm { reply, .. } => {
                core.trace_core(CoreTrace::RequestRefused {
                    request: RefusedRequest::Confirm,
                });
                respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
                early
            }
        }
    })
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

/// A confirmation is refused, since no reader can be awaiting one yet.
#[derive(Default)]
pub(crate) struct Early {
    pub(crate) cancels: Vec<Sender<Stopped>>,
    pub(crate) extensions: Vec<Extension>,
}

pub(crate) type Extension = (Millis, Sender<Result<Deadline, ExtendError>>);
