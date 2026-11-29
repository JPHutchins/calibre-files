// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The one entry point: `request(r) -> Result<R::Response, R::Error>`, never fire-and-forget.

use core::convert::identity;
use core::future::Future;
use core::pin::Pin;
use std::io;
use std::path::Path;

use async_channel::Sender;
use calibre_files_naming::Extension;
use calibre_files_protocol::Books;
use futures_lite::{StreamExt, future, stream};
use serde::Serialize;

use crate::api::{
    BookFile, Cancel, ConfirmDevice, ConfirmError, Confirmation, Deadline, ExtendError,
    ExtendTimeout, InputProblem, InvalidInputs, ProblemKind, SessionId, SessionReport, StartSend,
    StartSendError, Stopped, UnknownSession, ValidateInputs, Validated,
};
use crate::books::BookSource;
use crate::control::Control;
use crate::{Core, run};

/// A request's response, once its effect is complete.
pub type Pending<'core, R> =
    Pin<Box<dyn Future<Output = Result<<R as Request>::Response, <R as Request>::Error>> + 'core>>;

mod sealed {
    pub trait Sealed {}
}

pub trait Request: sealed::Sealed + Sized {
    type Response: Serialize;
    type Error: Serialize;

    #[doc(hidden)]
    fn submit<S: BookSource>(self, core: &Core<S>) -> Pending<'_, Self>;
}

/// The running session, as requests reach it.
pub(crate) struct Running {
    id: SessionId,
    control: Sender<Control>,
}

/// Frees the core for the next `StartSend` however its future ends, dropped included.
struct Vacate<'core, S>(&'core Core<S>);

impl<S> Drop for Vacate<'_, S> {
    fn drop(&mut self) {
        self.0.running.replace(None);
    }
}

fn running<S>(core: &Core<S>, session: SessionId) -> Option<Sender<Control>> {
    core.running
        .borrow()
        .as_ref()
        .filter(|running| running.id == session)
        .map(|running| running.control.clone())
}

fn refused<'core, R: Request + 'core>(error: R::Error) -> Pending<'core, R> {
    Box::pin(future::ready(Err(error)))
}

impl sealed::Sealed for StartSend {}
impl Request for StartSend {
    type Response = SessionReport;
    type Error = StartSendError;

    fn submit<S: BookSource>(self, core: &Core<S>) -> Pending<'_, Self> {
        let refusal = match self.books.len() {
            _ if core.running.borrow().is_some() => Some(StartSendError::SessionBusy),
            0 => Some(StartSendError::NoBooks),
            count if count > Books::MAX => Some(StartSendError::TooManyBooks { most: Books::MAX }),
            _ => None,
        };
        if let Some(refusal) = refusal {
            return refused::<Self>(refusal);
        }
        let id = SessionId(core.sessions.get().wrapping_add(1));
        core.sessions.set(id.0);
        let (control, requests) = async_channel::unbounded();
        core.running.replace(Some(Running { id, control }));
        let vacate = Vacate(core);
        Box::pin(async move {
            let report = run::session(core, id, self.books, self.options, requests).await;
            drop(vacate);
            report
        })
    }
}

impl sealed::Sealed for ConfirmDevice {}
impl Request for ConfirmDevice {
    type Response = Confirmation;
    type Error = ConfirmError;

    fn submit<S: BookSource>(self, core: &Core<S>) -> Pending<'_, Self> {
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

impl sealed::Sealed for Cancel {}
impl Request for Cancel {
    type Response = Stopped;
    type Error = UnknownSession;

    fn submit<S: BookSource>(self, core: &Core<S>) -> Pending<'_, Self> {
        let (reply, response) = async_channel::bounded(1);
        match running(core, self.session).map(|control| control.try_send(Control::Cancel { reply }))
        {
            Some(Ok(())) => Box::pin(async move {
                response
                    .recv()
                    .await
                    .map_err(|_| UnknownSession::UnknownSession)
            }),
            None | Some(Err(_)) => refused::<Self>(UnknownSession::UnknownSession),
        }
    }
}

impl sealed::Sealed for ExtendTimeout {}
impl Request for ExtendTimeout {
    type Response = Deadline;
    type Error = ExtendError;

    fn submit<S: BookSource>(self, core: &Core<S>) -> Pending<'_, Self> {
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

    fn submit<S: BookSource>(self, _core: &Core<S>) -> Pending<'_, Self> {
        Box::pin(async move {
            let problems: Box<[InputProblem]> =
                stream::iter(self.books)
                    .then(|book| async move {
                        problem(&book).await.map(|kind| InputProblem { book, kind })
                    })
                    .filter_map(identity)
                    .collect::<Vec<_>>()
                    .await
                    .into_boxed_slice();
            if problems.is_empty() {
                Ok(Validated)
            } else {
                Err(InvalidInputs { problems })
            }
        })
    }
}

/// What keeps a book from being sent at all, found without reading it.
async fn problem(book: &BookFile) -> Option<ProblemKind> {
    let path = Path::new(&*book.0);
    let unreadable = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound => ProblemKind::NotFound,
        kind => ProblemKind::Unreadable(kind.into()),
    };
    match async_fs::metadata(path).await {
        Err(error) => Some(unreadable(error)),
        Ok(metadata) if !metadata.is_file() => Some(ProblemKind::NotAFile),
        Ok(_) => match async_fs::File::open(path).await {
            Err(error) => Some(unreadable(error)),
            Ok(_) => path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(Extension::from_file_name)
                .map_or(Some(ProblemKind::NoExtension), |_| None),
        },
    }
}
