// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The one entry point: `request(r) -> Result<R::Response, R::Error>`, never fire-and-forget.

use core::cell::Cell;
use core::future::Future;
use core::pin::Pin;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use async_channel::Sender;
use calibre_files_naming::Extension;
use calibre_files_protocol::{Books, ReplacementAnswer};
use futures_lite::{StreamExt, future, stream};
use serde::Serialize;

use crate::abort::Abort;
use crate::api::{
    AddBooks, AddBooksError, Added, AnswerError, AnswerReplacement, BookFile, Cancel, Chosen,
    ConfirmDevice, ConfirmError, Confirmation, Deadline, ExtendError, ExtendTimeout, InputProblem,
    InvalidInputs, IoKind, Listen, MarkBooks, MarkError, Marked, ProblemKind, SendChosen,
    SendChosenError, SessionId, SessionReport, StartSend, StartSendError, Stopped, UnknownSession,
    ValidateInputs, Validated,
};
use crate::control::Control;
use crate::hooks::Hooks;
use crate::options::SendOptions;
use crate::{Core, run};

pub type Pending<'core, R> =
    Pin<Box<dyn Future<Output = Result<<R as Request>::Response, <R as Request>::Error>> + 'core>>;

mod sealed {
    pub trait Sealed {}
}

pub trait Request: sealed::Sealed + Sized {
    type Response: Serialize;
    type Error: Serialize;

    #[doc(hidden)]
    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self>;
}

pub(crate) struct Running {
    id: SessionId,
    control: Sender<Control>,
    cancels: Cell<u8>,
    abort: Rc<Abort>,
}

/// Frees the core for the next session however its future ends, dropped included.
struct Vacate<'core, H>(&'core Core<H>);

impl<H> Drop for Vacate<'_, H> {
    fn drop(&mut self) {
        self.0.running.replace(None);
    }
}

fn running<H>(core: &Core<H>, session: SessionId) -> Option<Sender<Control>> {
    core.running
        .borrow()
        .as_ref()
        .filter(|running| running.id == session)
        .map(|running| running.control.clone())
}

fn refused<'core, R: Request + 'core>(error: R::Error) -> Pending<'core, R> {
    Box::pin(future::ready(Err(error)))
}

fn begun<R>(
    core: &Core<impl Hooks>,
    books: Option<Box<[BookFile]>>,
    options: SendOptions,
) -> Pending<'_, R>
where
    R: Request<Response = SessionReport, Error = StartSendError>,
{
    let id = SessionId(core.sessions.get().wrapping_add(1));
    core.sessions.set(id.0);
    let (control, requests) = async_channel::unbounded();
    let abort = Rc::new(Abort::default());
    core.running.replace(Some(Running {
        id,
        control,
        cancels: Cell::new(0),
        abort: Rc::clone(&abort),
    }));
    let vacate = Vacate(core);
    Box::pin(async move {
        let report = run::session(core, id, books, options, requests, &abort).await;
        drop(vacate);
        report
    })
}

impl sealed::Sealed for StartSend {}
impl Request for StartSend {
    type Response = SessionReport;
    type Error = StartSendError;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        let refusal = match self.books.len() {
            _ if core.running.borrow().is_some() => Some(StartSendError::SessionBusy),
            0 => Some(StartSendError::NoBooks),
            count if count > Books::MAX => Some(StartSendError::TooManyBooks { most: Books::MAX }),
            _ => None,
        };
        match refusal {
            Some(refusal) => refused::<Self>(refusal),
            None => begun::<Self>(core, Some(self.books), self.options),
        }
    }
}

impl sealed::Sealed for Listen {}
impl Request for Listen {
    type Response = SessionReport;
    type Error = StartSendError;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        if core.running.borrow().is_some() {
            refused::<Self>(StartSendError::SessionBusy)
        } else {
            begun::<Self>(core, None, self.options)
        }
    }
}

impl sealed::Sealed for SendChosen {}
impl Request for SendChosen {
    type Response = Chosen;
    type Error = SendChosenError;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        let (reply, response) = async_channel::bounded(1);
        match (running(core, self.session), self.books.len()) {
            (None, _) => refused::<Self>(SendChosenError::UnknownSession),
            (Some(_), 0) => refused::<Self>(SendChosenError::NoBooks),
            (Some(_), count) if count > Books::MAX => {
                refused::<Self>(SendChosenError::TooManyBooks { most: Books::MAX })
            }
            (Some(control), _) => match control.try_send(Control::SendChosen {
                books: self.books,
                reply,
            }) {
                Err(_) => refused::<Self>(SendChosenError::UnknownSession),
                Ok(()) => Box::pin(async move {
                    response
                        .recv()
                        .await
                        .unwrap_or(Err(SendChosenError::UnknownSession))
                }),
            },
        }
    }
}

impl sealed::Sealed for AddBooks {}
impl Request for AddBooks {
    type Response = Added;
    type Error = AddBooksError;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        let (reply, response) = async_channel::bounded(1);
        match running(core, self.session).map(|control| {
            control.try_send(Control::AddBooks {
                books: self.books,
                reply,
            })
        }) {
            Some(Ok(())) => Box::pin(async move {
                response
                    .recv()
                    .await
                    .unwrap_or(Err(AddBooksError::UnknownSession))
            }),
            None | Some(Err(_)) => refused::<Self>(AddBooksError::UnknownSession),
        }
    }
}

