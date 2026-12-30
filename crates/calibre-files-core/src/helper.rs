// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A thread for blocking file I/O, shared by whatever in the core needs one.

use core::cell::{Cell, RefCell};
use core::convert::Infallible;
use core::sync::atomic::{AtomicBool, Ordering};
use core::time::Duration;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use async_channel::{Receiver, Sender};

use crate::Core;
use crate::abort::Abort;
use crate::hooks::Hooks;

/// Within the 15 bytes Linux keeps of a thread's name.
pub const HELPER_THREAD: &str = "calibre-book-io";

/// How long a job waits, from when it was submitted, before a look in hand counts as stuck. A look
/// lets others go first between two reads, so only one read or one opening of a file can hold it up.
const PATIENCE: Duration = Duration::from_millis(500);

type Job = Box<dyn FnOnce(&Worker) + Send>;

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

    /// `None` once the helper has stopped, or when the work panicked.
    pub(crate) async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        self.submit(work).done(self.core).await
    }

    pub(crate) fn submit<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Submitted<T> {
        let unfinished = self.unfinished.clone();
        self.helper.submit(move |_| (work(), unfinished))
    }

    /// For work that nobody else must wait for: not even the end of this lease does.
    pub(crate) fn look<T: Send + 'static>(
        &self,
        look: impl FnOnce(&Worker) -> T + Send + 'static,
    ) -> Submitted<T> {
        self.helper.submit(|worker| (worker.looking(look), None))
    }

    /// `None` once the helper has stopped, or when the work panicked.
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

/// A job still unfinished may be stuck on its file, and so may a look, so the helper is left instead
/// of joined.
impl<H: Hooks> Drop for Lease<'_, H> {
    fn drop(&mut self) {
        drop(self.unfinished.take());
        if self.finished.sender_count() > 0
            || (Rc::strong_count(&self.helper) == 1 && self.helper.looks())
        {
            self.core.leave(&self.helper);
        }
    }
}

/// Goes on whether or not anyone waits for it.
pub(crate) struct Submitted<T> {
    result: Option<Receiver<(T, Option<Sender<Infallible>>)>>,
    begun: Arc<AtomicBool>,
    since: Instant,
    helper: Weak<Helper>,
}

impl<T> Submitted<T> {
    /// `None` once the helper has stopped, or when the work panicked. Dropped before it is ready, it
    /// can be asked again.
    pub(crate) async fn done<H: Hooks>(&self, core: &Core<H>) -> Option<T> {
        use async_io::Timer;
        use futures_lite::{FutureExt, StreamExt, future};

        let result = self.result.as_ref()?;
        async { result.recv().await.ok().map(|(result, _)| result) }
            .or(async {
                Timer::interval_at(
                    self.since.checked_add(PATIENCE).unwrap_or(self.since),
                    PATIENCE,
                )
                .filter_map(|_| self.helper.upgrade())
                .for_each(|helper| {
                    if !self.begun.load(Ordering::Relaxed) {
                        core.relieve(&helper);
                    }
                })
                .await;
                future::pending().await
            })
            .await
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
            drop(jobs.send(Box::new(move |_| drop(closing))));
        }
    }
}

pub(crate) struct Helper {
    jobs: Option<mpsc::Sender<Job>>,
    worker: RefCell<Worker>,
    thread: Cell<Option<JoinHandle<()>>>,
}

