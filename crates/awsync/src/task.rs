//! Tasks: `spawn`, `spawn_blocking`, `block_in_place`, `yield_now`, the JoinHandle and its error, and task-local
//! values (`task_local!`).

use crate::driver::lock;
use crate::runtime::{Handle, Task};
use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};

/// Spawns a task on the current runtime. Panics outside a runtime, like tokio.
pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    Handle::current().spawn(future)
}

/// Runs a blocking closure on the blocking pool. Works outside a runtime too.
pub fn spawn_blocking<F, R>(f: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    match Handle::try_current() {
        Ok(handle) => handle.spawn_blocking(f),
        Err(_) => blocking_with(f),
    }
}

pub(crate) fn blocking_with<F, R>(f: F) -> JoinHandle<R>
where
    F: FnOnce() -> R + Send + 'static,
    R: Send + 'static,
{
    let join = Arc::new(JoinInner::new());
    let done = join.clone();
    crate::runtime::spawn_blocking_job(Box::new(move || {
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(JoinError::panic);
        done.complete(out);
    }));
    JoinHandle::new(join, None, 0)
}

/// Runs blocking code on this worker thread.
///
/// Current limit: the worker is not handed to another thread while `f` runs, so with N workers N concurrent calls stall the
/// runtime; hand the queue to a fresh worker (as tokio does) if that limit is ever reached.
pub fn block_in_place<F: FnOnce() -> R, R>(f: F) -> R {
    f()
}

/// Lets other tasks run before this one continues.
pub async fn yield_now() {
    let mut yielded = false;
    std::future::poll_fn(|cx| {
        if yielded {
            return Poll::Ready(());
        }
        yielded = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await
}

pub(crate) struct JoinInner<T> {
    state: Mutex<JoinState<T>>,
}

struct JoinState<T> {
    output: Option<Result<T, JoinError>>,
    waker: Option<Waker>,
    done: bool,
}

impl<T> JoinInner<T> {
    pub(crate) fn new() -> Self {
        JoinInner { state: Mutex::new(JoinState { output: None, waker: None, done: false }) }
    }

    pub(crate) fn complete(&self, output: Result<T, JoinError>) {
        let waker = {
            let mut st = lock(&self.state);
            if st.done {
                return;
            }
            st.done = true;
            st.output = Some(output);
            st.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

/// An owned permission to await a task's output. Dropping it detaches the task.
pub struct JoinHandle<T> {
    inner: Arc<JoinInner<T>>,
    task: Option<Weak<Task>>,
    id: u64,
}

impl<T> Unpin for JoinHandle<T> {}

impl<T> JoinHandle<T> {
    pub(crate) fn new(inner: Arc<JoinInner<T>>, task: Option<Weak<Task>>, id: u64) -> Self {
        JoinHandle { inner, task, id }
    }

    /// Cancels the task; it stops at its next await. Blocking tasks cannot be stopped.
    pub fn abort(&self) {
        abort(&self.task);
    }

    pub fn is_finished(&self) -> bool {
        lock(&self.inner.state).done
    }

    pub fn abort_handle(&self) -> AbortHandle {
        AbortHandle { task: self.task.clone() }
    }

    pub fn id(&self) -> Id {
        Id(self.id)
    }
}

fn abort(task: &Option<Weak<Task>>) {
    if let Some(task) = task.as_ref().and_then(Weak::upgrade) {
        task.aborted.store(true, std::sync::atomic::Ordering::Release);
        task.schedule();
    }
}

impl<T> Future for JoinHandle<T> {
    type Output = Result<T, JoinError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut st = lock(&self.inner.state);
        if let Some(out) = st.output.take() {
            return Poll::Ready(out);
        }
        assert!(!st.done, "JoinHandle polled after it returned");
        st.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl<T> fmt::Debug for JoinHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinHandle").field("id", &self.id).finish()
    }
}

/// Cancels a task without owning its output.
#[derive(Clone)]
pub struct AbortHandle {
    task: Option<Weak<Task>>,
}

impl AbortHandle {
    pub fn abort(&self) {
        abort(&self.task);
    }

    pub fn is_finished(&self) -> bool {
        self.task.as_ref().and_then(Weak::upgrade).is_none()
    }
}

impl fmt::Debug for AbortHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AbortHandle")
    }
}

/// A task's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Id(u64);

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Why a task did not return a value: it was cancelled, or it panicked.
pub struct JoinError {
    repr: Repr,
}

enum Repr {
    Cancelled,
    Panic(Mutex<Box<dyn Any + Send + 'static>>),
}

impl JoinError {
    pub(crate) fn cancelled() -> Self {
        JoinError { repr: Repr::Cancelled }
    }

    pub(crate) fn panic(payload: Box<dyn Any + Send + 'static>) -> Self {
        JoinError { repr: Repr::Panic(Mutex::new(payload)) }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self.repr, Repr::Cancelled)
    }

    pub fn is_panic(&self) -> bool {
        matches!(self.repr, Repr::Panic(_))
    }

    pub fn into_panic(self) -> Box<dyn Any + Send + 'static> {
        self.try_into_panic().expect("`JoinError` reason is not a panic.")
    }

    pub fn try_into_panic(self) -> Result<Box<dyn Any + Send + 'static>, JoinError> {
        match self.repr {
            Repr::Panic(p) => Ok(p.into_inner().unwrap_or_else(|e| e.into_inner())),
            other => Err(JoinError { repr: other }),
        }
    }

    fn message(&self) -> String {
        match &self.repr {
            Repr::Cancelled => "task was cancelled".into(),
            Repr::Panic(p) => {
                let p = lock(p);
                let text =
                    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned());
                match text {
                    Some(t) => format!("task panicked with message {t:?}"),
                    None => "task panicked".into(),
                }
            }
        }
    }
}

