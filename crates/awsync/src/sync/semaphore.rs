//! A fair counting semaphore. It is the base of the async Mutex, RwLock, OnceCell and the bounded mpsc channel.

use crate::driver::lock;
use std::collections::VecDeque;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

pub struct Semaphore {
    state: Mutex<State>,
}

struct State {
    permits: usize,
    closed: bool,
    waiters: VecDeque<Arc<Waiter>>,
}

struct Waiter {
    needed: usize,
    slot: Mutex<Slot>,
}

#[derive(Default)]
struct Slot {
    assigned: bool,
    closed: bool,
    waker: Option<Waker>,
}

/// The semaphore was closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcquireError(());

impl fmt::Display for AcquireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("semaphore closed")
    }
}

impl std::error::Error for AcquireError {}

/// Why `try_acquire` failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TryAcquireError {
    Closed,
    NoPermits,
}

impl fmt::Display for TryAcquireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TryAcquireError::Closed => "semaphore closed",
            TryAcquireError::NoPermits => "no permits available",
        })
    }
}

impl std::error::Error for TryAcquireError {}

impl Semaphore {
    pub const MAX_PERMITS: usize = usize::MAX >> 3;

    pub fn new(permits: usize) -> Self {
        Semaphore::const_new(permits)
    }

    pub const fn const_new(permits: usize) -> Self {
        Semaphore { state: Mutex::new(State { permits, closed: false, waiters: VecDeque::new() }) }
    }

    pub fn available_permits(&self) -> usize {
        lock(&self.state).permits
    }

    pub fn add_permits(&self, n: usize) {
        let mut st = lock(&self.state);
        st.permits = st.permits.saturating_add(n).min(Self::MAX_PERMITS);
        let wake = assign(&mut st);
        drop(st);
        wake.into_iter().for_each(Waker::wake);
    }

    pub fn close(&self) {
        let waiters: Vec<_> = {
            let mut st = lock(&self.state);
            st.closed = true;
            st.waiters.drain(..).collect()
        };
        for w in waiters {
            let waker = {
                let mut slot = lock(&w.slot);
                slot.closed = true;
                slot.waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        }
    }

    pub fn is_closed(&self) -> bool {
        lock(&self.state).closed
    }

    pub fn forget_permits(&self, n: usize) -> usize {
        let mut st = lock(&self.state);
        let taken = n.min(st.permits);
        st.permits -= taken;
        taken
    }

    pub(crate) fn try_take(&self, n: usize) -> Result<(), TryAcquireError> {
        let mut st = lock(&self.state);
        if st.closed {
            return Err(TryAcquireError::Closed);
        }
        if st.waiters.is_empty() && st.permits >= n {
            st.permits -= n;
            Ok(())
        } else {
            Err(TryAcquireError::NoPermits)
        }
    }

    pub(crate) fn take(&self, n: usize) -> Acquire<'_> {
        Acquire { sem: self, needed: n, waiter: None, done: false }
    }

    pub async fn acquire(&self) -> Result<SemaphorePermit<'_>, AcquireError> {
        self.take(1).await?;
        Ok(SemaphorePermit { sem: self, permits: 1 })
    }

    pub async fn acquire_many(&self, n: u32) -> Result<SemaphorePermit<'_>, AcquireError> {
        self.take(n as usize).await?;
        Ok(SemaphorePermit { sem: self, permits: n as usize })
    }

    pub fn try_acquire(&self) -> Result<SemaphorePermit<'_>, TryAcquireError> {
        self.try_take(1)?;
        Ok(SemaphorePermit { sem: self, permits: 1 })
    }

    pub fn try_acquire_many(&self, n: u32) -> Result<SemaphorePermit<'_>, TryAcquireError> {
        self.try_take(n as usize)?;
        Ok(SemaphorePermit { sem: self, permits: n as usize })
    }

    pub async fn acquire_owned(self: Arc<Self>) -> Result<OwnedSemaphorePermit, AcquireError> {
        self.take(1).await?;
        Ok(OwnedSemaphorePermit { sem: self, permits: 1 })
    }

    pub async fn acquire_many_owned(self: Arc<Self>, n: u32) -> Result<OwnedSemaphorePermit, AcquireError> {
        self.take(n as usize).await?;
        Ok(OwnedSemaphorePermit { sem: self, permits: n as usize })
    }

    pub fn try_acquire_owned(self: Arc<Self>) -> Result<OwnedSemaphorePermit, TryAcquireError> {
        self.try_take(1)?;
        Ok(OwnedSemaphorePermit { sem: self, permits: 1 })
    }

    pub fn try_acquire_many_owned(self: Arc<Self>, n: u32) -> Result<OwnedSemaphorePermit, TryAcquireError> {
        self.try_take(n as usize)?;
        Ok(OwnedSemaphorePermit { sem: self, permits: n as usize })
    }
}