impl Helper {
    pub(crate) fn start() -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel();
        let (worker, thread) = Worker::start(Arc::new(Mutex::new(queue)))?;
        Ok(Self {
            jobs: Some(jobs),
            worker: RefCell::new(worker),
            thread: Cell::new(Some(thread)),
        })
    }

    /// Lets the thread end by itself, once the job in hand and those queued behind it have: a read
    /// can't be interrupted. `false` if it was left already.
    pub(crate) fn leave(&self) -> bool {
        self.thread.take().is_some()
    }

    /// Leaves the thread to the look in hand, and the queue to another one. `false` without a look
    /// in hand.
    pub(crate) fn relieve(&self) -> io::Result<bool> {
        let relief = self.worker.borrow().relief()?;
        let relieved = relief.is_some();
        if let Some((worker, thread)) = relief {
            self.worker.replace(worker);
            self.thread.set(self.thread.take().map(|_| thread));
        }
        Ok(relieved)
    }

    fn looks(&self) -> bool {
        self.worker.borrow().in_hand() == InHand::Look
    }

    fn submit<T: Send + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(&Worker) -> (T, Option<Sender<Infallible>>) + Send + 'static,
    ) -> Submitted<T> {
        let (result, done) = async_channel::bounded(1);
        let begun = Arc::<AtomicBool>::default();
        let begins = Arc::clone(&begun);
        Submitted {
            result: self
                .jobs
                .as_ref()
                .and_then(|jobs| {
                    jobs.send(Box::new(move |worker| {
                        begins.store(true, Ordering::Relaxed);
                        drop(result.send_blocking(work(worker)));
                    }))
                    .ok()
                })
                .map(|()| done),
            begun,
            since: Instant::now(),
            helper: Rc::downgrade(self),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InHand {
    /// Or nothing.
    Job,
    Look,
    /// Another thread has the queue.
    LookLeftToIt,
}

/// A thread, as its jobs see it.
#[derive(Clone)]
pub(crate) struct Worker {
    queue: Arc<Mutex<mpsc::Receiver<Job>>>,
    in_hand: Arc<Mutex<InHand>>,
}

impl Worker {
    fn start(queue: Arc<Mutex<mpsc::Receiver<Job>>>) -> io::Result<(Self, JoinHandle<()>)> {
        let worker = Self {
            queue,
            in_hand: Arc::new(Mutex::new(InHand::Job)),
        };
        let works = worker.clone();
        thread::Builder::new()
            .name(HELPER_THREAD.to_owned())
            .spawn(move || {
                core::iter::from_fn(|| works.next(|queue| queue.recv().ok()))
                    .for_each(|job| works.does(job));
            })
            .map(|thread| (worker, thread))
    }

    fn relief(&self) -> io::Result<Option<(Self, JoinHandle<()>)>> {
        let mut in_hand = self.in_hand.lock().unwrap_or_else(PoisonError::into_inner);
        if *in_hand != InHand::Look {
            return Ok(None);
        }
        let relief = Self::start(Arc::clone(&self.queue))?;
        *in_hand = InHand::LookLeftToIt;
        Ok(Some(relief))
    }

    /// A panic costs only the job itself, which then has no result.
    fn does(&self, job: Job) {
        drop(catch_unwind(AssertUnwindSafe(|| job(self))));
    }

    fn looking<T>(&self, look: impl FnOnce(&Self) -> T) -> T {
        self.turns(InHand::Job, InHand::Look);
        let looked = catch_unwind(AssertUnwindSafe(|| look(self)));
        self.turns(InHand::Look, InHand::Job);
        looked.unwrap_or_else(|panicked| resume_unwind(panicked))
    }

    /// Does the jobs that wait behind a look.
    pub(crate) fn lets_others_go_first(&self) {
        if self.turns(InHand::Look, InHand::Job) {
            core::iter::from_fn(|| self.next(|queue| queue.try_recv().ok()))
                .for_each(|job| self.does(job));
            self.turns(InHand::Job, InHand::Look);
        }
    }

    fn next(&self, take: impl FnOnce(&mpsc::Receiver<Job>) -> Option<Job>) -> Option<Job> {
        (self.in_hand() != InHand::LookLeftToIt)
            .then(|| take(&*self.queue.lock().ok()?))
            .flatten()
    }

    fn in_hand(&self) -> InHand {
        *self.in_hand.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `false` when something else than `from` is in hand.
    fn turns(&self, from: InHand, to: InHand) -> bool {
        let mut in_hand = self.in_hand.lock().unwrap_or_else(PoisonError::into_inner);
        let turns = *in_hand == from;
        if turns {
            *in_hand = to;
        }
        turns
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
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::thread::{Thread, current};

    use futures_lite::future::block_on;

    use super::{HELPER_THREAD, Helper, InHand, Lease, Submitted, Worker};
    use crate::{Core, NoHooks};

    #[test]
    fn work_runs_on_the_named_helper_and_it_is_joined() {
        let core = Core::new();
        let helper = Rc::new(Helper::start().unwrap());
        let name = helper.submit(|_| (current().name().map(str::to_owned), None));
        assert_eq!(
            block_on(name.done(&core)),
            Some(Some(HELPER_THREAD.to_owned()))
        );
        drop(helper);
    }

    #[test]
    fn dropping_the_helper_waits_for_its_job_in_hand() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let helper = Rc::new(Helper::start().unwrap());
        let finished = Arc::new(AtomicBool::new(false));
        let job_finished = Arc::clone(&finished);
        drop(helper.submit(move |_| {
            std::thread::sleep(core::time::Duration::from_millis(100));
            job_finished.store(true, Ordering::SeqCst);
            ((), None)
        }));
        drop(helper);
        assert!(finished.load(Ordering::SeqCst));
    }

    /// On a thread of its own, so that a test that waits for what never comes fails instead.
    fn in_time(test: impl FnOnce(&Core, &Lease<'_, NoHooks>) + Send + 'static) {
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let core = Core::new();
            test(&core, &core.helper().unwrap());
            done.send(()).ok();
        });
        assert_eq!(finished.recv_timeout(Duration::from_secs(20)), Ok(()));
    }

    /// It lets others go first once the sender is dropped.
    fn look<T: Send + 'static>(
        lease: &Lease<'_, NoHooks>,
        then: impl FnOnce(&Worker) -> T + Send + 'static,
    ) -> (mpsc::Sender<()>, Submitted<T>) {
        let (submit, submitted) = mpsc::channel();
        let look = lease.look(move |worker| {
            submitted.recv().ok();
            worker.lets_others_go_first();
            then(worker)
        });
        (submit, look)
    }

    #[test]
    fn a_look_does_what_waits_behind_it_between_two_reads_on_the_same_thread() {
        in_time(|core, lease| {
            let (helped, help) = mpsc::channel();
            let (submit, look) = look(lease, move |_| (help.try_recv().ok(), current().id()));
            drop(lease.submit(move || helped.send(current().id()).ok()));
            drop(submit);
            let (helped, looked) = block_on(look.done(core)).unwrap();
            assert_eq!(helped, Some(looked));
        });
    }

    #[test]
    fn a_look_that_is_stuck_keeps_its_thread_and_another_does_what_waits_behind_it() {
        in_time(|core, lease| {
            let (release, look) = look(lease, |_| current().id());
            let job = lease.submit(|| current().id());
            let helped = block_on(job.done(core)).unwrap();
            drop(release);
            assert_ne!(block_on(look.done(core)).unwrap(), helped);
            assert_eq!(block_on(lease.run(|| current().id())), Some(helped));
        });
    }

    #[test]
    fn a_thread_that_was_relieved_takes_no_more_jobs() {
        in_time(|core, lease| {
            let (submit, look) = look(lease, |_| ());
            let relieved = lease.look(|worker| worker.turns(InHand::Look, InHand::LookLeftToIt));
            let left = lease.submit(|| ());
            drop(submit);
            assert_eq!(block_on(relieved.done(core)), Some(true));
            block_on(look.done(core));
            assert!(!left.begun.load(super::Ordering::Relaxed));
        });
    }

    #[test]
    fn a_panic_costs_only_the_job_itself() {
        in_time(|core, lease| {
            for panics in [lease.look(|_| panic!()), lease.submit(|| panic!())] {
                assert_eq!(block_on(panics.done(core)), None::<()>);
                assert!(!lease.helper.looks());
            }
            assert_eq!(block_on(lease.run(|| 1)), Some(1));
        });
    }

    #[test]
    fn a_panic_of_a_job_that_a_look_lets_go_first_costs_only_that_job() {
        in_time(|core, lease| {
            let (submit, look) = look(lease, |worker| worker.in_hand() == InHand::Look);
            let panicked = lease.look(|_| panic!());
            drop(submit);
            assert_eq!(block_on(panicked.done(core)), None::<()>);
            assert_eq!(block_on(look.done(core)), Some(true));
        });
    }

    #[test]
    fn a_helper_that_was_left_is_not_joined_after_it_was_relieved() {
        in_time(|_, lease| {
            let (_release, released) = mpsc::channel::<()>();
            drop(lease.look(move |_| released.recv().ok()));
            assert!(lease.helper.leave());
            while !lease.helper.relieve().unwrap() {}
            assert!(!lease.helper.leave());
        });
    }

    #[test]
    fn a_long_look_that_nothing_waits_behind_keeps_its_helper() {
        in_time(|core, lease| {
            let look = lease.look(|_| {
                std::thread::sleep(super::PATIENCE + Duration::from_millis(200));
                current().id()
            });
            assert_eq!(
                block_on(look.done(core)),
                block_on(lease.run(|| current().id()))
            );
        });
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
        use futures_lite::future::poll_once;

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
        use futures_lite::future::poll_once;

        use crate::{BookFile, Cancel, ReportReason, SessionId, StartSend};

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

        use crate::{BookFile, Listen, ReportReason, SendChosen, SessionId};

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
        use crate::{
            Admission, AfterSend, Discovery, Milliseconds, Replace, SendOptions, SourcePolicy,
        };

        SendOptions {
            port: 0,
            connect_timeout: Milliseconds(10_000),
            admission: Admission::Open,
            sources: SourcePolicy::default(),
            discovery: Discovery::Off,
            replace: Replace::Always,
            after: AfterSend::End,
        }
    }
}
