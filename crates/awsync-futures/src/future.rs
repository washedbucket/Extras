//! Future helpers: `FutureExt`, `join`, `join_all`, `Shared`, `BoxFuture` and a few constructors.

use std::any::Any;
use std::panic::{AssertUnwindSafe, UnwindSafe};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

pub use std::future::{Future, Pending, Ready, pending, poll_fn, ready};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type LocalBoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// A future that is either still running or finished with its output kept.
enum MaybeDone<F: Future> {
    Running(Pin<Box<F>>),
    Done(F::Output),
    Taken,
}

impl<F: Future> MaybeDone<F> {
    /// Polls if running; returns whether it is done.
    fn poll(&mut self, cx: &mut Context<'_>) -> bool {
        if let MaybeDone::Running(f) = self {
            match f.as_mut().poll(cx) {
                Poll::Ready(v) => *self = MaybeDone::Done(v),
                Poll::Pending => return false,
            }
        }
        true
    }

    fn take(&mut self) -> Option<F::Output> {
        match std::mem::replace(self, MaybeDone::Taken) {
            MaybeDone::Done(v) => Some(v),
            other => {
                *self = other;
                None
            }
        }
    }
}

/// Waits for two futures together.
pub struct Join<A: Future, B: Future> {
    a: MaybeDone<A>,
    b: MaybeDone<B>,
}

impl<A: Future, B: Future> Unpin for Join<A, B> {}

pub fn join<A: Future, B: Future>(a: A, b: B) -> Join<A, B> {
    Join { a: MaybeDone::Running(Box::pin(a)), b: MaybeDone::Running(Box::pin(b)) }
}

impl<A: Future, B: Future> Future for Join<A, B> {
    type Output = (A::Output, B::Output);
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let a = this.a.poll(cx);
        let b = this.b.poll(cx);
        if a && b
            && let (Some(a), Some(b)) = (this.a.take(), this.b.take())
        {
            return Poll::Ready((a, b));
        }
        Poll::Pending
    }
}

/// Waits for every future and returns their outputs in order.
pub struct JoinAll<F: Future> {
    items: Vec<MaybeDone<F>>,
}

impl<F: Future> Unpin for JoinAll<F> {}

pub fn join_all<I>(iter: I) -> JoinAll<I::Item>
where
    I: IntoIterator,
    I::Item: Future,
{
    JoinAll { items: iter.into_iter().map(|f| MaybeDone::Running(Box::pin(f))).collect() }
}

impl<F: Future> Future for JoinAll<F> {
    type Output = Vec<F::Output>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Vec<F::Output>> {
        let this = self.get_mut();
        let mut all = true;
        for item in this.items.iter_mut() {
            all &= item.poll(cx);
        }
        if all { Poll::Ready(this.items.iter_mut().filter_map(MaybeDone::take).collect()) } else { Poll::Pending }
    }
}

/// Wakes every task that waits on a `Shared` future.
#[derive(Default)]
struct Notifier {
    wakers: Mutex<Vec<Waker>>,
}

impl Notifier {
    fn register(&self, waker: &Waker) {
        let mut list = self.wakers.lock().unwrap_or_else(|e| e.into_inner());
        if !list.iter().any(|w| w.will_wake(waker)) {
            list.push(waker.clone());
        }
    }
}

impl Wake for Notifier {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let list = std::mem::take(&mut *self.wakers.lock().unwrap_or_else(|e| e.into_inner()));
        for w in list {
            w.wake();
        }
    }
}

enum SharedState<F: Future> {
    Pending(Pin<Box<F>>),
    Done(F::Output),
}

struct SharedInner<F: Future> {
    state: Mutex<SharedState<F>>,
    notifier: Arc<Notifier>,
}

/// A future whose output every clone receives; the work runs once.
pub struct Shared<F: Future> {
    inner: Arc<SharedInner<F>>,
}

impl<F: Future> Clone for Shared<F> {
    fn clone(&self) -> Self {
        Shared { inner: self.inner.clone() }
    }
}

