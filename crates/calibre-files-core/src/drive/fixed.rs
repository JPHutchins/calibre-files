// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cell::RefCell;
use std::net::{TcpListener, UdpSocket};
use std::rc::Rc;
use std::time::Instant;

use async_channel::Receiver;
use async_io::Async;
use calibre_files_protocol::{BookIndex, Confirmation, Millis, Password, Plan, Replacement};

use crate::abort::Abort;
use crate::api::SessionId;
use crate::control::Control;
use crate::event::EventKind;
use crate::helper::Lease;
use crate::hooks::Hooks;
use crate::options::AfterSend;
use crate::ready::Ready;
use crate::{Core, SourcePolicy};

use super::Loop;

pub(crate) struct Fixed<'a, H: Hooks> {
    pub(crate) core: &'a Core<H>,
    pub(crate) id: SessionId,
    pub(crate) listener: Async<TcpListener>,
    pub(crate) discovery: Option<Async<UdpSocket>>,
    pub(crate) announcement: Option<Box<[u8]>>,
    pub(crate) sources: SourcePolicy,
    pub(crate) connect_timeout: Millis,
    /// Of the send that is on, once its books are read.
    pub(crate) ready: &'a RefCell<Option<Rc<Ready>>>,
    pub(crate) password: Option<Password>,
    pub(crate) confirmation: Confirmation,
    pub(crate) replacement: Replacement,
    pub(crate) after: AfterSend,
    pub(crate) control: &'a Receiver<Control>,
    pub(crate) abort: &'a Abort,
    /// Of the latest marks until the books are chosen, then of those.
    pub(crate) helper: RefCell<Rc<Lease<'a, H>>>,
    pub(crate) start: Instant,
}

impl<'a, H: Hooks> Fixed<'a, H> {
    pub(crate) fn now(&self) -> Millis {
        Millis(u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX))
    }

    pub(crate) fn instant(&self, at: Millis) -> Instant {
        self.start
            .checked_add(core::time::Duration::from_millis(at.0))
            .unwrap_or(self.start)
    }

    pub(crate) fn remaining(&self, until: Millis) -> crate::api::Milliseconds {
        crate::api::Milliseconds(until.0.saturating_sub(self.now().0))
    }

    /// Every chosen book was read, and none can be sent.
    pub(crate) fn nothing_to_send(&self, state: &Loop) -> bool {
        use crate::picked::Picked;

        self.ready().is_none() && state.picked.as_ref().is_some_and(Picked::all_read)
    }

    pub(crate) fn ready(&self) -> Option<Rc<Ready>> {
        self.ready.borrow().clone()
    }

    pub(crate) fn connect_deadline(&self) -> Millis {
        Millis(self.now().0.saturating_add(self.connect_timeout.0))
    }

    pub(crate) fn helper(&self) -> Rc<Lease<'a, H>> {
        Rc::clone(&self.helper.borrow())
    }

    /// `false` when no thread could be started: the helper is then the one from before.
    pub(super) fn renew_helper(&self) -> bool {
        use crate::trace::CoreTrace;

        self.core
            .helper()
            .inspect_err(|error| {
                self.core.trace_core(CoreTrace::HelperFailed {
                    kind: error.kind().into(),
                });
            })
            .map(|helper| self.helper.replace(Rc::new(helper)))
            .is_ok()
    }

    /// With a challenge of its own, so that the answer to an earlier one can't be repeated. `None`
    /// without randomness for it.
    pub(super) fn plan(&self) -> Option<Plan> {
        use calibre_files_protocol::Authentication;

        use crate::challenge::challenge;

        Some(Plan {
            books: self.ready().map(|ready| ready.books.clone()),
            authentication: match &self.password {
                None => Authentication::Open,
                Some(password) => Authentication::Password {
                    password: password.clone(),
                    challenge: challenge()?,
                },
            },
            confirmation: self.confirmation,
            replacement: self.replacement,
            after: self.after.into(),
        })
    }

    pub(crate) fn emit(&self, kind: EventKind) {
        self.core.emit(self.id, kind);
    }

    pub(crate) fn user_index(&self, book: BookIndex) -> BookIndex {
        self.ready().map_or(book, |ready| ready.user_index(book))
    }
}
