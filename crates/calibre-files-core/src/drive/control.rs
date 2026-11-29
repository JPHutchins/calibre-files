// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A request that reaches the running session.

use calibre_files_protocol::{Decision, Input, Millis};

use crate::api::{
    ConfirmError, Confirmation as Confirmed, Deadline, DeadlineKind, ExtendError, ReportReason,
};
use crate::connection::{self, Connection};
use crate::control::{Control, respond};
use crate::hooks::Hooks;

use super::{Fixed, Loop, Next};

pub(super) async fn on_control<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    control: Control,
) -> Next {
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
            Next::Done(state.with_cancel(reply).end(ReportReason::Cancelled))
        }
        Control::Cancel { reply } => {
            let input = if state.cancels.is_empty() {
                Input::Cancel
            } else {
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
            respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
            Next::Continue(state)
        }
        Control::Extend { by, reply } if !identified => {
            let deadline = state.connect_deadline.0.saturating_add(by.0);
            respond(
                &reply,
                Ok(Deadline {
                    which: DeadlineKind::Connect,
                    remaining: fixed.remaining(Millis(deadline)),
                }),
            );
            Next::Continue(Loop {
                connect_deadline: Millis(deadline),
                ..state
            })
        }
        Control::Extend { by, reply } if confirming.is_some() => {
            let next = connection::feed(fixed, state, Input::ExtendConfirmation { by }).await;
            respond(
                &reply,
                match &next {
                    Next::Continue(Loop {
                        connection:
                            Some(Connection {
                                confirming: Some(until),
                                ..
                            }),
                        ..
                    }) => Ok(Deadline {
                        which: DeadlineKind::Confirmation,
                        remaining: fixed.remaining(*until),
                    }),
                    _ => Err(ExtendError::NothingToExtend),
                },
            );
            next
        }
        Control::Extend { reply, .. } => {
            respond(&reply, Err(ExtendError::NothingToExtend));
            Next::Continue(state)
        }
    }
}
