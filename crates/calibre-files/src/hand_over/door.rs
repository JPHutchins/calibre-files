// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::cell::{Cell, OnceCell};
use core::time::Duration;
use std::fs::File;

use calibre_files_core::BookFile;
use calibre_files_frontend::{HandOver, Offer, Untaken};
use futures_lite::Stream;

use super::{Meeting, OFFER, WINDOW, Waits};

/// Why a window was opened for a right-click.
pub enum Opened {
    ToSend(Box<[BookFile]>, Door),
    ToTell(Untaken),
    /// Another window took the offer, or it was withdrawn or is too old.
    ForNothing,
}

#[must_use]
pub fn opened(meeting: Meeting, waits: Waits) -> Opened {
    use super::{UNTAKEN, within};

    /// The collector looks whether there is a window by trying the lock, and so has it for a moment.
    const FREE_WITHIN: Duration = Duration::from_secs(1);

    if let Some(untaken) = meeting.take::<Untaken>(UNTAKEN, waits.click_kept) {
        tracing::info!(why = ?untaken.why, books = untaken.books.len(), "opened for a message");
        return Opened::ToTell(untaken);
    }
    let lock = within(FREE_WITHIN, waits.look, || window_lock(&meeting));
    match meeting.take::<Offer>(OFFER, waits.offer_kept) {
        None => {
            tracing::info!("opened, but there is no offer to take");
            Opened::ForNothing
        }
        Some(offer) => {
            tracing::info!(books = offer.books.len(), "opened for right-clicked books");
            let door = Door::with_lock(meeting, waits, lock);
            door.unanswered.set(Some(offer.id));
            door.answer(HandOver::Taken);
            Opened::ToSend(offer.books, door)
        }
    }
}

/// Where an open window takes books, for as long as this lives. Of several windows, one does.
pub struct Door {
    meeting: Meeting,
    waits: Waits,
    lock: OnceCell<File>,
    unanswered: Cell<Option<u64>>,
}

impl Door {
    #[must_use]
    pub fn open(meeting: Meeting, waits: Waits) -> Self {
        let lock = window_lock(&meeting);
        Self::with_lock(meeting, waits, lock)
    }

    fn with_lock(meeting: Meeting, waits: Waits, lock: Option<File>) -> Self {
        Self {
            meeting,
            waits,
            lock: lock.map_or_default(OnceCell::from),
            unanswered: Cell::default(),
        }
    }

    /// As the list of books names them. Each is answered before the next comes.
    pub fn offers(&self) -> impl Stream<Item = Box<[BookFile]>> {
        use async_io::Timer;
        use futures_lite::StreamExt;

        Timer::interval(self.waits.window_looks)
            .then(|_| self.look())
            .filter_map(core::convert::identity)
    }

    pub fn answer(&self, answer: HandOver) {
        use calibre_files_frontend::Answered;

        use super::ANSWER;

        if let Some(id) = self.unanswered.take() {
            tracing::info!(?answer, "right-clicked books");
            drop(
                self.meeting
                    .write(ANSWER, &Answered { id, answer })
                    .inspect_err(|error| tracing::warn!(%error, "an offer can't be answered")),
            );
        }
    }

    async fn look(&self) -> Option<Box<[BookFile]>> {
        if self.unanswered.get().is_some() || !self.is_the_one() {
            return None;
        }
        let offer = self.meeting.take::<Offer>(OFFER, self.waits.offer_kept)?;
        tracing::info!(books = offer.books.len(), "right-clicked books are offered");
        self.unanswered.set(Some(offer.id));
        let listed = as_listed(offer.books).await;
        if listed.is_none() {
            self.answer(HandOver::Refused);
        }
        listed
    }

    fn is_the_one(&self) -> bool {
        self.lock.get().is_some()
            || window_lock(&self.meeting).is_some_and(|lock| self.lock.set(lock).is_ok())
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.answer(HandOver::Refused);
    }
}

fn window_lock(meeting: &Meeting) -> Option<File> {
    meeting
        .lock(WINDOW)
        .inspect_err(|error| tracing::debug!(%error, "the window can't be locked"))
        .ok()
        .flatten()
}

/// Looked up on a thread of its own, as a folder is: the books may be on a drive that no longer
/// answers.
async fn as_listed(books: Box<[BookFile]>) -> Option<Box<[BookFile]>> {
    use std::path::PathBuf;
    use std::thread;

    use crate::folders::named;

    let (sender, listed) = async_channel::bounded(1);
    thread::Builder::new()
        .name("hand-over".to_owned())
        .spawn(move || {
            let books: Vec<PathBuf> = books.iter().map(|book| (&*book.0).into()).collect();
            drop(sender.try_send(named(&books).files));
        })
        .inspect_err(|error| tracing::error!(%error, "right-clicked books can't be looked up"))
        .ok()?;
    listed.recv().await.ok()
}
