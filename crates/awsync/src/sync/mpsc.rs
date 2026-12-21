//! Multi-producer, single-consumer channels, bounded (`channel`) and unbounded (`unbounded_channel`). The bounded
//! channel's free slots are semaphore permits, so blocked senders queue fairly.
//! Channel errors.

use super::Notify;
use super::semaphore::Semaphore;
use crate::driver::lock;
use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

pub mod error {
    use std::fmt;

    /// The receiver is gone; the value comes back.
    #[derive(PartialEq, Eq, Clone, Copy)]
    pub struct SendError<T>(pub T);

    impl<T> fmt::Debug for SendError<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("SendError { .. }")
        }
    }

    impl<T> fmt::Display for SendError<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("channel closed")
        }
    }

    impl<T> std::error::Error for SendError<T> {}

    /// Why `try_send` failed; the value comes back.
    #[derive(PartialEq, Eq, Clone, Copy)]
    pub enum TrySendError<T> {
        Full(T),
        Closed(T),
    }

    impl<T> TrySendError<T> {
        pub fn into_inner(self) -> T {
            match self {
                TrySendError::Full(v) | TrySendError::Closed(v) => v,
            }
        }
    }

    impl<T> fmt::Debug for TrySendError<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(match self {
                TrySendError::Full(_) => "Full(..)",
                TrySendError::Closed(_) => "Closed(..)",
            })
        }
    }

    impl<T> fmt::Display for TrySendError<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(match self {
                TrySendError::Full(_) => "no available capacity",
                TrySendError::Closed(_) => "channel closed",
            })
        }
    }

    impl<T> std::error::Error for TrySendError<T> {}

    impl<T> From<SendError<T>> for TrySendError<T> {
        fn from(e: SendError<T>) -> Self {
            TrySendError::Closed(e.0)
        }
    }

    /// Why `try_recv` returned nothing.
    #[derive(Debug, PartialEq, Eq, Clone, Copy)]
    pub enum TryRecvError {
        Empty,
        Disconnected,
    }

    impl fmt::Display for TryRecvError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(match self {
                TryRecvError::Empty => "receiving on an empty channel",
                TryRecvError::Disconnected => "receiving on a closed channel",
            })
        }
    }

    impl std::error::Error for TryRecvError {}
}

use error::{SendError, TryRecvError, TrySendError};

struct Chan<T> {
    state: Mutex<State<T>>,
    /// Free slots of a bounded channel; `None` for an unbounded one.
    slots: Option<Semaphore>,
    capacity: usize,
    closed: Notify,
}

struct State<T> {
    queue: VecDeque<T>,
    senders: usize,
    rx_closed: bool,
    rx_waker: Option<Waker>,
}

impl<T> Chan<T> {
    fn new(slots: Option<usize>) -> Arc<Self> {
        Arc::new(Chan {
            state: Mutex::new(State { queue: VecDeque::new(), senders: 1, rx_closed: false, rx_waker: None }),
            slots: slots.map(Semaphore::new),
            capacity: slots.unwrap_or(usize::MAX),
            closed: Notify::new(),
        })
    }

    fn push(&self, value: T) -> Result<(), T> {
        let mut st = lock(&self.state);
        if st.rx_closed {
            return Err(value);
        }
        st.queue.push_back(value);
        let waker = st.rx_waker.take();
        drop(st);
        if let Some(w) = waker {
            w.wake();
        }
        Ok(())
    }

    fn poll_recv(&self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut st = lock(&self.state);
        if let Some(v) = st.queue.pop_front() {
            drop(st);
            if let Some(s) = &self.slots {
                s.add_permits(1);
            }
            return Poll::Ready(Some(v));
        }
        if st.senders == 0 || st.rx_closed {
            return Poll::Ready(None);
        }
        st.rx_waker = Some(cx.waker().clone());
        Poll::Pending
    }

