// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A thread for blocking file I/O, shared by whatever in the core needs one.

use core::cell::Cell;
use core::convert::Infallible;
use std::io;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use async_channel::{Receiver, Sender};

use crate::Core;
use crate::abort::Abort;
use crate::hooks::Hooks;

/// Within the 15 bytes Linux keeps of a thread's name.
pub const HELPER_THREAD: &str = "calibre-book-io";

type Job = Box<dyn FnOnce() + Send>;

/// One user's hold on the helper that all of them share.
pub(crate) struct Lease<'core, H: Hooks> {
    core: &'core Core<H>,
    helper: Rc<Helper>,
    /// Each of this user's jobs holds a clone until its result is received or dropped, and each
    /// file it has open until that is closed.
    unfinished: Option<Sender<Infallible>>,
    finished: Receiver<Infallible>,
}

impl<'core, H: Hooks> Lease<'core, H> {
    pub(crate) fn new(core: &'core Core<H>, helper: Rc<Helper>) -> Self {
        let (unfinished, finished) = async_channel::bounded(1);
        Self {
            core,
            helper,
            unfinished: Some(unfinished),
            finished,
        }
    }

    /// For the next work, once nobody waits for the last: a helper that isn't done with that may be
    /// stuck, so it is left first.
    pub(crate) fn renewed(&self) -> io::Result<Self> {
        if self.finished.sender_count() > 1 {
            self.core.leave(&self.helper);
        }
        self.core.helper()
    }

    /// `None` once the helper has stopped.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        self.submit(work).done().await
    }

    pub(crate) fn submit<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Submitted<T> {
        let unfinished = self.unfinished.clone();
        Submitted(self.helper.submit(move || (work(), unfinished)))
    }

    /// `None` once the helper has stopped.
    pub(crate) async fn open<T: Send + 'static>(
        &self,
        open: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> Option<io::Result<Held<T>>> {
        let jobs = self.helper.jobs.clone();
        let unfinished = self.unfinished.clone();
        self.run(move || {
            open().map(|value| Held {
                value: Some(value),
                jobs,
                unfinished,
            })
        })
        .await
    }

    /// Waits for this user's jobs, so that the helper isn't left, unless an abort comes first.
    pub(crate) async fn settled(mut self, abort: &Abort) {
        use futures_lite::FutureExt;

        drop(self.unfinished.take());
        async {
            self.finished.recv().await.ok();
        }
        .or(abort.raised())
        .await;
    }

    /// Whoever comes next must not wait behind another user's job, which may be stuck.
    pub(crate) fn retire(self) {
        self.core.forget(&self.helper);
    }
}

/// A job still unfinished may be stuck on its file, so the helper is left instead of joined.
impl<H: Hooks> Drop for Lease<'_, H> {
    fn drop(&mut self) {
        drop(self.unfinished.take());
        if self.finished.sender_count() > 0 {
            self.core.leave(&self.helper);
        }
    }
}

/// Goes on whether or not anyone waits for it.
pub(crate) struct Submitted<T>(Option<Receiver<(T, Option<Sender<Infallible>>)>>);

impl<T> Submitted<T> {
    /// `None` once the helper has stopped. Dropped before it is ready, it can be asked again.
    pub(crate) async fn done(&self) -> Option<T> {
        self.0.as_ref()?.recv().await.ok().map(|(result, _)| result)
    }
}

/// Closing a file may block as reading it may, so wherever this is dropped, the helper closes it.
pub(crate) struct Held<T: Send + 'static> {
    value: Option<T>,
    jobs: Option<mpsc::Sender<Job>>,
    unfinished: Option<Sender<Infallible>>,
}

impl<T: io::Read + Send> io::Read for Held<T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.value
            .as_mut()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?
            .read(bytes)
    }
}

