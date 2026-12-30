// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use async_channel::Sender;

use crate::api::{AddBooksError, Added, BookFile, Chosen, SendChosenError};
use crate::hooks::Hooks;
use crate::picked::Picked;
use crate::prepare::Prepared;

use super::{Fixed, Loop, Next};

pub(super) fn chosen<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    books: Box<[BookFile]>,
    reply: &Sender<Result<Chosen, SendChosenError>>,
) -> Next {
    use crate::control::respond;
    use crate::trace::{CoreTrace, RefusedRequest};

    let refusal = if !state.cancels.is_empty() {
        Some(SendChosenError::UnknownSession)
    } else if state.picked.is_some() {
        Some(SendChosenError::AlreadyChosen)
    } else {
        None
    };
    if let Some(error) = refusal {
        fixed.core.trace_core(CoreTrace::RequestRefused {
            request: RefusedRequest::SendChosen,
        });
        respond(reply, Err(error));
        return Next::Continue(state);
    }
    fixed
        .core
        .trace_core(CoreTrace::BooksChosen { books: books.len() });
    respond(reply, Ok(Chosen));
    drop(state.marking);
    fixed.renew_helper();
    Next::Continue(Loop {
        picked: Some(Picked::being_read(books, &fixed.helper())),
        marking: None,
        attempts: 0,
        ..state
    })
}

/// A connection takes the books that are there when it is accepted.
pub(super) fn added<H: Hooks>(
    fixed: &Fixed<'_, H>,
    state: Loop,
    books: Box<[BookFile]>,
    reply: &Sender<Result<Added, AddBooksError>>,
) -> Next {
    use crate::control::respond;
    use crate::trace::{CoreTrace, RefusedRequest};

    let refusal = match &state.picked {
        _ if !state.cancels.is_empty() => Some(AddBooksError::UnknownSession),
        None => Some(AddBooksError::NoneChosen),
        Some(_) if state.connection.is_some() => Some(AddBooksError::ReaderConnected),
        Some(picked) => picked.cannot_add(&books),
    };
    if let Some(error) = refusal {
        fixed.core.trace_core(CoreTrace::RequestRefused {
            request: RefusedRequest::AddBooks,
        });
        respond(reply, Err(error));
        return Next::Continue(state);
    }
    respond(reply, Ok(Added));
    fixed.ready.take();
    Next::Continue(Loop {
        picked: state
            .picked
            .map(|picked| picked.adding(fixed.core, fixed.id, &fixed.helper(), books)),
        connect_deadline: None,
        ..state
    })
}

pub(super) async fn read<H: Hooks>(fixed: &Fixed<'_, H>, state: Loop, book: Prepared) -> Next {
    let picked = state
        .picked
        .map(|picked| picked.with(fixed.core, fixed.id, &fixed.helper(), book));
    let all_read = picked.as_ref().is_some_and(Picked::all_read);
    let state = Loop { picked, ..state };
    if all_read {
        let (extensions, state) = (
            state.extensions,
            Loop {
                extensions: Vec::new(),
                ..state
            },
        );
        match ready(fixed, state).await {
            Next::Continue(state) => super::control::extend(fixed, state, extensions).await,
            Next::Done(ended) => Next::Done(ended),
        }
    } else {
        Next::Continue(state)
    }
}

/// From here the send is like one that started with its books.
async fn ready<H: Hooks>(fixed: &Fixed<'_, H>, state: Loop) -> Next {
    use std::rc::Rc;

    use calibre_files_protocol::Input;

    use crate::api::ReportReason;
    use crate::connection::feed;
    use crate::options::AfterSend;
    use crate::ready::Ready;

    match state
        .picked
        .as_ref()
        .and_then(|picked| Ready::of(&picked.prepared))
    {
        Some(ready) => {
            let ready = Rc::new(ready);
            fixed.ready.replace(Some(Rc::clone(&ready)));
            feed(
                fixed,
                Loop {
                    connect_deadline: Some(fixed.connect_deadline()),
                    ..state
                },
                Input::Books(&ready.books),
            )
            .await
        }
        None if fixed.after == AfterSend::GoOn => Next::Continue(super::sent::ended(
            fixed,
            state,
            ReportReason::NothingToSend,
            Box::new([]),
        )),
        None if state.connection.is_none() => Next::Done(state.end(ReportReason::NothingToSend)),
        None => feed(fixed, state, Input::Cancel).await,
    }
}