impl sealed::Sealed for MarkBooks {}
impl Request for MarkBooks {
    type Response = Marked;
    type Error = MarkError;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        let (reply, response) = async_channel::bounded(1);
        match running(core, self.session).map(|control| {
            control.try_send(Control::MarkBooks {
                books: self.books,
                reply,
            })
        }) {
            Some(Ok(())) => {
                Box::pin(async move { response.recv().await.unwrap_or(Ok(Marked::GivenUp)) })
            }
            None | Some(Err(_)) => refused::<Self>(MarkError::UnknownSession),
        }
    }
}

impl sealed::Sealed for ConfirmDevice {}
impl Request for ConfirmDevice {
    type Response = Confirmation;
    type Error = ConfirmError;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        let (reply, response) = async_channel::bounded(1);
        match running(core, self.session) {
            None => refused::<Self>(ConfirmError::UnknownSession),
            Some(control) => match control.try_send(Control::Confirm {
                accept: self.accept,
                reply,
            }) {
                Err(_) => refused::<Self>(ConfirmError::NotAwaitingConfirmation),
                Ok(()) => Box::pin(async move {
                    response
                        .recv()
                        .await
                        .unwrap_or(Err(ConfirmError::NotAwaitingConfirmation))
                }),
            },
        }
    }
}

impl sealed::Sealed for AnswerReplacement {}
impl Request for AnswerReplacement {
    type Response = ReplacementAnswer;
    type Error = AnswerError;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        let (reply, response) = async_channel::bounded(1);
        match running(core, self.session).map(|control| {
            control.try_send(Control::AnswerReplacement {
                question: self.question,
                accept: self.accept,
                reply,
            })
        }) {
            Some(Ok(())) => {
                Box::pin(async move { response.recv().await.unwrap_or(Err(AnswerError::NotAsked)) })
            }
            None | Some(Err(_)) => refused::<Self>(AnswerError::UnknownSession),
        }
    }
}

impl sealed::Sealed for Cancel {}
impl Request for Cancel {
    type Response = Stopped;
    type Error = UnknownSession;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        let (reply, response) = async_channel::bounded(1);
        let queued = core
            .running
            .borrow()
            .as_ref()
            .filter(|running| running.id == self.session)
            .is_some_and(|running| {
                let queued = running.control.try_send(Control::Cancel { reply }).is_ok();
                running.cancels.set(running.cancels.get().saturating_add(1));
                if queued && running.cancels.get() > 1 {
                    running.abort.raise();
                }
                queued
            });
        if queued {
            Box::pin(async move {
                response
                    .recv()
                    .await
                    .map_err(|_| UnknownSession::UnknownSession)
            })
        } else {
            refused::<Self>(UnknownSession::UnknownSession)
        }
    }
}

impl sealed::Sealed for ExtendTimeout {}
impl Request for ExtendTimeout {
    type Response = Deadline;
    type Error = ExtendError;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        let (reply, response) = async_channel::bounded(1);
        match running(core, self.session).map(|control| {
            control.try_send(Control::Extend {
                by: self.by.into(),
                reply,
            })
        }) {
            Some(Ok(())) => Box::pin(async move {
                response
                    .recv()
                    .await
                    .unwrap_or(Err(ExtendError::NothingToExtend))
            }),
            None | Some(Err(_)) => refused::<Self>(ExtendError::UnknownSession),
        }
    }
}

impl sealed::Sealed for ValidateInputs {}
impl Request for ValidateInputs {
    type Response = Validated;
    type Error = InvalidInputs;

    fn submit<H: Hooks>(self, core: &Core<H>) -> Pending<'_, Self> {
        use core::convert::identity;

        Box::pin(async move {
            let helper = core.helper().inspect_err(|error| {
                core.trace_core(crate::trace::CoreTrace::HelperFailed {
                    kind: error.kind().into(),
                });
            });
            let problems: Box<[InputProblem]> = match helper {
                Ok(helper) => stream::iter(self.books)
                    .then(|book| async {
                        let path = PathBuf::from(&*book.0);
                        helper
                            .run(move || problem(&path))
                            .await
                            .unwrap_or(Some(ProblemKind::Unreadable(IoKind::BrokenPipe)))
                            .map(|kind| InputProblem { book, kind })
                    })
                    .filter_map(identity)
                    .collect::<Vec<_>>()
                    .await
                    .into_boxed_slice(),
                Err(error) => self
                    .books
                    .into_iter()
                    .map(|book| InputProblem {
                        book,
                        kind: ProblemKind::Unreadable(error.kind().into()),
                    })
                    .collect(),
            };
            if problems.is_empty() {
                Ok(Validated)
            } else {
                Err(InvalidInputs { problems })
            }
        })
    }
}

fn problem(path: &Path) -> Option<ProblemKind> {
    let unreadable = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => ProblemKind::NotFound,
        kind => ProblemKind::Unreadable(kind.into()),
    };
    match std::fs::metadata(path) {
        Err(error) => Some(unreadable(error)),
        Ok(metadata) if !metadata.is_file() => Some(ProblemKind::NotAFile),
        Ok(_) => match std::fs::File::open(path) {
            Err(error) => Some(unreadable(error)),
            Ok(_) => path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(Extension::from_file_name)
                .map_or(Some(ProblemKind::NoExtension), |_| None),
        },
    }
}
