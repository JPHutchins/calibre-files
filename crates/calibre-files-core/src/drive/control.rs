// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A request that reaches the running session.

use calibre_files_protocol::{Input, Millis};

use crate::api::{Deadline, ExtendError};
use crate::connection;
use crate::control::{Control, respond};
use crate::hooks::Hooks;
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
        .and_then(|connection| connection.confirming);
    let identified = state
        .connection
        .as_ref()
        .is_some_and(|connection| connection.identified);
    match control {
        Control::Cancel { reply } if state.connection.is_none() => {
            fixed.core.trace_core(CoreTrace::CancelReceived);
            Next::Done(state.with_cancel(reply).end(ReportReason::Cancelled))
        }
        Control::Cancel { reply } => {
            let input = if state.cancels.is_empty() {
                fixed.core.trace_core(CoreTrace::CancelReceived);
                Input::Cancel
            } else {
                fixed.core.trace_core(CoreTrace::AbortReceived);
                Input::Abort
            };
            connection::feed(fixed, state.with_cancel(reply), input).await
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
        Control::Extend { by, reply } => {
            let next = extended(fixed, state, by, identified, confirming.is_some()).await;
            match &next {
                (_, Ok(deadline)) => respond(&reply, Ok(*deadline)),
                (_, Err(error)) => {
                    fixed.core.trace_core(CoreTrace::RequestRefused {
                        request: RefusedRequest::Extend,
                    });
                    respond(&reply, Err(*error));
                }
            }
            next.0
        }
    }
}

/// The session after an extension, and the deadline it now has.
async fn extended<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    by: Millis,
    identified: bool,
    confirming: bool,
) -> (Next, Result<Deadline, ExtendError>) {
    use crate::api::DeadlineKind;
    use crate::connection::Connection;

    if !identified {
        let deadline = Millis(state.connect_deadline.0.saturating_add(by.0));
        (
            Next::Continue(Loop {
                connect_deadline: deadline,
                ..state
            }),
            Ok(Deadline {
                which: DeadlineKind::Connect,
                remaining: fixed.remaining(deadline),
            }),
        )
    } else if confirming {
        let next = connection::feed(fixed, state, Input::ExtendConfirmation { by }).await;
        let deadline = if let Next::Continue(Loop {
            connection:
                Some(Connection {
                    confirming: Some(until),
                    ..
                }),
            ..
        }) = &next
        {
            Ok(Deadline {
                which: DeadlineKind::Confirmation,
                remaining: fixed.remaining(*until),
            })
        } else {
            Err(ExtendError::NothingToExtend)
        };
        (next, deadline)
    } else {
        (Next::Continue(state), Err(ExtendError::NothingToExtend))
    }
}
