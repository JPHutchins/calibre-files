// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::PathBuf;

use calibre_files_core::BookFile;
use calibre_files_frontend::{Untaken, Why};

use super::{Meeting, OFFER, UNTAKEN, Waits, is_older, within};

/// Returns at once when another program collects the files.
///
/// # Errors
///
/// When a file can't be handed to that other program, or none could open a window.
pub fn hand_over(
    meeting: &Meeting,
    files: &[PathBuf],
    waits: &Waits,
    open_a_window: &impl Fn() -> io::Result<()>,
) -> io::Result<()> {
    files
        .iter()
        .try_for_each(|file| meeting.click(file))
        .inspect_err(log_failure)?;
    let collector = Collector {
        meeting,
        waits,
        open_a_window,
    };
    core::iter::successors(collector.round(&BTreeSet::new()), |round| {
        collector.round(&round.handled)
    })
    .map(|round| round.result.inspect_err(log_failure))
    .fold(Ok(()), Result::and)
}

fn log_failure(error: &io::Error) {
    tracing::error!(%error, "right-clicked files can't be handed over");
}

struct Round {
    /// In this round and all before it, also where a file couldn't be deleted.
    handled: BTreeSet<PathBuf>,
    result: io::Result<()>,
}

struct Collector<'a, W> {
    meeting: &'a Meeting,
    waits: &'a Waits,
    open_a_window: &'a W,
}