impl<F: Future> Unpin for Shared<F> {}

impl<F: Future> Shared<F>
where
    F::Output: Clone,
{
    /// The output, if the future has finished.
    pub fn peek(&self) -> Option<F::Output> {
        match &*self.inner.state.lock().unwrap_or_else(|e| e.into_inner()) {
            SharedState::Done(v) => Some(v.clone()),
            SharedState::Pending(_) => None,
        }
    }
}

impl<F: Future> Future for Shared<F>
where
    F::Output: Clone,
{
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let inner = &self.inner;
        inner.notifier.register(cx.waker());
        // Current limit: the inner future is polled under the lock, upgrade if a shared future may poll itself.
        let mut state = inner.state.lock().unwrap_or_else(|e| e.into_inner());
        let result = match &mut *state {
            SharedState::Done(v) => return Poll::Ready(v.clone()),
            SharedState::Pending(fut) => {
                let waker = Waker::from(inner.notifier.clone());
                fut.as_mut().poll(&mut Context::from_waker(&waker))
            }
        };
        match result {
            Poll::Ready(v) => {
                *state = SharedState::Done(v.clone());
                drop(state);
                inner.notifier.wake_by_ref();
                Poll::Ready(v)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Turns a panic inside the future into an `Err`.
pub struct CatchUnwind<F> {
    fut: Pin<Box<F>>,
}

impl<F> Unpin for CatchUnwind<F> {}

impl<F: Future + UnwindSafe> Future for CatchUnwind<F> {
    type Output = Result<F::Output, Box<dyn Any + Send>>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let fut = &mut self.get_mut().fut;
        match std::panic::catch_unwind(AssertUnwindSafe(|| fut.as_mut().poll(cx))) {
            Ok(Poll::Ready(v)) => Poll::Ready(Ok(v)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(panic) => Poll::Ready(Err(panic)),
        }
    }
}

/// Maps a future's output.
pub struct Map<F, M> {
    fut: Pin<Box<F>>,
    f: Option<M>,
}

impl<F, M> Unpin for Map<F, M> {}

impl<F: Future, M: FnOnce(F::Output) -> T, T> Future for Map<F, M> {
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let this = self.get_mut();
        match this.fut.as_mut().poll(cx) {
            Poll::Ready(v) => match this.f.take() {
                Some(f) => Poll::Ready(f(v)),
                None => panic!("Map polled after completion"),
            },
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Runs a second future made from the first one's output.
pub struct Then<F, Fut2, M> {
    first: Option<Pin<Box<F>>>,
    second: Option<Pin<Box<Fut2>>>,
    f: Option<M>,
}

impl<F, Fut2, M> Unpin for Then<F, Fut2, M> {}

impl<F: Future, Fut2: Future, M: FnOnce(F::Output) -> Fut2> Future for Then<F, Fut2, M> {
    type Output = Fut2::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Fut2::Output> {
        let this = self.get_mut();
        if let Some(first) = &mut this.first {
            let v = match first.as_mut().poll(cx) {
                Poll::Ready(v) => v,
                Poll::Pending => return Poll::Pending,
            };
            this.first = None;
            let f = this.f.take().expect("Then polled after completion");
            this.second = Some(Box::pin(f(v)));
        }
        match &mut this.second {
            Some(second) => second.as_mut().poll(cx),
            None => panic!("Then polled after completion"),
        }
    }
}

pub trait FutureExt: Future {
    fn boxed<'a>(self) -> BoxFuture<'a, Self::Output>
    where
        Self: Sized + Send + 'a,
    {
        Box::pin(self)
    }

    fn boxed_local<'a>(self) -> LocalBoxFuture<'a, Self::Output>
    where
        Self: Sized + 'a,
    {
        Box::pin(self)
    }

    fn shared(self) -> Shared<Self>
    where
        Self: Sized,
        Self::Output: Clone,
    {
        Shared {
            inner: Arc::new(SharedInner {
                state: Mutex::new(SharedState::Pending(Box::pin(self))),
                notifier: Arc::default(),
            }),
        }
    }

    fn catch_unwind(self) -> CatchUnwind<Self>
    where
        Self: Sized + UnwindSafe,
    {
        CatchUnwind { fut: Box::pin(self) }
    }

    fn map<M, T>(self, f: M) -> Map<Self, M>
    where
        Self: Sized,
        M: FnOnce(Self::Output) -> T,
    {
        Map { fut: Box::pin(self), f: Some(f) }
    }

    fn then<Fut2, M>(self, f: M) -> Then<Self, Fut2, M>
    where
        Self: Sized,
        Fut2: Future,
        M: FnOnce(Self::Output) -> Fut2,
    {
        Then { first: Some(Box::pin(self)), second: None, f: Some(f) }
    }

    fn poll_unpin(&mut self, cx: &mut Context<'_>) -> Poll<Self::Output>
    where
        Self: Unpin,
    {
        Pin::new(self).poll(cx)
    }

    /// Polls once and returns the output if it is already there.
    fn now_or_never(self) -> Option<Self::Output>
    where
        Self: Sized,
    {
        let mut fut = std::pin::pin!(self);
        match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(v) => Some(v),
            Poll::Pending => None,
        }
    }
}

impl<F: Future + ?Sized> FutureExt for F {}

/// One of two values or futures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Either<A, B> {
    Left(A),
    Right(B),
}

impl<A: Future + Unpin, B: Future<Output = A::Output> + Unpin> Future for Either<A, B> {
    type Output = A::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<A::Output> {
        match self.get_mut() {
            Either::Left(a) => Pin::new(a).poll(cx),
            Either::Right(b) => Pin::new(b).poll(cx),
        }
    }
}

/// Waits for whichever of two futures finishes first; the other comes back unfinished.
pub struct Select<A, B> {
    inner: Option<(A, B)>,
}

impl<A: Unpin, B: Unpin> Unpin for Select<A, B> {}

pub fn select<A: Future + Unpin, B: Future + Unpin>(a: A, b: B) -> Select<A, B> {
    Select { inner: Some((a, b)) }
}

impl<A: Future + Unpin, B: Future + Unpin> Future for Select<A, B> {
    type Output = Either<(A::Output, B), (B::Output, A)>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let (a, b) = this.inner.as_mut().expect("Select polled after completion");
        if let Poll::Ready(v) = Pin::new(a).poll(cx) {
            let (_, b) = this.inner.take().expect("Select polled after completion");
            return Poll::Ready(Either::Left((v, b)));
        }
        if let Poll::Ready(v) = Pin::new(b).poll(cx) {
            let (a, _) = this.inner.take().expect("Select polled after completion");
            return Poll::Ready(Either::Right((v, a)));
        }
        Poll::Pending
    }
}

/// Waits for every future, stopping at the first error.
pub struct TryJoinAll<F: Future> {
    items: Vec<MaybeDone<F>>,
}

impl<F: Future> Unpin for TryJoinAll<F> {}

pub fn try_join_all<I, T, E>(iter: I) -> TryJoinAll<I::Item>
where
    I: IntoIterator,
    I::Item: Future<Output = Result<T, E>>,
{
    TryJoinAll { items: iter.into_iter().map(|f| MaybeDone::Running(Box::pin(f))).collect() }
}

impl<F: Future<Output = Result<T, E>>, T, E> Future for TryJoinAll<F> {
    type Output = Result<Vec<T>, E>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let mut all = true;
        for item in this.items.iter_mut() {
            if !item.poll(cx) {
                all = false;
            } else if matches!(item, MaybeDone::Done(Err(_)))
                && let Some(Err(e)) = item.take()
            {
                return Poll::Ready(Err(e));
            }
        }
        if !all {
            return Poll::Pending;
        }
        let mut out = Vec::with_capacity(this.items.len());
        for item in this.items.iter_mut() {
            match item.take() {
                Some(Ok(v)) => out.push(v),
                Some(Err(e)) => return Poll::Ready(Err(e)),
                None => {}
            }
        }
        Poll::Ready(Ok(out))
    }
}
