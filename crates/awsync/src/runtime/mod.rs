//! Runtimes: a scheduler (one shared run queue) driven either by worker threads (multi-thread) or by the thread that
//! calls `block_on` (current-thread), plus `Handle` for spawning from anywhere inside one.

mod blocking;
mod task;

pub(crate) use blocking::spawn_blocking_job;
pub(crate) use task::Task;

use crate::driver::lock;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::io;
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::Duration;

pub(crate) struct Shared {
    pub(crate) queue: Mutex<Queue>,
    pub(crate) cv: Condvar,
    multi: bool,
    owned: [Mutex<HashMap<u64, Arc<Task>>>; SHARDS],
}

const SHARDS: usize = 16;

pub(crate) struct Queue {
    pub(crate) tasks: VecDeque<Arc<Task>>,
    pub(crate) shutdown: bool,
    /// Threads waiting on `cv`, and whether one of them has been signalled and not yet run.
    sleeping: usize,
    waking: bool,
    /// The current-thread runtime's `block_on` flag: its main future was woken.
    main_woken: bool,
}

impl Shared {
    pub(crate) fn owned(&self, id: u64) -> MutexGuard<'_, HashMap<u64, Arc<Task>>> {
        lock(&self.owned[id as usize % SHARDS])
    }

    pub(crate) fn push(&self, task: Arc<Task>) {
        let mut q = lock(&self.queue);
        if q.shutdown {
            return;
        }
        q.tasks.push_back(task);
        self.signal(q);
    }

    /// Wakes a sleeper unless one is already on its way; signalling for every task would wake threads only to
    /// have them find the queue empty.
    pub(crate) fn signal(&self, mut q: MutexGuard<'_, Queue>) {
        let wake = q.sleeping > 0 && !q.waking;
        q.waking |= wake;
        drop(q);
        if wake {
            self.cv.notify_one();
        }
    }

    fn sleep<'a>(&self, mut q: MutexGuard<'a, Queue>) -> MutexGuard<'a, Queue> {
        q.sleeping += 1;
        q = self.cv.wait(q).unwrap_or_else(|e| e.into_inner());
        q.sleeping -= 1;
        q.waking = false;
        q
    }

    fn shutdown(&self) {
        {
            let mut q = lock(&self.queue);
            q.shutdown = true;
            q.tasks.clear();
        }
        let tasks: Vec<Arc<Task>> =
            self.owned.iter().flat_map(|shard| lock(shard).drain().map(|(_, t)| t).collect::<Vec<_>>()).collect();
        self.cv.notify_all();
        // Dropping a future can run code that spawns or wakes; the queue lock is not held here.
        for task in tasks {
            task.cancel();
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Handle>> = const { RefCell::new(None) };
}

/// Builds a runtime. Both flavours share the process-wide I/O and timer driver.
pub struct Builder {
    multi: bool,
    workers: Option<usize>,
    name: String,
    stack: Option<usize>,
}

impl Builder {
    pub fn new_current_thread() -> Builder {
        Builder { multi: false, workers: None, name: "tokio-runtime-worker".into(), stack: None }
    }

    pub fn new_multi_thread() -> Builder {
        Builder { multi: true, ..Builder::new_current_thread() }
    }

    pub fn enable_all(&mut self) -> &mut Self {
        self
    }

    pub fn enable_io(&mut self) -> &mut Self {
        self
    }

    pub fn enable_time(&mut self) -> &mut Self {
        self
    }

    pub fn worker_threads(&mut self, count: usize) -> &mut Self {
        assert!(count > 0, "worker threads cannot be zero");
        self.workers = Some(count);
        self
    }

    pub fn max_blocking_threads(&mut self, _count: usize) -> &mut Self {
        self
    }

    pub fn thread_name(&mut self, name: impl Into<String>) -> &mut Self {
        self.name = name.into();
        self
    }

    pub fn thread_stack_size(&mut self, bytes: usize) -> &mut Self {
        self.stack = Some(bytes);
        self
    }

    pub fn thread_keep_alive(&mut self, _duration: Duration) -> &mut Self {
        self
    }

    pub fn build(&mut self) -> io::Result<Runtime> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                tasks: VecDeque::new(),
                shutdown: false,
                main_woken: false,
                sleeping: 0,
                waking: false,
            }),
            cv: Condvar::new(),
            multi: self.multi,
            owned: std::array::from_fn(|_| Mutex::new(HashMap::new())),
        });
        let handle = Handle { shared };
        let mut workers = Vec::new();
        if self.multi {
            let count = self.workers.unwrap_or_else(|| thread::available_parallelism().map_or(4, |n| n.get()));
            for _ in 0..count {
                let mut builder = thread::Builder::new().name(self.name.clone());
                if let Some(stack) = self.stack {
                    builder = builder.stack_size(stack);
                }
                let handle = handle.clone();
                workers.push(builder.spawn(move || worker(handle))?);
            }
        }
        // Start the driver now so its thread does not appear in the middle of the first await.
        let _ = crate::driver::get();
        Ok(Runtime { handle, workers })
    }
}

fn worker(handle: Handle) {
    let _guard = handle.enter();
    loop {
        let task = {
            let mut q = lock(&handle.shared.queue);
            loop {
                if q.shutdown {
                    return;
                }
                if let Some(task) = q.tasks.pop_front() {
                    // More waiting: pass the signal on so another worker takes them.
                    if !q.tasks.is_empty() {
                        handle.shared.signal(q);
                    }
                    break task;
                }
                q = handle.shared.sleep(q);
            }
        };
        task.run();
    }
}

