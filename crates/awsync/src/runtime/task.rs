//! One spawned task: its boxed future, a small state machine so a wake during a poll is never lost, and the harness
//! that turns the output (or a panic) into what the JoinHandle returns.

use super::Shared;
use crate::driver::lock;
use crate::task::{JoinError, JoinHandle, JoinInner};
use std::future::{Future, poll_fn};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

const IDLE: u8 = 0;
const SCHEDULED: u8 = 1;
const RUNNING: u8 = 2;
const NOTIFIED: u8 = 3;
const DONE: u8 = 4;

type BoxFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

pub(crate) struct Task {
    id: u64,
    state: AtomicU8,
    future: Mutex<Option<BoxFuture>>,
    shared: Arc<Shared>,
    pub(crate) aborted: AtomicBool,
}

impl Task {
    pub(crate) fn spawn<F>(shared: &Arc<Shared>, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let join = Arc::new(JoinInner::new());
        let harness = harness(future, Completion { join: join.clone(), finished: false });
        let task = Arc::new(Task {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            state: AtomicU8::new(SCHEDULED),
            future: Mutex::new(Some(Box::pin(harness))),
            shared: shared.clone(),
            aborted: AtomicBool::new(false),
        });
        let handle = JoinHandle::new(join, Some(Arc::downgrade(&task)), task.id);
        shared.owned(task.id).insert(task.id, task.clone());
        let mut q = lock(&shared.queue);
        if q.shutdown {
            drop(q);
            shared.owned(task.id).remove(&task.id);
            task.cancel();
            return handle;
        }
        q.tasks.push_back(task);
        shared.signal(q);
        handle
    }

    pub(crate) fn schedule(self: Arc<Self>) {
        let mut state = self.state.load(Ordering::Acquire);
        loop {
            let next = match state {
                IDLE => SCHEDULED,
                RUNNING => NOTIFIED,
                _ => return,
            };
            match self.state.compare_exchange(state, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(actual) => state = actual,
            }
        }
        if state == IDLE {
            self.shared.clone().push(self);
        }
    }

    pub(crate) fn run(self: Arc<Self>) {
        self.state.store(RUNNING, Ordering::Release);
        let waker = Waker::from(self.clone());
        let mut cx = Context::from_waker(&waker);
        let mut slot = lock(&self.future);
        let done = match slot.as_mut() {
            None => true,
            Some(_) if self.aborted.load(Ordering::Acquire) => true,
            Some(f) => f.as_mut().poll(&mut cx).is_ready(),
        };
        if done {
            let future = slot.take();
            drop(slot);
            self.state.store(DONE, Ordering::Release);
            drop(future);
            self.shared.owned(self.id).remove(&self.id);
            return;
        }
        drop(slot);
        if self.state.compare_exchange(RUNNING, IDLE, Ordering::AcqRel, Ordering::Acquire).is_err() {
            self.state.store(SCHEDULED, Ordering::Release);
            self.shared.clone().push(self);
        }
    }

    /// Drops the future without polling it again; the JoinHandle then reports a cancelled task.
    pub(crate) fn cancel(&self) {
        self.state.store(DONE, Ordering::Release);
        let future = lock(&self.future).take();
        drop(future);
    }
}

impl Wake for Task {
    fn wake(self: Arc<Self>) {
        self.schedule()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.clone().schedule()
    }
}

struct Completion<T> {
    join: Arc<JoinInner<T>>,
    finished: bool,
}

impl<T> Drop for Completion<T> {
    fn drop(&mut self) {
        if !self.finished {
            self.join.complete(Err(JoinError::cancelled()));
        }
    }
}

fn harness<F: Future>(future: F, mut completion: Completion<F::Output>) -> impl Future<Output = ()> {
    async move {
        let mut future = pin!(future);
        let result = poll_fn(|cx| match catch_unwind(AssertUnwindSafe(|| future.as_mut().poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(v)) => Poll::Ready(Ok(v)),
            Err(panic) => Poll::Ready(Err(JoinError::panic(panic))),
        })
        .await;
        completion.finished = true;
        completion.join.complete(result);
    }
}
