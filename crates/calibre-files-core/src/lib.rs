// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The executor: real sockets, files and timers behind typed requests and an event stream. The
//! host owns the executor and the terminal; the core only returns futures for it to drive.

mod addresses;
mod api;
mod books;
mod challenge;
mod connection;
mod control;
mod drive;
mod event;
mod observe;
mod prepare;
mod requests;
mod run;
mod sources;
mod trace;

use core::cell::{Cell, RefCell};

pub use api::{
    Admission, BookFile, BookOutcome, BookReport, Cancel, ConfirmDevice, ConfirmError,
    Confirmation, ConnectedDevice, Deadline, DeadlineKind, Discovery, ExtendError, ExtendTimeout,
    InputProblem, InvalidInputs, IoKind, Milliseconds, ProblemKind, ReportReason, SendOptions,
    SessionId, SessionReport, StartSend, StartSendError, Stopped, UnknownSession, ValidateInputs,
    Validated,
};
pub use books::{BookSource, Files};
pub use event::{Address, AttemptFailure, DiscoveryStatus, Event, EventKind};
pub use observe::Observer;
pub use requests::{Pending, Request};
pub use run::DISCOVERY_PORTS;
pub use sources::{Ipv4Net, Prefix, Source, SourcePolicy, classify};
pub use trace::{CoreTrace, DropReason, MetadataField, Trace, Verbosity, verbosity};

use crate::observe::Observers;

/// The core, on the host's executor thread: requests go in, events come out.
pub struct Core<S = Files> {
    books: S,
    running: RefCell<Option<requests::Running>>,
    sessions: Cell<u64>,
    observers: Observers<Event>,
}

impl Core<Files> {
    #[must_use]
    pub fn new() -> Self {
        Self::with_books(Files)
    }
}

impl Default for Core<Files> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: BookSource> Core<S> {
    /// A core that streams book bytes from `books` instead of the files themselves.
    pub fn with_books(books: S) -> Self {
        Self {
            books,
            running: RefCell::new(None),
            sessions: Cell::new(0),
            observers: Observers::new(),
        }
    }

    /// Make a request. Whatever it asks of a running session is queued before this returns; the
    /// response comes once its effect is complete.
    pub fn request<R: Request>(&self, request: R) -> Pending<'_, R> {
        request.submit(self)
    }

    /// Every event from now on, until the core is dropped.
    pub fn observe(&self) -> Observer<Event> {
        self.observers.subscribe()
    }
}

impl<S> Core<S> {
    pub(crate) fn books(&self) -> &S {
        &self.books
    }

    pub(crate) fn emit(&self, session: SessionId, kind: EventKind) {
        self.observers.publish(&Event { session, kind });
    }

    pub(crate) fn ended(&self, report: SessionReport) -> SessionReport {
        self.emit(
            report.session,
            EventKind::SessionEnded {
                report: report.clone(),
            },
        );
        report
    }
}

impl<S> Drop for Core<S> {
    fn drop(&mut self) {
        self.observers.close();
    }
}
