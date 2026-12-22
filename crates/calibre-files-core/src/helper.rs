// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A thread for blocking file I/O, shared by whatever in the core needs one.

use core::cell::Cell;
use std::io;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use crate::Core;
use crate::hooks::Hooks;

/// Within the 15 bytes Linux keeps of a thread's name.
pub const HELPER_THREAD: &str = "calibre-book-io";

type Job = Box<dyn FnOnce() + Send>;

/// One user's hold on the helper that all of them share.
pub(crate) struct Lease<'core, H: Hooks> {
    core: &'core Core<H>,
    helper: Rc<Helper>,
    /// Each of this user's jobs holds a clone until its result is received, or dropped unheard.
    unfinished: Arc<()>,
}

impl<'core, H: Hooks> Lease<'core, H> {
    pub(crate) fn new(core: &'core Core<H>, helper: Rc<Helper>) -> Self {
        Self {
            core,
            helper,
            unfinished: Arc::new(()),
        }
    }

    /// `None` once the helper has stopped.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let unfinished = Arc::clone(&self.unfinished);
        self.helper
            .run(move || (work(), unfinished))
            .await
            .map(|(result, _)| result)
    }

    /// Whoever comes next must not wait behind another user's job, which may be stuck.
    pub(crate) fn retire(self) {
        self.core.forget(&self.helper);
    }
}

/// A job still unfinished may be stuck on its file, so the helper is left instead of joined.
impl<H: Hooks> Drop for Lease<'_, H> {
    fn drop(&mut self) {
        if Arc::strong_count(&self.unfinished) > 1 {
            self.core.leave(&self.helper);
        }
    }
}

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

    async fn run<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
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
    use std::sync::mpsc;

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

    /// As closing a file may, on a drive that no longer answers.
    struct DropsSlowly {
        dropping: mpsc::Sender<()>,
        let_go: mpsc::Receiver<()>,
    }

    impl Drop for DropsSlowly {
        fn drop(&mut self) {
            self.dropping.send(()).unwrap();
            self.let_go.recv().ok();
        }
    }

    #[test]
    fn a_job_is_unfinished_while_its_unheard_result_is_dropped() {
        use std::rc::Rc;
        use std::sync::Arc;

        use futures_lite::future::poll_once;

        use super::Lease;
        use crate::Core;

        let core = Core::new();
        let lease = Lease::new(&core, Rc::new(Helper::start().unwrap()));
        let (dropping, once_dropping) = mpsc::channel();
        let (_release, let_go) = mpsc::channel();
        let (start, started) = mpsc::channel();
        assert!(
            block_on(poll_once(lease.run(move || {
                started.recv().ok();
                DropsSlowly { dropping, let_go }
            })))
            .is_none()
        );
        start.send(()).unwrap();
        once_dropping.recv().unwrap();
        assert_eq!(Arc::strong_count(&lease.unfinished), 2);
    }

    #[test]
    fn a_session_stopped_before_its_first_job_shares_no_stuck_helper_with_the_next() {
        use std::rc::Rc;

        use futures_lite::future::poll_once;

        use crate::{
            Admission, BookFile, Cancel, Core, Discovery, Milliseconds, ReportReason, SendOptions,
            SessionId, SourcePolicy, StartSend,
        };

        let core = Core::new();
        let stuck = core.helper().unwrap();
        let (_release, released) = mpsc::channel::<()>();
        assert!(block_on(poll_once(stuck.run(move || released.recv()))).is_none());
        let session = core.request(StartSend {
            books: Box::new([BookFile("Never Read - Ann.txt".into())]),
            options: SendOptions {
                port: 0,
                connect_timeout: Milliseconds(10_000),
                admission: Admission::Open,
                sources: SourcePolicy::default(),
                discovery: Discovery::Off,
            },
        });
        drop(core.request(Cancel {
            session: SessionId(1),
        }));
        assert_eq!(block_on(session).unwrap().reason, ReportReason::Cancelled);
        assert!(!Rc::ptr_eq(&stuck.helper, &core.helper().unwrap().helper));
    }
}
