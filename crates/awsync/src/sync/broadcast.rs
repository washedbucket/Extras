//! A multi-producer, multi-consumer channel where every receiver sees every value. A receiver that falls more than
//! the capacity behind skips ahead and learns how many values it missed.
//! Broadcast errors.

use crate::driver::lock;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

pub mod error {
    use std::fmt;

    /// Nobody is listening; the value comes back.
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

    #[derive(Debug, PartialEq, Eq, Clone)]
    pub enum RecvError {
        Closed,
        Lagged(u64),
    }

    impl fmt::Display for RecvError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                RecvError::Closed => f.write_str("channel closed"),
                RecvError::Lagged(n) => write!(f, "channel lagged by {n}"),
            }
        }
    }

    impl std::error::Error for RecvError {}

    #[derive(Debug, PartialEq, Eq, Clone)]
    pub enum TryRecvError {
        Empty,
        Closed,
        Lagged(u64),
    }

    impl fmt::Display for TryRecvError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                TryRecvError::Empty => f.write_str("channel empty"),
                TryRecvError::Closed => f.write_str("channel closed"),
                TryRecvError::Lagged(n) => write!(f, "channel lagged by {n}"),
            }
        }
    }

    impl std::error::Error for TryRecvError {}
}

use error::{RecvError, SendError, TryRecvError};

struct Shared<T> {
    state: Mutex<State<T>>,
}

struct State<T> {
    buffer: VecDeque<T>,
    capacity: usize,
    /// Position of the next value to be sent; the buffer holds positions `next - buffer.len() .. next`.
    next: u64,
    senders: usize,
    receivers: usize,
    waiters: HashMap<u64, Waker>,
    next_receiver: u64,
}

pub fn channel<T: Clone>(capacity: usize) -> (Sender<T>, Receiver<T>) {
    assert!(capacity > 0, "broadcast channel capacity cannot be zero");
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            buffer: VecDeque::new(),
            capacity,
            next: 0,
            senders: 1,
            receivers: 1,
            waiters: HashMap::new(),
            next_receiver: 1,
        }),
    });
    (Sender { shared: shared.clone() }, Receiver { shared, next: 0, id: 0 })
}

pub struct Sender<T> {
    shared: Arc<Shared<T>>,
}

impl<T> Sender<T> {
    pub fn send(&self, value: T) -> Result<usize, SendError<T>> {
        let mut st = lock(&self.shared.state);
        if st.receivers == 0 {
            return Err(SendError(value));
        }
        st.buffer.push_back(value);
        if st.buffer.len() > st.capacity {
            st.buffer.pop_front();
        }
        st.next += 1;
        let count = st.receivers;
        let wakers: Vec<Waker> = st.waiters.drain().map(|(_, w)| w).collect();
        drop(st);
        wakers.into_iter().for_each(Waker::wake);
        Ok(count)
    }

    pub fn subscribe(&self) -> Receiver<T> {
        let mut st = lock(&self.shared.state);
        st.receivers += 1;
        st.next_receiver += 1;
        Receiver { shared: self.shared.clone(), next: st.next, id: st.next_receiver }
    }

    pub fn receiver_count(&self) -> usize {
        lock(&self.shared.state).receivers
    }

    pub fn len(&self) -> usize {
        lock(&self.shared.state).buffer.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn same_channel(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        lock(&self.shared.state).senders += 1;
        Sender { shared: self.shared.clone() }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let mut st = lock(&self.shared.state);
        st.senders -= 1;
        let wakers: Vec<Waker> =
            if st.senders == 0 { st.waiters.drain().map(|(_, w)| w).collect() } else { Vec::new() };
        drop(st);
        wakers.into_iter().for_each(Waker::wake);
    }
}

impl<T> fmt::Debug for Sender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("broadcast::Sender")
    }
}

pub struct Receiver<T> {
    shared: Arc<Shared<T>>,
    next: u64,
    id: u64,
}

enum Step<T> {
    Value(T),
    Lagged(u64),
    Closed,
    Empty,
}

impl<T: Clone> Receiver<T> {
    fn step(&mut self, st: &mut State<T>) -> Step<T> {
        let oldest = st.next - st.buffer.len() as u64;
        if self.next < oldest {
            let missed = oldest - self.next;
            self.next = oldest;
            return Step::Lagged(missed);
        }
        if self.next < st.next {
            let value = st.buffer[(self.next - oldest) as usize].clone();
            self.next += 1;
            return Step::Value(value);
        }
        if st.senders == 0 { Step::Closed } else { Step::Empty }
    }

    pub async fn recv(&mut self) -> Result<T, RecvError> {
        std::future::poll_fn(|cx| self.poll_recv(cx)).await
    }

    fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Result<T, RecvError>> {
        let shared = self.shared.clone();
        let mut st = lock(&shared.state);
        match self.step(&mut st) {
            Step::Value(v) => Poll::Ready(Ok(v)),
            Step::Lagged(n) => Poll::Ready(Err(RecvError::Lagged(n))),
            Step::Closed => Poll::Ready(Err(RecvError::Closed)),
            Step::Empty => {
                st.waiters.insert(self.id, cx.waker().clone());
                Poll::Pending
            }
        }
    }

    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        let shared = self.shared.clone();
        let mut st = lock(&shared.state);
        match self.step(&mut st) {
            Step::Value(v) => Ok(v),
            Step::Lagged(n) => Err(TryRecvError::Lagged(n)),
            Step::Closed => Err(TryRecvError::Closed),
            Step::Empty => Err(TryRecvError::Empty),
        }
    }

    pub fn blocking_recv(&mut self) -> Result<T, RecvError> {
        crate::runtime::park_on(self.recv())
    }

    pub fn resubscribe(&self) -> Self {
        let mut st = lock(&self.shared.state);
        st.receivers += 1;
        st.next_receiver += 1;
        Receiver { shared: self.shared.clone(), next: st.next, id: st.next_receiver }
    }

    pub fn len(&self) -> usize {
        let st = lock(&self.shared.state);
        (st.next - self.next.max(st.next - st.buffer.len() as u64)) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let mut st = lock(&self.shared.state);
        st.receivers -= 1;
        st.waiters.remove(&self.id);
    }
}

impl<T> fmt::Debug for Receiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("broadcast::Receiver")
    }
}