/// Hands permits to waiters at the front of the queue while there are enough; returns the wakers to call.
fn assign(st: &mut State) -> Vec<Waker> {
    let mut wake = Vec::new();
    while let Some(front) = st.waiters.front() {
        if front.needed > st.permits {
            break;
        }
        st.permits -= front.needed;
        let w = st.waiters.pop_front().expect("front exists");
        let mut slot = lock(&w.slot);
        slot.assigned = true;
        if let Some(waker) = slot.waker.take() {
            wake.push(waker);
        }
    }
    wake
}

impl fmt::Debug for Semaphore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Semaphore").field("permits", &self.available_permits()).finish()
    }
}

/// Waits for permits. Dropping it gives back permits it was handed but did not report.
pub(crate) struct Acquire<'a> {
    sem: &'a Semaphore,
    needed: usize,
    waiter: Option<Arc<Waiter>>,
    done: bool,
}

impl Future for Acquire<'_> {
    type Output = Result<(), AcquireError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        if let Some(w) = &this.waiter {
            let mut slot = lock(&w.slot);
            if slot.assigned {
                this.done = true;
                return Poll::Ready(Ok(()));
            }
            if slot.closed {
                this.done = true;
                return Poll::Ready(Err(AcquireError(())));
            }
            slot.waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let mut st = lock(&this.sem.state);
        if st.closed {
            this.done = true;
            return Poll::Ready(Err(AcquireError(())));
        }
        if st.waiters.is_empty() && st.permits >= this.needed {
            st.permits -= this.needed;
            this.done = true;
            return Poll::Ready(Ok(()));
        }
        let w = Arc::new(Waiter {
            needed: this.needed,
            slot: Mutex::new(Slot { waker: Some(cx.waker().clone()), ..Slot::default() }),
        });
        st.waiters.push_back(w.clone());
        this.waiter = Some(w);
        Poll::Pending
    }
}

impl Drop for Acquire<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let Some(w) = self.waiter.take() else { return };
        let mut st = lock(&self.sem.state);
        let assigned = lock(&w.slot).assigned;
        if assigned {
            st.permits += w.needed;
        } else {
            st.waiters.retain(|x| !Arc::ptr_eq(x, &w));
        }
        let wake = assign(&mut st);
        drop(st);
        wake.into_iter().for_each(Waker::wake);
    }
}

/// Permits borrowed from a semaphore; they return when this drops.
#[must_use]
pub struct SemaphorePermit<'a> {
    sem: &'a Semaphore,
    permits: usize,
}

impl SemaphorePermit<'_> {
    pub fn forget(mut self) {
        self.permits = 0;
    }

    pub fn num_permits(&self) -> usize {
        self.permits
    }
}

impl Drop for SemaphorePermit<'_> {
    fn drop(&mut self) {
        if self.permits > 0 {
            self.sem.add_permits(self.permits);
        }
    }
}

impl fmt::Debug for SemaphorePermit<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SemaphorePermit").field("permits", &self.permits).finish()
    }
}

/// Permits owned through an `Arc<Semaphore>`; they return when this drops.
#[must_use]
pub struct OwnedSemaphorePermit {
    sem: Arc<Semaphore>,
    permits: usize,
}

impl OwnedSemaphorePermit {
    pub fn forget(mut self) {
        self.permits = 0;
    }

    pub fn num_permits(&self) -> usize {
        self.permits
    }

    pub fn semaphore(&self) -> &Arc<Semaphore> {
        &self.sem
    }
}

impl Drop for OwnedSemaphorePermit {
    fn drop(&mut self) {
        if self.permits > 0 {
            self.sem.add_permits(self.permits);
        }
    }
}

impl fmt::Debug for OwnedSemaphorePermit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnedSemaphorePermit").field("permits", &self.permits).finish()
    }
}
