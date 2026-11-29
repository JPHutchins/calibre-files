// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Book bytes in small reads, with an action armed on a chosen read, so a test stops a session at
//! an exact point in a book without sleeping.

use core::cell::{Cell, RefCell};
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};
use std::io;
use std::rc::Rc;

use calibre_files_core::{BookFile, BookSource};
use futures_lite::AsyncRead;

/// `inner`'s books, at most `most` bytes per read.
pub struct Chunked<S> {
    inner: S,
    most: usize,
    hooks: Rc<Hooks>,
}

/// Counts reads across every book, and runs each armed action as its read completes, before the
/// bytes are handed on.
#[derive(Default)]
pub struct Hooks {
    reads: Cell<usize>,
    armed: RefCell<Vec<Armed>>,
}

/// An action and the read it waits for.
type Armed = (usize, Box<dyn Fn()>);

pub struct ChunkedReader<R> {
    inner: R,
    most: usize,
    hooks: Rc<Hooks>,
}

impl<S> Chunked<S> {
    pub fn new(inner: S, most: usize) -> Self {
        Self {
            inner,
            most,
            hooks: Rc::default(),
        }
    }

    #[must_use]
    pub fn hooks(&self) -> Rc<Hooks> {
        Rc::clone(&self.hooks)
    }
}

impl Hooks {
    /// Run `action` once the `read`th read, counted from 1 across every book, completes.
    pub fn arm(&self, read: usize, action: Box<dyn Fn()>) {
        self.armed.borrow_mut().push((read, action));
    }

    fn completed(&self) {
        let read = self.reads.get().saturating_add(1);
        self.reads.set(read);
        self.armed
            .borrow()
            .iter()
            .filter(|(at, _)| *at == read)
            .for_each(|(_, action)| action());
    }
}

impl<S: BookSource> BookSource for Chunked<S> {
    type Reader = ChunkedReader<S::Reader>;

    fn open(&self, file: &BookFile) -> impl Future<Output = io::Result<Self::Reader>> {
        let most = self.most;
        let hooks = Rc::clone(&self.hooks);
        let opening = self.inner.open(file);
        async move {
            opening
                .await
                .map(|inner| ChunkedReader { inner, most, hooks })
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for ChunkedReader<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let most = bytes.len().min(this.most);
        let limited = bytes.get_mut(..most).unwrap_or_default();
        match Pin::new(&mut this.inner).poll_read(context, limited) {
            Poll::Ready(Ok(read)) => {
                this.hooks.completed();
                Poll::Ready(Ok(read))
            }
            other => other,
        }
    }
}
