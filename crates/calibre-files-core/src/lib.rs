// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The host owns the executor and the terminal; the core only returns futures for it to drive.

mod abort;
mod addresses;
mod api;
mod challenge;
mod connection;
mod control;
mod drive;
mod event;
mod helper;
mod hooks;
mod marking;
mod observe;
mod options;
mod picked;
mod prepare;
mod reading;
mod ready;
mod report;
mod requests;
mod run;
mod sources;
mod trace;

use core::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub use api::{
    AddBooks, AddBooksError, Added, AnswerError, AnswerReplacement, BookFile, BookOutcome,
    BookReport, Cancel, Chosen, ConfirmDevice, ConfirmError, Confirmation, ConnectedDevice,
    Deadline, DeadlineKind, ExtendError, ExtendTimeout, InputProblem, InvalidInputs, IoKind,
    Listen, MarkBooks, MarkError, Marked, Milliseconds, ProblemKind, ReportReason, SendChosen,
    SendChosenError, SessionId, SessionReport, StartFailure, StartSend, StartSendError, Stopped,
    UnknownSession, ValidateInputs, Validated,
};
pub use calibre_files_protocol::{
    BookIndex, BookLength, DeclineReason, DeviceIdentity, DeviceText, Fate, HandshakeFailure,
    LeftOut, ListFault, ReplacementAnswer, ReplacementQuestion, SessionError, Version, sanitized,
};
pub use event::{Address, AttemptFailure, Departure, DiscoveryStatus, Event, EventKind, Mark};
pub use helper::HELPER_THREAD;
pub use hooks::{CHUNK_BYTES, Hooks, NoHooks, WRITE_DEADLINE};
pub use observe::Observer;
pub use options::{Admission, AfterSend, Discovery, Replace, SendOptions};
pub use requests::{Pending, Request};
pub use run::DISCOVERY_PORTS;
pub use sources::{Ipv4Net, Prefix, Source, SourcePolicy, classify};
pub use trace::{
    CoreTrace, DropReason, MetadataField, RefusedRequest, Trace, Verbosity, verbosity,
};

use crate::observe::Observers;

pub struct Core<H = NoHooks> {
    hooks: H,
    running: RefCell<Option<requests::Running>>,
    helper: RefCell<Weak<helper::Helper>>,
    sessions: Cell<u64>,
    observers: Observers<Event>,
}

impl Core<NoHooks> {
    #[must_use]
    pub fn new() -> Self {
        Self::with_hooks(NoHooks)
    }
}

impl Default for Core<NoHooks> {
    fn default() -> Self {
        Self::new()
    }
}

impl<H: Hooks> Core<H> {
    pub fn with_hooks(hooks: H) -> Self {
        Self {
            hooks,
            running: RefCell::new(None),
            helper: RefCell::new(Weak::new()),
            sessions: Cell::new(0),
            observers: Observers::new(),
        }
    }

    /// Whatever it asks of a running session is queued before this returns; the response comes once
    /// its effect is complete.
    pub fn request<R: Request>(&self, request: R) -> Pending<'_, R> {
        request.submit(self)
    }

    /// Every event from now on, until the core is dropped.
    pub fn observe(&self) -> Observer<Event> {
        self.observers.subscribe()
    }

    /// Shared by whatever needs one, until it is left or retired; the last to let it go joins it,
    /// unless it was left.
    pub(crate) fn helper(&self) -> std::io::Result<helper::Lease<'_, H>> {
        let live = self.helper.borrow().upgrade();
        live.map_or_else(
            || {
                helper::Helper::start().map(Rc::new).inspect(|started| {
                    self.helper.replace(Rc::downgrade(started));
                })
            },
            Ok,
        )
        .map(|helper| helper::Lease::new(self, helper))
    }

    pub(crate) fn leave(&self, helper: &Rc<helper::Helper>) {
        if helper.leave() {
            self.trace_core(trace::CoreTrace::HelperLeft);
        }
        self.forget(helper);
    }

    /// So that whoever waits behind a look that is stuck goes on.
    pub(crate) fn relieve(&self, helper: &helper::Helper) {
        match helper.relieve() {
            Ok(true) => self.trace_core(trace::CoreTrace::HelperLeft),
            Ok(false) => {}
            Err(error) => self.trace_core(trace::CoreTrace::HelperFailed {
                kind: error.kind().into(),
            }),
        }
    }

    /// The next to need a helper gets one of its own.
    pub(crate) fn forget(&self, helper: &Rc<helper::Helper>) {
        if self.helper.borrow().ptr_eq(&Rc::downgrade(helper)) {
            self.helper.replace(Weak::new());
        }
    }
}

impl<H> Core<H> {
    pub(crate) fn hooks(&self) -> &H {
        &self.hooks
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

impl<H> Drop for Core<H> {
    fn drop(&mut self) {
        self.observers.close();
    }
}
