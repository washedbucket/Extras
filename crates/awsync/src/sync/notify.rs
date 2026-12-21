//! Notify: wakes one waiting task (keeping a permit when nobody waits) or every waiting task at once.

use crate::driver::lock;
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

pub struct Notify {
    state: Mutex<State>,
}

struct State {
    permit: bool,
    /// Bumped by every `notify_waiters`; a Notified made before the bump completes.
    generation: u64,
    waiters: VecDeque<Arc<Waiter>>,
}

#[derive(Default)]
struct Waiter {
    slot: Mutex<(bool, Option<Waker>)>,
}

impl Notify {
    pub fn new() -> Self {
        Notify::const_new()
    }

    pub const fn const_new() -> Self {
        Notify { state: Mutex::new(State { permit: false, generation: 0, waiters: VecDeque::new() }) }
    }

    pub fn notified(&self) -> Notified<'_> {
        let generation = lock(&self.state).generation;
        Notified { notify: self, generation, waiter: None, done: false }
    }

    pub fn notify_one(&self) {
        let mut st = lock(&self.state);
        let waker = notify_one(&mut st);
        drop(st);
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn notify_waiters(&self) {
        let waiters: Vec<_> = {
            let mut st = lock(&self.state);
            st.generation += 1;
            st.waiters.drain(..).collect()
        };
        for w in waiters {
            let waker = lock(&w.slot).1.take();
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }
}

fn notify_one(st: &mut State) -> Option<Waker> {
    match st.waiters.pop_front() {
        Some(w) => {
            let mut slot = lock(&w.slot);
            slot.0 = true;
            slot.1.take()
        }
        None => {
            st.permit = true;
            None
        }
    }
}

impl Default for Notify {
    fn default() -> Self {
        Notify::new()
    }
}

impl fmt::Debug for Notify {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Notify")
    }
}

/// The future `Notify::notified` returns.
pub struct Notified<'a> {
    notify: &'a Notify,
    generation: u64,
    waiter: Option<Arc<Waiter>>,
    done: bool,
}

impl Future for Notified<'_> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = &mut *self;
        if this.done {
            return Poll::Ready(());
        }
        let mut st = lock(&this.notify.state);
        if st.generation != this.generation {
            this.done = true;
            return Poll::Ready(());
        }
        match &this.waiter {
            Some(w) => {
                let mut slot = lock(&w.slot);
                if slot.0 {
                    this.done = true;
                    return Poll::Ready(());
                }
                slot.1 = Some(cx.waker().clone());
            }
            None => {
                if st.permit {
                    st.permit = false;
                    this.done = true;
                    return Poll::Ready(());
                }
                let w = Arc::new(Waiter::default());
                lock(&w.slot).1 = Some(cx.waker().clone());
                st.waiters.push_back(w.clone());
                this.waiter = Some(w);
            }
        }
        Poll::Pending
    }
}

impl Drop for Notified<'_> {
    fn drop(&mut self) {
        let Some(w) = self.waiter.take() else { return };
        if self.done {
            return;
        }
        let mut st = lock(&self.notify.state);
        let notified = lock(&w.slot).0;
        if notified {
            // This waiter was picked by notify_one but never saw it; pass it on so the notification is not lost.
            let waker = notify_one(&mut st);
            drop(st);
            if let Some(waker) = waker {
                waker.wake();
            }
        } else {
            st.waiters.retain(|x| !Arc::ptr_eq(x, &w));
        }
    }
}
