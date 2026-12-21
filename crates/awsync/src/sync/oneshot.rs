//! A channel for exactly one value.
//! Oneshot errors.

use crate::driver::lock;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

pub mod error {
    use std::fmt;

    /// The sender was dropped without sending.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RecvError(pub(super) ());

    impl fmt::Display for RecvError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("channel closed")
        }
    }

    impl std::error::Error for RecvError {}

    /// Why `try_recv` returned nothing.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum TryRecvError {
        Empty,
        Closed,
    }

    impl fmt::Display for TryRecvError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(match self {
                TryRecvError::Empty => "channel empty",
                TryRecvError::Closed => "channel closed",
            })
        }
    }

    impl std::error::Error for TryRecvError {}
}

use error::{RecvError, TryRecvError};

struct Inner<T> {
    state: Mutex<State<T>>,
}

struct State<T> {
    value: Option<T>,
    taken: bool,
    tx_gone: bool,
    rx_gone: bool,
    rx_waker: Option<Waker>,
    tx_waker: Option<Waker>,
}

pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let inner = Arc::new(Inner {
        state: Mutex::new(State {
            value: None,
            taken: false,
            tx_gone: false,
            rx_gone: false,
            rx_waker: None,
            tx_waker: None,
        }),
    });
    (Sender { inner: Some(inner.clone()) }, Receiver { inner })
}

pub struct Sender<T> {
    inner: Option<Arc<Inner<T>>>,
}

impl<T> Sender<T> {
    pub fn send(mut self, value: T) -> Result<(), T> {
        let inner = self.inner.take().expect("a sender sends once");
        let mut st = lock(&inner.state);
        st.tx_gone = true;
        if st.rx_gone {
            return Err(value);
        }
        st.value = Some(value);
        let waker = st.rx_waker.take();
        drop(st);
        if let Some(w) = waker {
            w.wake();
        }
        Ok(())
    }

    pub fn is_closed(&self) -> bool {
        self.inner.as_ref().is_none_or(|i| lock(&i.state).rx_gone)
    }

    pub fn poll_closed(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let Some(inner) = &self.inner else { return Poll::Ready(()) };
        let mut st = lock(&inner.state);
        if st.rx_gone {
            return Poll::Ready(());
        }
        st.tx_waker = Some(cx.waker().clone());
        Poll::Pending
    }

    pub async fn closed(&mut self) {
        std::future::poll_fn(|cx| self.poll_closed(cx)).await
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        if let Some(inner) = self.inner.take() {
            let mut st = lock(&inner.state);
            st.tx_gone = true;
            let waker = st.rx_waker.take();
            drop(st);
            if let Some(w) = waker {
                w.wake();
            }
        }
    }
}

impl<T> fmt::Debug for Sender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sender")
    }
}

/// Awaiting the receiver gives the value, or `RecvError` when the sender is gone.
pub struct Receiver<T> {
    inner: Arc<Inner<T>>,
}

impl<T> Receiver<T> {
    pub fn try_recv(&mut self) -> Result<T, TryRecvError> {
        let mut st = lock(&self.inner.state);
        if let Some(v) = st.value.take() {
            st.taken = true;
            return Ok(v);
        }
        if st.tx_gone || st.taken { Err(TryRecvError::Closed) } else { Err(TryRecvError::Empty) }
    }

    pub fn blocking_recv(self) -> Result<T, RecvError> {
        crate::runtime::park_on(self)
    }

    pub fn close(&mut self) {
        let mut st = lock(&self.inner.state);
        st.rx_gone = true;
        let waker = st.tx_waker.take();
        drop(st);
        if let Some(w) = waker {
            w.wake();
        }
    }

    pub fn is_terminated(&self) -> bool {
        lock(&self.inner.state).taken
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.inner.state).value.is_none()
    }
}

impl<T> Future for Receiver<T> {
    type Output = Result<T, RecvError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut st = lock(&self.inner.state);
        if let Some(v) = st.value.take() {
            st.taken = true;
            return Poll::Ready(Ok(v));
        }
        if st.tx_gone || st.taken {
            return Poll::Ready(Err(RecvError(())));
        }
        st.rx_waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.close();
    }
}

impl<T> fmt::Debug for Receiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Receiver")
    }
}
