// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The one thread a session owns for book I/O: blocking reads happen there, one at a time, and
//! the executor awaits each. It is started with the session and joined when the session ends.

use std::io;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

/// The helper thread's name, within the 15 bytes Linux keeps of one.
pub const HELPER_THREAD: &str = "calibre-book-io";

type Job = Box<dyn FnOnce() + Send>;

pub(crate) struct Helper {
    jobs: Option<mpsc::Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Helper {
    pub(crate) fn start() -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name(HELPER_THREAD.to_owned())
            .spawn(move || queue.iter().for_each(|job| job()))
            .map(|thread| Self {
                jobs: Some(jobs),
                thread: Some(thread),
            })
    }

    /// Run `work` on the helper and await its result; `None` once the helper has stopped.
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

/// Closing the queue lets the thread finish its job in hand and return; the join waits for that.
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