    fn try_recv(&self) -> Result<T, TryRecvError> {
        let mut st = lock(&self.state);
        if let Some(v) = st.queue.pop_front() {
            drop(st);
            if let Some(s) = &self.slots {
                s.add_permits(1);
            }
            return Ok(v);
        }
        if st.senders == 0 || st.rx_closed { Err(TryRecvError::Disconnected) } else { Err(TryRecvError::Empty) }
    }

    fn close_rx(&self) {
        lock(&self.state).rx_closed = true;
        if let Some(s) = &self.slots {
            s.close();
        }
        self.closed.notify_waiters();
    }

    fn add_sender(&self) {
        lock(&self.state).senders += 1;
    }

    fn try_add_sender(&self) -> bool {
        let mut st = lock(&self.state);
        if st.senders == 0 {
            return false;
        }
        st.senders += 1;
        true
    }

    fn drop_sender(&self) {
        let mut st = lock(&self.state);
        st.senders -= 1;
        let waker = if st.senders == 0 { st.rx_waker.take() } else { None };
        drop(st);
        if let Some(w) = waker {
            w.wake();
        }
    }

    fn is_closed(&self) -> bool {
        lock(&self.state).rx_closed
    }

    async fn wait_closed(&self) {
        loop {
            let notified = self.closed.notified();
            if self.is_closed() {
                return;
            }
            notified.await;
        }
    }

    fn len(&self) -> usize {
        lock(&self.state).queue.len()
    }
}

/// Makes a bounded channel with room for `buffer` messages.
pub fn channel<T>(buffer: usize) -> (Sender<T>, Receiver<T>) {
    assert!(buffer > 0, "mpsc bounded channel requires buffer > 0");
    let chan = Chan::new(Some(buffer));
    (Sender { chan: chan.clone() }, Receiver { chan })
}

/// Makes a channel without a limit.
pub fn unbounded_channel<T>() -> (UnboundedSender<T>, UnboundedReceiver<T>) {
    let chan = Chan::new(None);
    (UnboundedSender { chan: chan.clone() }, UnboundedReceiver { chan })
}

pub struct Sender<T> {
    chan: Arc<Chan<T>>,
}

impl<T> Sender<T> {
    fn slots(&self) -> &Semaphore {
        self.chan.slots.as_ref().expect("a bounded channel has slots")
    }

    pub async fn send(&self, value: T) -> Result<(), SendError<T>> {
        if self.slots().take(1).await.is_err() {
            return Err(SendError(value));
        }
        self.chan.push(value).map_err(SendError)
    }

    pub fn try_send(&self, value: T) -> Result<(), TrySendError<T>> {
        match self.slots().try_take(1) {
            Ok(()) => self.chan.push(value).map_err(TrySendError::Closed),
            Err(super::TryAcquireError::Closed) => Err(TrySendError::Closed(value)),
            Err(super::TryAcquireError::NoPermits) => Err(TrySendError::Full(value)),
        }
    }

    pub fn blocking_send(&self, value: T) -> Result<(), SendError<T>> {
        crate::runtime::park_on(self.send(value))
    }

    pub async fn send_timeout(&self, value: T, timeout: std::time::Duration) -> Result<(), SendError<T>> {
        match crate::time::timeout(timeout, self.slots().take(1)).await {
            Ok(Ok(())) => self.chan.push(value).map_err(SendError),
            _ => Err(SendError(value)),
        }
    }

    pub fn is_closed(&self) -> bool {
        self.chan.is_closed()
    }

    pub async fn closed(&self) {
        self.chan.wait_closed().await
    }

    pub fn capacity(&self) -> usize {
        self.slots().available_permits()
    }

    pub fn max_capacity(&self) -> usize {
        self.chan.capacity
    }

    pub fn same_channel(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.chan, &other.chan)
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        self.chan.add_sender();
        Sender { chan: self.chan.clone() }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.chan.drop_sender();
    }
}

impl<T> fmt::Debug for Sender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sender")
    }
}

pub struct Receiver<T> {
    chan: Arc<Chan<T>>,
}

impl<T> Receiver<T> {
    pub async fn recv(&mut self) -> Option<T> {
        std::future::poll_fn(|cx| self.chan.poll_recv(cx)).await
    }

