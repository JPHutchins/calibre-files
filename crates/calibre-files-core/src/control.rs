// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What a request asks of the running session, with where its response goes.

use async_channel::Sender;
use calibre_files_protocol::Millis;

use crate::api::{ConfirmError, Confirmation, Deadline, ExtendError, Stopped};
use crate::trace::{CoreTrace, RefusedRequest};

pub(crate) enum Control {
    Confirm {
        accept: bool,
        reply: Sender<Result<Confirmation, ConfirmError>>,
    },
    Cancel {
        reply: Sender<Stopped>,
    },
    Extend {
        by: Millis,
        reply: Sender<Result<Deadline, ExtendError>>,
    },
}

impl Control {
    /// Answer a request that arrived as the session ended, and say what was asked.
    pub(crate) fn refuse(self, stopped: &Stopped) -> CoreTrace {
        match self {
            Self::Confirm { reply, .. } => {
                respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
                CoreTrace::RequestRefused {
                    request: RefusedRequest::Confirm,
                }
            }
            Self::Cancel { reply } => {
                respond(&reply, stopped.clone());
                CoreTrace::CancelReceived
            }
            Self::Extend { reply, .. } => {
                respond(&reply, Err(ExtendError::NothingToExtend));
                CoreTrace::RequestRefused {
                    request: RefusedRequest::Extend,
                }
            }
        }
    }
}

/// A requester that stopped waiting needs no response.
pub(crate) fn respond<T>(reply: &Sender<T>, response: T) {
    drop(reply.try_send(response));
}