impl<W: Fn() -> io::Result<()>> Collector<'_, W> {
    /// `None` when no file waits, or another program has the lock: that one looks again once it has
    /// let go of it, so a file that came too late for its last look isn't left behind.
    fn round(&self, handled: &BTreeSet<PathBuf>) -> Option<Round> {
        use super::COLLECTING;

        let waiting = self.clicks(handled);
        waiting.first()?;
        let (clicks, result) = match self.meeting.lock(COLLECTING) {
            Err(error) => (waiting, Err(error)),
            Ok(lock) => {
                let _lock = lock?;
                self.forget_the_old();
                let clicks = self.collected(handled);
                let result = self.handed(&clicks);
                (clicks, result)
            }
        };
        Some(Round {
            handled: handled.iter().cloned().chain(clicks).collect(),
            result,
        })
    }

    fn clicks(&self, handled: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
        self.meeting
            .files()
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
                    && path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with("click-"))
                    && !handled.contains(path)
                    && !is_older(path, self.waits.click_kept)
            })
            .collect()
    }

    /// With the lock, no message can still be waiting for its window.
    fn forget_the_old(&self) {
        drop(fs::remove_file(self.meeting.path(UNTAKEN)));
        self.meeting
            .files()
            .filter(|path| {
                path.extension().is_none_or(|extension| extension != "lock")
                    && is_older(path, self.waits.click_kept)
            })
            .for_each(|path| drop(fs::remove_file(path)));
    }

    /// What doesn't fit in one offer is left for the next.
    fn collected(&self, handled: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
        use std::time::Instant;

        use calibre_files_frontend::{MOST_HANDED, MOST_OFFER_BYTES};

        struct Seen {
            clicks: BTreeSet<PathBuf>,
            since: Instant,
        }

        let begun = Instant::now();
        core::iter::successors(
            Some(Seen {
                clicks: self.clicks(handled),
                since: begun,
            }),
            |seen| {
                (seen.since.elapsed() < self.waits.quiet && begun.elapsed() < self.waits.collection)
                    .then(|| {
                        std::thread::sleep(self.waits.look);
                        let clicks = self.clicks(handled);
                        Seen {
                            since: if clicks == seen.clicks {
                                seen.since
                            } else {
                                Instant::now()
                            },
                            clicks,
                        }
                    })
            },
        )
        .last()
        .into_iter()
        .flat_map(|seen| seen.clicks)
        .take(MOST_HANDED)
        .scan(0_u64, |bytes, click| {
            let first = *bytes == 0;
            *bytes = bytes.saturating_add(fs::metadata(&click).map_or(0, |click| click.len()));
            (first || usize::try_from(*bytes).is_ok_and(|bytes| bytes < MOST_OFFER_BYTES))
                .then_some(click)
        })
        .collect()
    }

    fn handed(&self, clicks: &BTreeSet<PathBuf>) -> io::Result<()> {
        use calibre_files_frontend::{Click, can_be_handed, in_name_order};

        use super::read;

        let forget = || clicks.iter().for_each(|click| drop(fs::remove_file(click)));
        let (books, others): (Vec<BookFile>, Vec<BookFile>) = in_name_order(
            clicks
                .iter()
                .filter_map(|click| read::<Click>(click))
                .map(|click| click.book),
        )
        .into_iter()
        .partition(can_be_handed);
        tracing::info!(
            files = clicks.len(),
            books = books.len(),
            others = others.len(),
            "collected what was right-clicked"
        );
        let untaken = if books.is_empty() {
            forget();
            Ok(None)
        } else {
            self.offered(books.into(), forget)
        };
        let others = (!others.is_empty()).then(|| Untaken {
            why: Why::NotABook,
            books: others.into(),
        });
        [untaken, Ok(others)]
            .into_iter()
            .map(|untaken| untaken?.map_or(Ok(()), |untaken| self.tell(&untaken)))
            .fold(Ok(()), Result::and)
    }

    /// `None` once a window has the books. They are only forgotten once the offer is there, so that
    /// one of the two is left when this program is killed.
    fn offered(
        &self,
        books: Box<[BookFile]>,
        forget: impl FnOnce(),
    ) -> io::Result<Option<Untaken>> {
        use calibre_files_frontend::{Answered, HandOver, Offer};

        use super::ANSWER;

        let Self { meeting, waits, .. } = self;
        let offer = Offer {
            id: super::nanos(),
            books,
        };
        meeting.write(OFFER, &offer)?;
        forget();
        let missed = self
            .missed()
            .inspect_err(|_| drop(fs::remove_file(meeting.path(OFFER))))?;
        let why = match missed {
            Some(missed) if meeting.take::<Offer>(OFFER, waits.click_kept).is_some() => {
                Some(missed)
            }
            Some(_) | None => match within(waits.answer, waits.look, || {
                meeting
                    .take::<Answered>(ANSWER, waits.click_kept)
                    .filter(|answered| answered.id == offer.id)
            })
            .map(|answered| answered.answer)
            {
                Some(HandOver::Taken) => None,
                Some(HandOver::Refused) => Some(Why::Busy),
                None => Some(Why::Unanswered),
            },
        };
        tracing::info!(untaken = ?why, "offered the books to a window");
        Ok(why.map(|why| Untaken {
            why,
            books: offer.books,
        }))
    }

    /// `None` once a window took the offer.
    fn missed(&self) -> io::Result<Option<Why>> {
        let open = self.is_a_window_open()?;
        tracing::info!(open, "looked for a window");
        if open && self.is_taken_by_the_open() {
            Ok(None)
        } else if self.is_a_window_open()? {
            Ok(Some(Why::Silent))
        } else {
            (self.open_a_window)()?;
            Ok((!self.is_gone_within(self.waits.new_window, OFFER)).then_some(Why::NotOpened))
        }
    }

    /// Not waited for once it has closed.
    fn is_taken_by_the_open(&self) -> bool {
        within(self.waits.open_window, self.waits.look, || {
            (self.is_gone(OFFER) || !self.is_a_window_open().unwrap_or(true)).then_some(())
        });
        self.is_gone(OFFER)
    }

    fn is_a_window_open(&self) -> io::Result<bool> {
        use super::WINDOW;

        Ok(self.meeting.lock(WINDOW)?.is_none())
    }

    fn tell(&self, untaken: &Untaken) -> io::Result<()> {
        self.meeting.write(UNTAKEN, untaken)?;
        (self.open_a_window)()?;
        if self.is_gone_within(self.waits.new_window, UNTAKEN) {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "no window opened to say which weren't sent",
            ))
        }
    }

    fn is_gone_within(&self, limit: core::time::Duration, name: &str) -> bool {
        within(limit, self.waits.look, || self.is_gone(name).then_some(())).is_some()
    }

    fn is_gone(&self, name: &str) -> bool {
        !self.meeting.path(name).exists()
    }
}
