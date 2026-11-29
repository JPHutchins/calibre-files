// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Every observer gets every event, in order, on the executor's thread. An event that coalesces
//! replaces one of its kind waiting at the tail of an observer's queue; no other event is dropped.

use core::cell::{Cell, RefCell};
use core::future::Future;
use core::pin::Pin;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

/// An event whose latest value is all a slow observer needs, such as progress.
pub trait Coalesce {
    /// Whether `self` makes `queued`, waiting at the tail, worthless.
    fn supersedes(&self, queued: &Self) -> bool;
}

/// One observer's subscription; [`Observer::next`] yields its events until the stream closes.
pub struct Observer<E> {
    queue: Rc<Queue<E>>,
}

/// The publishing side: every live observer's queue.
pub(crate) struct Observers<E> {
    queues: RefCell<Vec<Weak<Queue<E>>>>,
}

/// The queue and its doorbell are shared by the publisher and one observer on one thread, so
/// interior mutability is the channel itself.
struct Queue<E> {
    events: RefCell<VecDeque<E>>,
    closed: Cell<bool>,
    ready: event_listener::Event,
}

/// What a look at the queue found.
enum Taken<E> {
    Event(E),
    Closed,
    Nothing,
}

impl<E: Clone + Coalesce> Observers<E> {
    pub(crate) fn new() -> Self {
        Self {
            queues: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn subscribe(&self) -> Observer<E> {
        let queue = Rc::new(Queue {
            events: RefCell::new(VecDeque::new()),
            closed: Cell::new(false),
            ready: event_listener::Event::new(),
        });
        self.queues.borrow_mut().push(Rc::downgrade(&queue));
        Observer { queue }
    }

    pub(crate) fn publish(&self, event: &E) {
        self.live()
            .iter()
            .for_each(|queue| queue.push(event.clone()));
    }

    /// Every observer drains what it has, then sees the end.
    pub(crate) fn close(&self) {
        self.live().iter().for_each(|queue| queue.close());
        self.queues.borrow_mut().clear();
    }

    /// The queues whose observers are still subscribed, forgetting the rest.
    fn live(&self) -> Vec<Rc<Queue<E>>> {
        let live: Vec<_> = self
            .queues
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        self.queues
            .replace(live.iter().map(Rc::downgrade).collect());
        live
    }
}

impl<E: Coalesce> Queue<E> {
    fn push(&self, event: E) {
        let superseded = self
            .events
            .borrow()
            .back()
            .is_some_and(|queued| event.supersedes(queued));
        if superseded {
            self.events.borrow_mut().pop_back();
        }
        self.events.borrow_mut().push_back(event);
        self.ready.notify(usize::MAX);
    }

    fn close(&self) {
        self.closed.set(true);
        self.ready.notify(usize::MAX);
    }

    fn pop(&self) -> Taken<E> {
        match self.events.borrow_mut().pop_front() {
            Some(event) => Taken::Event(event),
            None if self.closed.get() => Taken::Closed,
            None => Taken::Nothing,
        }
    }
}

impl<E: Coalesce> Observer<E> {
    /// The next event, or `None` once the stream has closed and every event has been taken.
    pub fn next(&self) -> Pin<Box<dyn Future<Output = Option<E>> + '_>> {
        Box::pin(async move {
            match self.queue.pop() {
                Taken::Event(event) => Some(event),
                Taken::Closed => None,
                Taken::Nothing => {
                    let ready = self.queue.ready.listen();
                    match self.queue.pop() {
                        Taken::Event(event) => Some(event),
                        Taken::Closed => None,
                        Taken::Nothing => {
                            ready.await;
                            self.next().await
                        }
                    }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use futures_lite::future::block_on;

    use super::{Coalesce, Observers};

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Seen {
        Started(u8),
        Progress(u8),
        Finished(u8),
    }

    impl Coalesce for Seen {
        fn supersedes(&self, queued: &Self) -> bool {
            matches!((self, queued), (Self::Progress(_), Self::Progress(_)))
        }
    }

    fn drained(events: &[Seen]) -> Vec<Seen> {
        let observers = Observers::new();
        let observer = observers.subscribe();
        for event in events {
            observers.publish(event);
        }
        observers.close();
        core::iter::from_fn(|| block_on(observer.next())).collect()
    }

    #[test]
    fn progress_at_the_tail_coalesces_to_the_latest() {
        assert_eq!(
            drained(&[
                Seen::Started(0),
                Seen::Progress(10),
                Seen::Progress(20),
                Seen::Progress(30),
                Seen::Finished(0),
            ]),
            [Seen::Started(0), Seen::Progress(30), Seen::Finished(0)]
        );
    }

    #[test]
    fn progress_behind_another_event_is_kept() {
        assert_eq!(
            drained(&[Seen::Progress(10), Seen::Finished(0), Seen::Progress(20)]),
            [Seen::Progress(10), Seen::Finished(0), Seen::Progress(20)]
        );
    }

    #[test]
    fn nothing_but_progress_is_ever_dropped() {
        let many: Vec<Seen> = (0..=255)
            .flat_map(|book| [Seen::Started(book), Seen::Finished(book)])
            .collect();
        assert_eq!(drained(&many), many);
    }

    #[test]
    fn every_observer_gets_every_event() {
        let observers = Observers::new();
        let first = observers.subscribe();
        let second = observers.subscribe();
        observers.publish(&Seen::Started(1));
        observers.close();
        assert_eq!(block_on(first.next()), Some(Seen::Started(1)));
        assert_eq!(block_on(second.next()), Some(Seen::Started(1)));
        assert_eq!(block_on(second.next()), None);
    }

    #[test]
    fn a_dropped_observer_is_forgotten() {
        let observers = Observers::<Seen>::new();
        drop(observers.subscribe());
        observers.publish(&Seen::Started(1));
        assert!(observers.queues.borrow().is_empty());
    }

    #[test]
    fn a_waiting_observer_wakes_on_publish() {
        let observers = Observers::new();
        let observer = observers.subscribe();
        let executor = async_executor::LocalExecutor::new();
        let waiting = executor.spawn(async { observer.next().await });
        assert!(executor.try_tick());
        observers.publish(&Seen::Finished(7));
        assert_eq!(block_on(executor.run(waiting)), Some(Seen::Finished(7)));
    }
}
