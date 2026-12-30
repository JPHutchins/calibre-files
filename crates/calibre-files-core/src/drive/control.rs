// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_protocol::{Input, Millis, ReplacementAnswer, ReplacementQuestion};

use crate::api::{AnswerError, Deadline, ExtendError};
use crate::connection;
use crate::control::{Control, respond};
use crate::hooks::Hooks;
use crate::reading::Extension;
use crate::trace::CoreTrace;

use super::{Fixed, Loop, Next};

pub(super) async fn on_control<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    control: Control,
) -> Next {
    use calibre_files_protocol::Decision;

    use crate::api::{ConfirmError, Confirmation as Confirmed, ReportReason};
    use crate::trace::RefusedRequest;

    let confirming = state
        .connection
        .as_ref()
        .and_then(|connection| connection.confirming.as_ref());
    match control {
        Control::Cancel { reply } if state.connection.is_none() => {
            fixed.core.trace_core(CoreTrace::CancelReceived);
            Next::Done(
                state
                    .with_cancel(fixed.core, reply)
                    .end(ReportReason::Cancelled),
            )
        }
        Control::Cancel { reply } => {
            let input = if state.cancels.is_empty() {
                fixed.core.trace_core(CoreTrace::CancelReceived);
                Input::Cancel
            } else {
                fixed.core.trace_core(CoreTrace::AbortReceived);
                Input::Abort
            };
            connection::feed(fixed, state.with_cancel(fixed.core, reply), input).await
        }
        Control::Confirm { accept, reply } if confirming.is_some() => {
            let next = connection::feed(
                fixed,
                state.confirmed(),
                Input::Confirm(if accept {
                    Decision::Accept
                } else {
                    Decision::Decline
                }),
            )
            .await;
            respond(
                &reply,
                Ok(if accept {
                    Confirmed::Confirmed
                } else {
                    Confirmed::Rejected
                }),
            );
            next
        }
        Control::Confirm { reply, .. } => {
            fixed.core.trace_core(CoreTrace::RequestRefused {
                request: RefusedRequest::Confirm,
            });
            respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
            Next::Continue(state)
        }
        Control::AnswerReplacement {
            question,
            accept,
            reply,
        } => {
            let (next, answered) = answered(fixed, state, question, accept).await;
            if answered.is_err() {
                fixed.core.trace_core(CoreTrace::RequestRefused {
                    request: RefusedRequest::AnswerReplacement,
                });
            }
            respond(&reply, answered);
            next
        }
        Control::SendChosen { books, reply } => super::chosen::chosen(fixed, state, books, &reply),
        Control::AddBooks { books, reply } => super::chosen::added(fixed, state, books, &reply),
        Control::MarkBooks { books, reply } => super::marks::mark(fixed, state, books, reply),
        Control::Extend { by, reply }
            if state.cancels.is_empty()
                && state
                    .picked
                    .as_ref()
                    .is_some_and(|picked| !picked.all_read()) =>
        {
            Next::Continue(Loop {
                extensions: state.extensions.into_iter().chain([(by, reply)]).collect(),
                ..state
            })
        }
        Control::Extend { by, reply } => extend(fixed, state, Vec::from([(by, reply)])).await,
    }
}

/// By all of them at once, which each is then told.
pub(super) async fn extend<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    extensions: Vec<Extension>,
) -> Next {
    use crate::trace::RefusedRequest;

    if extensions.is_empty() {
        return Next::Continue(state);
    }
    let by = extensions
        .iter()
        .fold(0_u64, |by, (more, _)| by.saturating_add(more.0));
    let (next, extended) = extended(fixed, state, Millis(by)).await;
    for (_, reply) in extensions {
        if extended.is_err() {
            fixed.core.trace_core(CoreTrace::RequestRefused {
                request: RefusedRequest::Extend,
            });
        }
        respond(&reply, extended);
    }
    next
}

async fn answered<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    question: ReplacementQuestion,
    accept: bool,
) -> (Next, Result<ReplacementAnswer, AnswerError>) {
    use calibre_files_protocol::Decision;

    let open = state
        .connection
        .as_ref()
        .and_then(|connection| connection.asking);
    if open.is_none_or(|(asked, _)| asked != question) {
        return (Next::Continue(state), Err(AnswerError::NotAsked));
    }
    let decision = if accept {
        Decision::Accept
    } else {
        Decision::Decline
    };
    let input = Input::AnswerReplacement { question, decision };
    (
        connection::feed(fixed, state, input).await,
        Ok(decision.into()),
    )
}

async fn extended<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    by: Millis,
) -> (Next, Result<Deadline, ExtendError>) {
    use crate::api::DeadlineKind;
    use crate::connection::Connection;

    let identified = state
        .connection
        .as_ref()
        .is_some_and(|connection| connection.identified);
    let asked_until = |state: &Loop| state.connection.as_ref().and_then(Connection::asked_until);
    if let Some(connect) = state.connect_deadline.filter(|_| !identified) {
        let deadline = Millis(connect.0.saturating_add(by.0));
        (
            Next::Continue(Loop {
                connect_deadline: Some(deadline),
                ..state
            }),
            Ok(Deadline {
                which: DeadlineKind::Connect,
                remaining: fixed.remaining(deadline),
            }),
        )
    } else if asked_until(&state).is_some() {
        let next = connection::feed(fixed, state, Input::ExtendConfirmation { by }).await;
        let deadline = match &next {
            Next::Continue(state) => asked_until(state),
            Next::Done(_) => None,
        }
        .map(|(which, until)| Deadline {
            which,
            remaining: fixed.remaining(until),
        })
        .ok_or(ExtendError::NothingToExtend);
        (next, deadline)
    } else {
        (Next::Continue(state), Err(ExtendError::NothingToExtend))
    }
}