impl fmt::Display for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

impl fmt::Debug for JoinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "JoinError::{}", if self.is_cancelled() { "Cancelled" } else { "Panic(..)" })
    }
}

impl std::error::Error for JoinError {}

impl From<JoinError> for std::io::Error {
    fn from(e: JoinError) -> Self {
        std::io::Error::other(e.message())
    }
}

/// A key for a task-local value, made by `task_local!`. The value is set for the length of `scope` and moves in and
/// out of a thread-local slot around every poll, so it follows the task across worker threads.
pub struct LocalKey<T: 'static> {
    #[doc(hidden)]
    pub inner: std::thread::LocalKey<RefCell<Option<T>>>,
}

/// The error `LocalKey::try_with` returns outside a scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessError(());

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("task-local value not set")
    }
}

impl std::error::Error for AccessError {}

impl<T: 'static> LocalKey<T> {
    pub fn scope<F: Future>(&'static self, value: T, future: F) -> TaskLocalFuture<T, F> {
        TaskLocalFuture { key: self, slot: Some(value), future: Box::pin(future) }
    }

    pub fn sync_scope<F: FnOnce() -> R, R>(&'static self, value: T, f: F) -> R {
        let mut slot = Some(value);
        let _guard = Swap::enter(self, &mut slot);
        f()
    }

    pub fn with<F: FnOnce(&T) -> R, R>(&'static self, f: F) -> R {
        match self.try_with(f) {
            Ok(r) => r,
            Err(_) => panic!("cannot access a task-local storage value without setting it first"),
        }
    }

    pub fn try_with<F: FnOnce(&T) -> R, R>(&'static self, f: F) -> Result<R, AccessError> {
        self.inner.with(|cell| {
            let value = cell.borrow();
            match value.as_ref() {
                Some(v) => Ok(f(v)),
                None => Err(AccessError(())),
            }
        })
    }

    pub fn get(&'static self) -> T
    where
        T: Clone,
    {
        self.with(|v| v.clone())
    }
}

/// Puts a value into the slot and takes it back out on drop, even when the scope panics.
struct Swap<'a, T: 'static> {
    key: &'static LocalKey<T>,
    slot: &'a mut Option<T>,
}

impl<'a, T: 'static> Swap<'a, T> {
    fn enter(key: &'static LocalKey<T>, slot: &'a mut Option<T>) -> Self {
        key.inner.with(|cell| std::mem::swap(&mut *cell.borrow_mut(), slot));
        Swap { key, slot }
    }
}

impl<T: 'static> Drop for Swap<'_, T> {
    fn drop(&mut self) {
        let slot = &mut *self.slot;
        self.key.inner.with(|cell| std::mem::swap(&mut *cell.borrow_mut(), slot));
    }
}

/// The future `LocalKey::scope` returns.
pub struct TaskLocalFuture<T: 'static, F> {
    key: &'static LocalKey<T>,
    slot: Option<T>,
    future: Pin<Box<F>>,
}

impl<T: 'static, F> Unpin for TaskLocalFuture<T, F> {}

impl<T: 'static, F: Future> Future for TaskLocalFuture<T, F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = &mut *self;
        let _guard = Swap::enter(this.key, &mut this.slot);
        this.future.as_mut().poll(cx)
    }
}
