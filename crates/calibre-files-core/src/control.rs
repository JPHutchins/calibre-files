// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use async_channel::Sender;
use calibre_files_protocol::{Millis, ReplacementAnswer, ReplacementQuestion};

use crate::api::{
    AddBooksError, Added, AnswerError, BookFile, Chosen, ConfirmError, Confirmation, Deadline,
    ExtendError, MarkError, Marked, SendChosenError, Stopped,
};
use crate::trace::{CoreTrace, RefusedRequest};

pub(crate) enum Control {
    Confirm {
        accept: bool,
        reply: Sender<Result<Confirmation, ConfirmError>>,
    },
    AnswerReplacement {
        question: ReplacementQuestion,
        accept: bool,
        reply: Sender<Result<ReplacementAnswer, AnswerError>>,
    },
    Cancel {
        reply: Sender<Stopped>,
    },
    Extend {
        by: Millis,
        reply: Sender<Result<Deadline, ExtendError>>,
    },
    SendChosen {
        books: Box<[BookFile]>,
        reply: Sender<Result<Chosen, SendChosenError>>,
    },
    AddBooks {
        books: Box<[BookFile]>,
        reply: Sender<Result<Added, AddBooksError>>,
    },
    MarkBooks {
        books: Box<[BookFile]>,
        reply: Sender<Result<Marked, MarkError>>,
    },
}

impl Control {
    pub(crate) fn refuse(self, stopped: &Stopped) -> CoreTrace {
        match self {
            Self::Confirm { reply, .. } => {
                respond(&reply, Err(ConfirmError::NotAwaitingConfirmation));
                CoreTrace::RequestRefused {
                    request: RefusedRequest::Confirm,
                }
            }
            Self::AnswerReplacement { reply, .. } => {
                respond(&reply, Err(AnswerError::NotAsked));
                CoreTrace::RequestRefused {
                    request: RefusedRequest::AnswerReplacement,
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
            Self::SendChosen { reply, .. } => {
                respond(&reply, Err(SendChosenError::UnknownSession));
                CoreTrace::RequestRefused {
                    request: RefusedRequest::SendChosen,
                }
            }
            Self::AddBooks { reply, .. } => {
                respond(&reply, Err(AddBooksError::UnknownSession));
                CoreTrace::RequestRefused {
                    request: RefusedRequest::AddBooks,
                }
            }
            Self::MarkBooks { reply, .. } => {
                respond(&reply, Err(MarkError::UnknownSession));
                CoreTrace::RequestRefused {
                    request: RefusedRequest::MarkBooks,
                }
            }
        }
    }
}

/// A requester that stopped waiting needs no response.
pub(crate) fn respond<T>(reply: &Sender<T>, response: T) {
    drop(reply.try_send(response));
}
