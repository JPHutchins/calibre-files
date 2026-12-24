// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use async_channel::Sender;

use crate::api::{BookFile, MarkError, Marked};
use crate::hooks::Hooks;
use crate::marking::{Looked, Marking};

use super::{Fixed, Loop, Next};

pub(super) fn mark<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    books: Box<[BookFile]>,
    reply: Sender<Result<Marked, MarkError>>,
) -> Next {
    use crate::control::respond;
    use crate::trace::{CoreTrace, RefusedRequest};

    drop(state.marking);
    let marking = if state.picked.is_none()
        && state.cancels.is_empty()
        && state
            .connection
            .as_ref()
            .is_some_and(|connection| connection.has_list)
    {
        fixed
            .core
            .trace_core(CoreTrace::BooksToMark { books: books.len() });
        started(fixed, books, reply).map(Box::new)
    } else {
        fixed.core.trace_core(CoreTrace::RequestRefused {
            request: RefusedRequest::MarkBooks,
        });
        respond(&reply, Err(MarkError::ListNotRead));
        None
    };
    Next::Continue(Loop { marking, ..state })
}

/// Not behind a book that the request before this one is stuck on.
fn started<H: Hooks>(
    fixed: &Fixed<'_, H>,
    books: Box<[BookFile]>,
    reply: Sender<Result<Marked, MarkError>>,
) -> Option<Marking> {
    fixed
        .renew_helper()
        .then(|| Marking::start(books, reply, &fixed.helper(), fixed.now()))
        .flatten()
}

pub(super) fn looked<H: Hooks>(fixed: &Fixed<'_, H>, state: Loop, looked: Looked) -> Next {
    Next::Continue(Loop {
        marking: state
            .marking
            .zip(state.connection.as_ref())
            .and_then(|(marking, connection)| {
                marking.after(looked, fixed, &fixed.helper(), |lpath| {
                    connection.listed(lpath)
                })
            })
            .map(Box::new),
        ..state
    })
}