/// A running runtime. Dropping it stops the workers and drops every task that has not finished.
pub struct Runtime {
    handle: Handle,
    workers: Vec<thread::JoinHandle<()>>,
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime").field("multi_thread", &self.handle.shared.multi).finish()
    }
}

impl Runtime {
    pub fn new() -> io::Result<Runtime> {
        Builder::new_multi_thread().enable_all().build()
    }

    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        self.handle.block_on(future)
    }

    pub fn spawn<F>(&self, future: F) -> crate::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.handle.spawn(future)
    }

    pub fn spawn_blocking<F, R>(&self, f: F) -> crate::task::JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        self.handle.spawn_blocking(f)
    }

    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    pub fn enter(&self) -> EnterGuard<'_> {
        self.handle.enter()
    }

    pub fn shutdown_timeout(self, _timeout: Duration) {
        drop(self)
    }

    pub fn shutdown_background(self) {
        drop(self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.handle.shared.shutdown();
        let me = thread::current().id();
        for worker in self.workers.drain(..) {
            if worker.thread().id() != me {
                let _ = worker.join();
            }
        }
    }
}

/// A cheap reference to a runtime, usable from any thread.
#[derive(Clone)]
pub struct Handle {
    pub(crate) shared: Arc<Shared>,
}

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Handle")
    }
}

/// The error `Handle::try_current` returns outside a runtime.
#[derive(Debug)]
pub struct TryCurrentError(());

impl fmt::Display for TryCurrentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("there is no reactor running, must be called from the context of a Tokio 1.x runtime")
    }
}

impl std::error::Error for TryCurrentError {}

/// Restores the previous runtime context when dropped.
pub struct EnterGuard<'a> {
    previous: Option<Handle>,
    _marker: std::marker::PhantomData<&'a Handle>,
}

impl Drop for EnterGuard<'_> {
    fn drop(&mut self) {
        let previous = self.previous.take();
        CURRENT.with(|c| *c.borrow_mut() = previous);
    }
}

/// What a runtime is built as, as `Handle::runtime_flavor` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RuntimeFlavor {
    CurrentThread,
    MultiThread,
}

impl Handle {
    pub fn current() -> Handle {
        match Handle::try_current() {
            Ok(h) => h,
            Err(e) => panic!("{e}"),
        }
    }

    pub fn try_current() -> Result<Handle, TryCurrentError> {
        CURRENT.with(|c| c.borrow().clone()).ok_or(TryCurrentError(()))
    }

    pub fn runtime_flavor(&self) -> RuntimeFlavor {
        if self.shared.multi { RuntimeFlavor::MultiThread } else { RuntimeFlavor::CurrentThread }
    }

    pub fn enter(&self) -> EnterGuard<'_> {
        let previous = CURRENT.with(|c| c.borrow_mut().replace(self.clone()));
        EnterGuard { previous, _marker: std::marker::PhantomData }
    }

    pub fn spawn<F>(&self, future: F) -> crate::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        Task::spawn(&self.shared, future)
    }

    pub fn spawn_blocking<F, R>(&self, f: F) -> crate::task::JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        let handle = self.clone();
        crate::task::blocking_with(move || {
            let _guard = handle.enter();
            f()
        })
    }

    /// Runs a future to completion on this thread. On a current-thread runtime the same loop also runs the queued
    /// tasks, since no worker thread exists to run them.
    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        let _guard = self.enter();
        if self.shared.multi { park_on(future) } else { self.drive(future) }
    }

    fn drive<F: Future>(&self, future: F) -> F::Output {
        struct MainWaker(Arc<Shared>);
        impl Wake for MainWaker {
            fn wake(self: Arc<Self>) {
                self.wake_by_ref()
            }
            fn wake_by_ref(self: &Arc<Self>) {
                lock(&self.0.queue).main_woken = true;
                self.0.cv.notify_all();
            }
        }
        let waker = Waker::from(Arc::new(MainWaker(self.shared.clone())));
        let mut cx = Context::from_waker(&waker);
        let mut future = pin!(future);
        let mut poll_main = true;
        loop {
            if poll_main && let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
                return v;
            }
            // Run a batch of tasks, then look at the main future again so neither starves the other.
            let mut ran = 0;
            let mut q = lock(&self.shared.queue);
            loop {
                if q.main_woken {
                    q.main_woken = false;
                    poll_main = true;
                    break;
                }
                if ran < 61
                    && let Some(task) = q.tasks.pop_front()
                {
                    drop(q);
                    task.run();
                    ran += 1;
                    q = lock(&self.shared.queue);
                    continue;
                }
                if ran > 0 {
                    poll_main = false;
                    break;
                }
                q = self.shared.sleep(q);
            }
        }
    }
}

struct ThreadWaker {
    thread: thread::Thread,
    woken: AtomicBool,
}

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::Release);
        self.thread.unpark();
    }
}

/// Polls a future on this thread, parking between wake-ups.
pub(crate) fn park_on<F: Future>(future: F) -> F::Output {
    let state = Arc::new(ThreadWaker { thread: thread::current(), woken: AtomicBool::new(false) });
    let waker = Waker::from(state.clone());
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        while !state.woken.swap(false, Ordering::Acquire) {
            thread::park();
        }
    }
}