    pub fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.chan.poll_recv(cx)
    }

    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        self.chan.try_recv()
    }

    pub fn blocking_recv(&mut self) -> Option<T> {
        crate::runtime::park_on(self.recv())
    }

    pub async fn recv_many(&mut self, buffer: &mut Vec<T>, limit: usize) -> usize {
        if limit == 0 {
            return 0;
        }
        match self.recv().await {
            None => 0,
            Some(first) => {
                buffer.push(first);
                let mut n = 1;
                while n < limit {
                    match self.chan.try_recv() {
                        Ok(v) => {
                            buffer.push(v);
                            n += 1;
                        }
                        Err(_) => break,
                    }
                }
                n
            }
        }
    }

    pub fn close(&mut self) {
        self.chan.close_rx();
    }

    pub fn is_closed(&self) -> bool {
        self.chan.is_closed() || lock(&self.chan.state).senders == 0
    }

    pub fn len(&self) -> usize {
        self.chan.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn capacity(&self) -> usize {
        self.chan.slots.as_ref().map_or(usize::MAX, Semaphore::available_permits)
    }

    pub fn max_capacity(&self) -> usize {
        self.chan.capacity
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.chan.close_rx();
    }
}

impl<T> fmt::Debug for Receiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Receiver")
    }
}

pub struct UnboundedSender<T> {
    chan: Arc<Chan<T>>,
}

impl<T> UnboundedSender<T> {
    pub fn send(&self, value: T) -> Result<(), SendError<T>> {
        self.chan.push(value).map_err(SendError)
    }

    pub fn is_closed(&self) -> bool {
        self.chan.is_closed()
    }

    pub async fn closed(&self) {
        self.chan.wait_closed().await
    }

    pub fn same_channel(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.chan, &other.chan)
    }

    pub fn downgrade(&self) -> WeakUnboundedSender<T> {
        WeakUnboundedSender { chan: Arc::downgrade(&self.chan) }
    }
}

pub struct WeakUnboundedSender<T> {
    chan: std::sync::Weak<Chan<T>>,
}

impl<T> WeakUnboundedSender<T> {
    pub fn upgrade(&self) -> Option<UnboundedSender<T>> {
        let chan = self.chan.upgrade()?;
        chan.try_add_sender().then_some(UnboundedSender { chan })
    }
}

impl<T> Clone for WeakUnboundedSender<T> {
    fn clone(&self) -> Self {
        WeakUnboundedSender { chan: self.chan.clone() }
    }
}

impl<T> fmt::Debug for WeakUnboundedSender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WeakUnboundedSender")
    }
}

impl<T> Clone for UnboundedSender<T> {
    fn clone(&self) -> Self {
        self.chan.add_sender();
        UnboundedSender { chan: self.chan.clone() }
    }
}

impl<T> Drop for UnboundedSender<T> {
    fn drop(&mut self) {
        self.chan.drop_sender();
    }
}

impl<T> fmt::Debug for UnboundedSender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnboundedSender")
    }
}

pub struct UnboundedReceiver<T> {
    chan: Arc<Chan<T>>,
}

impl<T> UnboundedReceiver<T> {
    pub async fn recv(&mut self) -> Option<T> {
        std::future::poll_fn(|cx| self.chan.poll_recv(cx)).await
    }

    pub fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.chan.poll_recv(cx)
    }

    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        self.chan.try_recv()
    }

    pub fn blocking_recv(&mut self) -> Option<T> {
        crate::runtime::park_on(self.recv())
    }

    pub fn close(&mut self) {
        self.chan.close_rx();
    }

    pub fn is_closed(&self) -> bool {
        self.chan.is_closed() || lock(&self.chan.state).senders == 0
    }

    pub fn len(&self) -> usize {
        self.chan.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T> Drop for UnboundedReceiver<T> {
    fn drop(&mut self) {
        self.chan.close_rx();
    }
}

impl<T> fmt::Debug for UnboundedReceiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnboundedReceiver")
    }
}