impl<T: Send + 'static> Drop for Held<T> {
    fn drop(&mut self) {
        let closing = (self.value.take(), self.unfinished.take());
        if let Some(jobs) = &self.jobs {
            drop(jobs.send(Box::new(move || drop(closing))));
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

    fn submit<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<Receiver<T>> {
        let (result, done) = async_channel::bounded(1);
        self.jobs
            .as_ref()?
            .send(Box::new(move || drop(result.send_blocking(work()))))
            .ok()
            .map(|()| done)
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
    use core::time::Duration;
    use std::sync::mpsc;
    use std::thread::{Thread, current};

    use futures_lite::future::block_on;

    use super::{HELPER_THREAD, Helper};

    #[test]
    fn work_runs_on_the_named_helper_and_it_is_joined() {
        let helper = Helper::start().unwrap();
        let name = helper
            .submit(|| std::thread::current().name().map(str::to_owned))
            .map(|done| block_on(done.recv()));
        assert_eq!(name, Some(Ok(Some(HELPER_THREAD.to_owned()))));
        drop(helper);
    }

    #[test]
    fn dropping_the_helper_waits_for_its_job_in_hand() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let helper = Helper::start().unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let job_finished = Arc::clone(&finished);
        drop(helper.submit(move || {
            std::thread::sleep(core::time::Duration::from_millis(100));
            job_finished.store(true, Ordering::SeqCst);
        }));
        drop(helper);
        assert!(finished.load(Ordering::SeqCst));
    }

    /// As closing a file may, on a drive that no longer answers.
    struct DropsSlowly {
        dropping: mpsc::Sender<Thread>,
        let_go: mpsc::Receiver<()>,
    }

    impl Drop for DropsSlowly {
        fn drop(&mut self) {
            self.dropping.send(current()).unwrap();
            self.let_go.recv_timeout(Duration::from_secs(20)).ok();
        }
    }

    #[test]
    fn a_job_is_unfinished_while_its_unheard_result_is_dropped() {
        use std::rc::Rc;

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
        assert_eq!(lease.finished.sender_count(), 2);
    }

    #[test]
    fn what_was_opened_is_dropped_on_the_helper_and_settling_waits_for_that_unless_aborted() {
        use std::io;

        use futures_lite::future::poll_once;

        use crate::Core;
        use crate::abort::Abort;

        let core = Core::new();
        let settling = |abort| {
            let lease = core.helper().unwrap();
            let (dropping, once_dropping) = mpsc::channel();
            let (release, let_go) = mpsc::channel();
            drop(block_on(lease.open(move || {
                io::Result::Ok(DropsSlowly { dropping, let_go })
            })));
            assert_eq!(once_dropping.recv().unwrap().name(), Some(HELPER_THREAD));
            let mut settled = Box::pin(lease.settled(abort));
            assert!(block_on(poll_once(&mut settled)).is_none());
            (release, settled)
        };
        let abort = Abort::default();

        let (release, settled) = settling(&abort);
        release.send(()).unwrap();
        block_on(settled);

        let (release, settled) = settling(&abort);
        abort.raise();
        block_on(settled);
        assert_eq!(release.send(()), Ok(()), "the drop is still in hand");
    }

    #[test]
    fn a_session_stopped_before_its_first_job_shares_no_stuck_helper_with_the_next() {
        use std::rc::Rc;

        use futures_lite::future::poll_once;

        use crate::{BookFile, Cancel, Core, ReportReason, SessionId, StartSend};

        let core = Core::new();
        let stuck = core.helper().unwrap();
        let (_release, released) = mpsc::channel::<()>();
        assert!(block_on(poll_once(stuck.run(move || released.recv()))).is_none());
        let session = core.request(StartSend {
            books: Box::new([BookFile("Never Read - Ann.txt".into())]),
            options: options(),
        });
        drop(core.request(Cancel {
            session: SessionId(1),
        }));
        assert_eq!(block_on(session).unwrap().reason, ReportReason::Cancelled);
        assert!(!Rc::ptr_eq(&stuck.helper, &core.helper().unwrap().helper));
    }

    #[test]
    fn chosen_books_are_read_although_the_helper_from_the_start_is_stuck() {
        use async_io::Timer;
        use futures_lite::{FutureExt, future::poll_once};

        use crate::{BookFile, Core, Listen, ReportReason, SendChosen, SessionId};

        let core = Core::new();
        let mut session = core.request(Listen { options: options() });
        assert!(block_on(poll_once(&mut session)).is_none());
        let stuck = core.helper().unwrap();
        let (_release, released) = mpsc::channel::<()>();
        assert!(block_on(poll_once(stuck.run(move || released.recv()))).is_none());
        drop(stuck);
        drop(core.request(SendChosen {
            session: SessionId(1),
            books: Box::new([BookFile("Not There - Ann.txt".into())]),
        }));
        let reason = block_on(async { Some(session.await.unwrap().reason) }.or(async {
            Timer::after(Duration::from_secs(20)).await;
            None
        }));
        assert_eq!(reason, Some(ReportReason::NothingToSend));
    }

    fn options() -> crate::SendOptions {
        use crate::{Admission, Discovery, Milliseconds, Replace, SendOptions, SourcePolicy};

        SendOptions {
            port: 0,
            connect_timeout: Milliseconds(10_000),
            admission: Admission::Open,
            sources: SourcePolicy::default(),
            discovery: Discovery::Off,
            replace: Replace::Always,
        }
    }
}
