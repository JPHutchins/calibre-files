// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A thread for blocking file I/O, shared by whatever in the core needs one.

use core::cell::Cell;
use std::io;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

/// Within the 15 bytes Linux keeps of a thread's name.
pub const HELPER_THREAD: &str = "calibre-book-io";

type Job = Box<dyn FnOnce() + Send>;

pub(crate) struct Helper {
    jobs: Option<mpsc::Sender<Job>>,
    thread: Cell<Option<JoinHandle<()>>>,
}

impl Helper {
    pub(crate) fn start() -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name(HELPER_THREAD.to_owned())
            .spawn(move || queue.iter().for_each(|job| job()))
            .map(|thread| Self {
                jobs: Some(jobs),
                thread: Cell::new(Some(thread)),
            })
    }

    /// Lets the thread end by itself, once the job in hand and those queued behind it have: a read
    /// can't be interrupted. `false` if it was left already.
    pub(crate) fn leave(&self) -> bool {
        self.thread.take().is_some()
    }

    /// `None` once the helper has stopped.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let (result, done) = async_channel::bounded(1);
        let sent = self
            .jobs
            .as_ref()
            .map(|jobs| jobs.send(Box::new(move || drop(result.send_blocking(work())))));
        match sent {
            Some(Ok(())) => done.recv().await.ok(),
            Some(Err(_)) | None => None,
        }
    }
}

/// Closing the queue lets the thread finish the job in hand and those queued behind it; the join
/// waits for that, unless the thread was left.
impl Drop for Helper {
    fn drop(&mut self) {
        drop(self.jobs.take());
        if let Some(thread) = self.thread.take() {
            drop(thread.join());
        }
    }
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;

    use super::{HELPER_THREAD, Helper};

    #[test]
    fn work_runs_on_the_named_helper_and_it_is_joined() {
        let helper = Helper::start().unwrap();
        let name = block_on(helper.run(|| std::thread::current().name().map(str::to_owned)));
        assert_eq!(name, Some(Some(HELPER_THREAD.to_owned())));
        drop(helper);
    }

    #[test]
    fn dropping_the_helper_waits_for_its_job_in_hand() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        use futures_lite::future::poll_once;

        let helper = Helper::start().unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let job_finished = Arc::clone(&finished);
        assert_eq!(
            block_on(poll_once(helper.run(move || {
                std::thread::sleep(core::time::Duration::from_millis(100));
                job_finished.store(true, Ordering::SeqCst);
            }))),
            None
        );
        drop(helper);
        assert!(finished.load(Ordering::SeqCst));
    }
}
