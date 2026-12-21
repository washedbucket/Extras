//! Data parallelism on `std::thread::scope`. Items are gathered into a vector first and every adapter that takes a
//! closure (`map`, `for_each`, `filter`, `flat_map`) runs it over that vector on worker threads, in order.
//! Current limit: adapters are eager, so a chain materializes each stage and work is shared by one atomic counter instead
//! of work stealing; move to splitting with stealing if profiling shows imbalance on very uneven items.
#![allow(clippy::type_complexity)]

use std::any::Any;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

pub mod prelude {
    pub use crate::{IntoParallelIterator, ParallelSlice, ParallelSliceMut};
}

type Job = Box<dyn FnOnce() + Send + 'static>;

/// The queue the worker threads of one pool share.
struct Shared {
    queue: Mutex<VecDeque<Job>>,
    wake: Condvar,
    stop: AtomicBool,
    threads: usize,
}

impl Shared {
    fn push(&self, job: Job) {
        self.queue.lock().unwrap().push_back(job);
        self.wake.notify_one();
    }
}

thread_local! {
    /// The pool and index of the worker thread running this code, if it is one.
    static WORKER: RefCell<Option<(Arc<Shared>, usize)>> = const { RefCell::new(None) };
}

fn worker_loop(shared: Arc<Shared>, index: usize) {
    WORKER.with(|w| *w.borrow_mut() = Some((shared.clone(), index)));
    loop {
        let job = {
            let mut q = shared.queue.lock().unwrap();
            loop {
                if let Some(job) = q.pop_front() {
                    break Some(job);
                }
                if shared.stop.load(Ordering::Acquire) {
                    break None;
                }
                q = shared.wake.wait(q).unwrap();
            }
        };
        match job {
            // A panicking job reports through its own channel; the worker itself stays alive.
            Some(job) => {
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
            None => return,
        }
    }
}

fn spawn_pool(
    threads: usize,
    name: Option<Arc<dyn Fn(usize) -> String + Send + Sync>>,
    start: Option<Arc<dyn Fn(usize) + Send + Sync>>,
) -> std::io::Result<Arc<Shared>> {
    let shared = Arc::new(Shared {
        queue: Mutex::new(VecDeque::new()),
        wake: Condvar::new(),
        stop: AtomicBool::new(false),
        threads,
    });
    for index in 0..threads {
        let s = shared.clone();
        let start = start.clone();
        let mut b = std::thread::Builder::new();
        if let Some(name) = &name {
            b = b.name(name(index));
        }
        let spawned = b.spawn(move || {
            if let Some(start) = &start {
                start(index);
            }
            worker_loop(s, index);
        });
        if let Err(e) = spawned {
            shared.stop.store(true, Ordering::Release);
            shared.wake.notify_all();
            return Err(e);
        }
    }
    Ok(shared)
}

fn global() -> &'static Arc<Shared> {
    static GLOBAL: OnceLock<Arc<Shared>> = OnceLock::new();
    GLOBAL.get_or_init(|| {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        // Helpers only; the calling thread works too, so one fewer than the core count.
        spawn_pool(n.saturating_sub(1).max(1), Some(Arc::new(|i| format!("cascade-par-{i}"))), None)
            .expect("spawning worker threads")
    })
}

/// The pool a parallel call should use: the one this thread works for, or the shared default.
fn current() -> Arc<Shared> {
    WORKER.with(|w| w.borrow().as_ref().map(|(s, _)| s.clone())).unwrap_or_else(|| global().clone())
}

/// Number of threads a parallel call can use: the pool's size inside `install`, else the core count.
pub fn current_num_threads() -> usize {
    match WORKER.with(|w| w.borrow().as_ref().map(|(s, _)| s.threads)) {
        Some(n) => n,
        None => std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
    }
}

/// Index of the calling thread within its pool, `None` outside a pool worker.
pub fn current_thread_index() -> Option<usize> {
    WORKER.with(|w| w.borrow().as_ref().map(|(_, i)| *i))
}

#[derive(Debug)]
pub struct ThreadPoolBuildError(String);

impl std::fmt::Display for ThreadPoolBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "could not build the thread pool: {}", self.0)
    }
}
impl std::error::Error for ThreadPoolBuildError {}

#[derive(Default)]
pub struct ThreadPoolBuilder {
    threads: usize,
    name: Option<Arc<dyn Fn(usize) -> String + Send + Sync>>,
    start: Option<Arc<dyn Fn(usize) + Send + Sync>>,
}

impl ThreadPoolBuilder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn num_threads(mut self, n: usize) -> Self {
        self.threads = n;
        self
    }
    pub fn thread_name(mut self, f: impl Fn(usize) -> String + Send + Sync + 'static) -> Self {
        self.name = Some(Arc::new(f));
        self
    }
    /// Runs on each worker thread before it takes work.
    pub fn start_handler(mut self, f: impl Fn(usize) + Send + Sync + 'static) -> Self {
        self.start = Some(Arc::new(f));
        self
    }
    pub fn build(self) -> Result<ThreadPool, ThreadPoolBuildError> {
        let n = if self.threads == 0 {
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
        } else {
            self.threads
        };
        spawn_pool(n, self.name, self.start)
            .map(|shared| ThreadPool { shared })
            .map_err(|e| ThreadPoolBuildError(e.to_string()))
    }
}

pub struct ThreadPool {
    shared: Arc<Shared>,
}

impl ThreadPool {
    pub fn current_num_threads(&self) -> usize {
        self.shared.threads
    }

    /// Run `f` on one of this pool's workers and wait for it; parallel calls inside `f` use this pool.
    pub fn install<R: Send>(&self, f: impl FnOnce() -> R + Send) -> R {
        if WORKER.with(|w| w.borrow().as_ref().is_some_and(|(s, _)| Arc::ptr_eq(s, &self.shared))) {
            return f();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let job: Box<dyn FnOnce() + Send + '_> = Box::new(move || {
            let _ = tx.send(catch_unwind(AssertUnwindSafe(f)));
        });
        // SAFETY: this call blocks on `rx` until the job has sent its result, so nothing `f` borrows is used after
        // the call returns, which makes erasing the lifetime sound.
        let job: Job = unsafe { std::mem::transmute(job) };
        self.shared.push(job);
        match rx.recv().expect("the pool worker ended without a result") {
            Ok(r) => r,
            Err(e) => resume_unwind(e),
        }
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake.notify_all();
    }
}

struct WorkPtr(*const (dyn Fn() + Sync));
/// SAFETY: the pointee is `Sync` and `parallel_do` keeps it alive until every started helper has finished.
unsafe impl Send for WorkPtr {}

struct HelperState {
    /// (closed, active helpers, first panic)
    m: Mutex<(bool, usize, Option<Box<dyn Any + Send>>)>,
    done: Condvar,
}

/// Run `work` on the calling thread and on up to `helpers` pool workers at once, returning when all are done.
fn parallel_do(pool: &Arc<Shared>, helpers: usize, work: &(dyn Fn() + Sync)) {
    let state = Arc::new(HelperState { m: Mutex::new((false, 0, None)), done: Condvar::new() });
    // SAFETY: a helper only dereferences the pointer after registering as active while `closed` is false, and this
    // function sets `closed` and waits for `active == 0` before returning, so the borrow outlives every use.
    let ptr = unsafe { std::mem::transmute::<&(dyn Fn() + Sync), &'static (dyn Fn() + Sync)>(work) }
        as *const (dyn Fn() + Sync);
    for _ in 0..helpers {
        let st = state.clone();
        let p = WorkPtr(ptr);
        pool.push(Box::new(move || {
            {
                let mut g = st.m.lock().unwrap();
                if g.0 {
                    return;
                }
                g.1 += 1;
            }
            let p = p;
            let r = catch_unwind(AssertUnwindSafe(|| unsafe { (*p.0)() }));
            let mut g = st.m.lock().unwrap();
            g.1 -= 1;
            if let Err(e) = r {
                g.2.get_or_insert(e);
            }
            drop(g);
            st.done.notify_all();
        }));
    }
    let mine = catch_unwind(AssertUnwindSafe(work));
    let mut g = state.m.lock().unwrap();
    g.0 = true;
    while g.1 > 0 {
        g = state.done.wait(g).unwrap();
    }
    let theirs = g.2.take();
    drop(g);
    if let Err(e) = mine {
        resume_unwind(e);
    }
    if let Some(e) = theirs {
        resume_unwind(e);
    }
}

/// Run `f` over every item on the current pool's threads (`init` once per participating thread); results come back
/// in input order.
fn run_with<T: Send, R: Send, S>(
    items: Vec<T>,
    init: impl Fn() -> S + Sync,
    f: impl Fn(&mut S, T) -> R + Sync,
) -> Vec<R> {
    let n = items.len();
    let pool = current();
    let threads = (pool.threads + 1).min(n);
    if threads <= 1 {
        let mut s = init();
        return items.into_iter().map(|t| f(&mut s, t)).collect();
    }
    let slots: Vec<Mutex<Option<T>>> = items.into_iter().map(|t| Mutex::new(Some(t))).collect();
    let out: Vec<Mutex<Option<R>>> = (0..n).map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    // Claim work in batches so tiny items do not pay a shared-counter hit each.
    let grain = (n / (threads * 8)).max(1);
    let work = || {
        let mut s = init();
        loop {
            let start = next.fetch_add(grain, Ordering::Relaxed);
            if start >= n {
                break;
            }
            for i in start..(start + grain).min(n) {
                let item = slots[i].lock().unwrap().take().expect("item taken once");
                *out[i].lock().unwrap() = Some(f(&mut s, item));
            }
        }
    };
    parallel_do(&pool, threads - 1, &work);
    out.into_iter().map(|m| m.into_inner().unwrap().expect("every item ran")).collect()
}

fn run<T: Send, R: Send>(items: Vec<T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    run_with(items, || (), |_, t| f(t))
}

pub trait Producer: Send + Sized {
    type Item: Send;
    type Seq: Iterator<Item = Self::Item>;
    fn size(&self) -> usize;
    fn split(self, at: usize) -> (Self, Self);
    fn seq(self) -> Self::Seq;
}

impl<T: Send> Producer for Vec<T> {
    type Item = T;
    type Seq = std::vec::IntoIter<T>;
    fn size(&self) -> usize {
        self.len()
    }
    fn split(mut self, at: usize) -> (Self, Self) {
        let tail = self.split_off(at);
        (self, tail)
    }
    fn seq(self) -> Self::Seq {
        self.into_iter()
    }
}

macro_rules! slice_producer {
    ($name:ident, $slice:ty, $item:ty, $seq:ty, $split:ident, $iter:ident, $bound:ident) => {
        pub struct $name<'a, T>($slice);
        impl<'a, T: $bound> Producer for $name<'a, T> {
            type Item = $item;
            type Seq = $seq;
            fn size(&self) -> usize {
                self.0.len()
            }
            fn split(self, at: usize) -> (Self, Self) {
                let (a, b) = self.0.$split(at);
                ($name(a), $name(b))
            }
            fn seq(self) -> Self::Seq {
                self.0.$iter()
            }
        }
    };
}
slice_producer!(Items, &'a [T], &'a T, std::slice::Iter<'a, T>, split_at, iter, Sync);
slice_producer!(ItemsMut, &'a mut [T], &'a mut T, std::slice::IterMut<'a, T>, split_at_mut, iter_mut, Send);

pub struct Chunks<'a, T>(&'a [T], usize);
impl<'a, T: Sync> Producer for Chunks<'a, T> {
    type Item = &'a [T];
    type Seq = std::slice::Chunks<'a, T>;
    fn size(&self) -> usize {
        self.0.len().div_ceil(self.1)
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, b) = self.0.split_at((at * self.1).min(self.0.len()));
        (Chunks(a, self.1), Chunks(b, self.1))
    }
    fn seq(self) -> Self::Seq {
        self.0.chunks(self.1)
    }
}

pub struct ChunksMut<'a, T>(&'a mut [T], usize);
impl<'a, T: Send> Producer for ChunksMut<'a, T> {
    type Item = &'a mut [T];
    type Seq = std::slice::ChunksMut<'a, T>;
    fn size(&self) -> usize {
        self.0.len().div_ceil(self.1)
    }
    fn split(self, at: usize) -> (Self, Self) {
        let middle = (at * self.1).min(self.0.len());
        let (a, b) = self.0.split_at_mut(middle);
        (ChunksMut(a, self.1), ChunksMut(b, self.1))
    }
    fn seq(self) -> Self::Seq {
        self.0.chunks_mut(self.1)
    }
}

pub struct Map<P, F>(P, Arc<F>);
pub struct MapSeq<S, F>(S, Arc<F>);
impl<S: Iterator, R, F: Fn(S::Item) -> R> Iterator for MapSeq<S, F> {
    type Item = R;
    fn next(&mut self) -> Option<R> {
        self.0.next().map(&*self.1)
    }
    fn fold<B, G: FnMut(B, R) -> B>(self, init: B, mut g: G) -> B {
        let f = self.1;
        self.0.fold(init, move |acc, x| g(acc, f(x)))
    }
}
impl<P: Producer, R: Send, F: Fn(P::Item) -> R + Send + Sync> Producer for Map<P, F> {
    type Item = R;
    type Seq = MapSeq<P::Seq, F>;
    fn size(&self) -> usize {
        self.0.size()
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, b) = self.0.split(at);
        (Map(a, self.1.clone()), Map(b, self.1))
    }
    fn seq(self) -> Self::Seq {
        MapSeq(self.0.seq(), self.1)
    }
}

pub struct FilterMap<P, F>(P, Arc<F>);
pub struct FilterMapSeq<S, F>(S, Arc<F>);
impl<S: Iterator, R, F: Fn(S::Item) -> Option<R>> Iterator for FilterMapSeq<S, F> {
    type Item = R;
    fn next(&mut self) -> Option<R> {
        let f = &*self.1;
        self.0.by_ref().find_map(f)
    }
}
impl<P: Producer, R: Send, F: Fn(P::Item) -> Option<R> + Send + Sync> Producer for FilterMap<P, F> {
    type Item = R;
    type Seq = FilterMapSeq<P::Seq, F>;
    fn size(&self) -> usize {
        self.0.size()
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, b) = self.0.split(at);
        (FilterMap(a, self.1.clone()), FilterMap(b, self.1))
    }
    fn seq(self) -> Self::Seq {
        FilterMapSeq(self.0.seq(), self.1)
    }
}

pub struct Filter<P, F>(P, Arc<F>);
pub struct FilterSeq<S, F>(S, Arc<F>);
impl<S: Iterator, F: Fn(&S::Item) -> bool> Iterator for FilterSeq<S, F> {
    type Item = S::Item;
    fn next(&mut self) -> Option<S::Item> {
        let f = &*self.1;
        self.0.by_ref().find(|x| f(x))
    }
}
impl<P: Producer, F: Fn(&P::Item) -> bool + Send + Sync> Producer for Filter<P, F> {
    type Item = P::Item;
    type Seq = FilterSeq<P::Seq, F>;
    fn size(&self) -> usize {
        self.0.size()
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, b) = self.0.split(at);
        (Filter(a, self.1.clone()), Filter(b, self.1))
    }
    fn seq(self) -> Self::Seq {
        FilterSeq(self.0.seq(), self.1)
    }
}

pub struct FlatMap<P, F>(P, Arc<F>);
pub struct FlatMapSeq<S, F, U: IntoIterator> {
    outer: S,
    f: Arc<F>,
    inner: Option<U::IntoIter>,
}
impl<S: Iterator, U: IntoIterator, F: Fn(S::Item) -> U> Iterator for FlatMapSeq<S, F, U> {
    type Item = U::Item;
    fn next(&mut self) -> Option<U::Item> {
        loop {
            if let Some(x) = self.inner.as_mut().and_then(Iterator::next) {
                return Some(x);
            }
            self.inner = Some((self.f)(self.outer.next()?).into_iter());
        }
    }
}
impl<P: Producer, U: IntoIterator, F: Fn(P::Item) -> U + Send + Sync> Producer for FlatMap<P, F>
where
    U::Item: Send,
{
    type Item = U::Item;
    type Seq = FlatMapSeq<P::Seq, F, U>;
    fn size(&self) -> usize {
        self.0.size()
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, b) = self.0.split(at);
        (FlatMap(a, self.1.clone()), FlatMap(b, self.1))
    }
    fn seq(self) -> Self::Seq {
        FlatMapSeq { outer: self.0.seq(), f: self.1, inner: None }
    }
}

pub struct Enumerate<P>(P, usize);
impl<P: Producer> Producer for Enumerate<P> {
    type Item = (usize, P::Item);
    type Seq = std::iter::Zip<std::ops::RangeFrom<usize>, P::Seq>;
    fn size(&self) -> usize {
        self.0.size()
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, b) = self.0.split(at);
        (Enumerate(a, self.1), Enumerate(b, self.1 + at))
    }
    fn seq(self) -> Self::Seq {
        (self.1..).zip(self.0.seq())
    }
}

pub struct Zip<A, B>(A, B);
impl<A: Producer, B: Producer> Producer for Zip<A, B> {
    type Item = (A::Item, B::Item);
    type Seq = std::iter::Zip<A::Seq, B::Seq>;
    fn size(&self) -> usize {
        self.0.size().min(self.1.size())
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, c) = self.0.split(at);
        let (b, d) = self.1.split(at);
        (Zip(a, b), Zip(c, d))
    }
    fn seq(self) -> Self::Seq {
        self.0.seq().zip(self.1.seq())
    }
}

/// A parallel iterator: adapters are lazy, a terminal splits the source into pieces and runs each on one thread.
pub struct Par<P> {
    source: P,
    least: usize,
}

fn par<P: Producer>(source: P) -> Par<P> {
    Par { source, least: 1 }
}

impl<P: Producer> Par<P> {
    fn wrap<Q: Producer>(self, make: impl FnOnce(P) -> Q) -> Par<Q> {
        Par { source: make(self.source), least: self.least }
    }

    fn drive<R: Send>(self, f: impl Fn(P::Seq) -> R + Sync) -> Vec<R> {
        let mut rest = self.source;
        let mut left = rest.size();
        let threads = current().threads + 1;
        let mut count = (threads * 4).min(left / self.least).max(1);
        let mut pieces = Vec::with_capacity(count);
        while count > 1 {
            let take = left / count;
            let (head, tail) = rest.split(take);
            pieces.push(head);
            rest = tail;
            left -= take;
            count -= 1;
        }
        pieces.push(rest);
        run(pieces, |p| f(p.seq()))
    }

    pub fn map<R: Send, F: Fn(P::Item) -> R + Send + Sync>(self, f: F) -> Par<Map<P, F>> {
        self.wrap(|p| Map(p, Arc::new(f)))
    }

    pub fn filter<F: Fn(&P::Item) -> bool + Send + Sync>(self, f: F) -> Par<Filter<P, F>> {
        self.wrap(|p| Filter(p, Arc::new(f)))
    }

    pub fn filter_map<R: Send, F: Fn(P::Item) -> Option<R> + Send + Sync>(self, f: F) -> Par<FilterMap<P, F>> {
        self.wrap(|p| FilterMap(p, Arc::new(f)))
    }

    pub fn flat_map<U: IntoIterator, F: Fn(P::Item) -> U + Send + Sync>(self, f: F) -> Par<FlatMap<P, F>>
    where
        U::Item: Send,
    {
        self.wrap(|p| FlatMap(p, Arc::new(f)))
    }

    pub fn flat_map_iter<U: IntoIterator, F: Fn(P::Item) -> U + Send + Sync>(self, f: F) -> Par<FlatMap<P, F>>
    where
        U::Item: Send,
    {
        self.flat_map(f)
    }

    pub fn enumerate(self) -> Par<Enumerate<P>> {
        self.wrap(|p| Enumerate(p, 0))
    }

    pub fn zip<U: IntoParallelIterator>(self, other: U) -> Par<Zip<P, U::Source>> {
        let other = other.into_par_iter().source;
        self.wrap(|p| Zip(p, other))
    }

    pub fn for_each(self, f: impl Fn(P::Item) + Sync) {
        self.drive(|s| s.for_each(&f));
    }

    pub fn for_each_init<S>(self, init: impl Fn() -> S + Sync, f: impl Fn(&mut S, P::Item) + Sync) {
        self.drive(|s| {
            let mut state = init();
            s.for_each(|t| f(&mut state, t));
        });
    }

    pub fn try_for_each_init<S, E: Send>(
        self,
        init: impl Fn() -> S + Sync,
        f: impl Fn(&mut S, P::Item) -> Result<(), E> + Sync,
    ) -> Result<(), E> {
        self.drive(|mut s| {
            let mut state = init();
            s.try_for_each(|t| f(&mut state, t))
        })
        .into_iter()
        .collect()
    }

    pub fn try_for_each<E: Send>(self, f: impl Fn(P::Item) -> Result<(), E> + Sync) -> Result<(), E> {
        self.drive(|mut s| s.try_for_each(&f)).into_iter().collect()
    }

    pub fn with_min_len(mut self, least: usize) -> Self {
        self.least = least.max(1);
        self
    }

    pub fn with_max_len(self, _max: usize) -> Self {
        self
    }

    pub fn sum<S: std::iter::Sum<P::Item> + std::iter::Sum<S> + Send>(self) -> S {
        self.drive(|s| s.sum::<S>()).into_iter().sum()
    }

    pub fn collect<C: FromIterator<P::Item>>(self) -> C {
        self.drive(|s| s.collect::<Vec<_>>()).into_iter().flatten().collect()
    }

    pub fn count(self) -> usize {
        self.drive(Iterator::count).into_iter().sum()
    }

    pub fn unzip<A: Send, B: Send, FA: Default + Extend<A>, FB: Default + Extend<B>>(self) -> (FA, FB)
    where
        P::Item: Into<(A, B)>,
    {
        let (mut a, mut b) = (FA::default(), FB::default());
        for t in self.drive(|s| s.collect::<Vec<_>>()).into_iter().flatten() {
            let (x, y) = t.into();
            a.extend(Some(x));
            b.extend(Some(y));
        }
        (a, b)
    }

    pub fn reduce(
        self,
        identity: impl Fn() -> P::Item + Sync,
        op: impl Fn(P::Item, P::Item) -> P::Item + Sync,
    ) -> P::Item {
        self.drive(|s| s.fold(identity(), &op)).into_iter().fold(identity(), &op)
    }

    pub fn max(self) -> Option<P::Item>
    where
        P::Item: Ord,
    {
        self.drive(Iterator::max).into_iter().flatten().max()
    }

    pub fn min(self) -> Option<P::Item>
    where
        P::Item: Ord,
    {
        self.drive(Iterator::min).into_iter().flatten().min()
    }

    pub fn any(self, f: impl Fn(P::Item) -> bool + Sync) -> bool {
        self.drive(|mut s| s.any(&f)).into_iter().any(|b| b)
    }

    pub fn all(self, f: impl Fn(P::Item) -> bool + Sync) -> bool {
        self.drive(|mut s| s.all(&f)).into_iter().all(|b| b)
    }
}

/// Anything iterable whose items can cross threads, or another `Par`.
pub trait IntoParallelIterator {
    type Item: Send;
    type Source: Producer<Item = Self::Item>;
    fn into_par_iter(self) -> Par<Self::Source>;
}

impl<I: IntoIterator> IntoParallelIterator for I
where
    I::Item: Send,
{
    type Item = I::Item;
    type Source = Vec<I::Item>;
    fn into_par_iter(self) -> Par<Vec<I::Item>> {
        par(self.into_iter().collect())
    }
}

impl<P: Producer> IntoParallelIterator for Par<P> {
    type Item = P::Item;
    type Source = P;
    fn into_par_iter(self) -> Par<P> {
        self
    }
}

pub trait ParallelSlice<T: Sync> {
    fn as_par_slice(&self) -> &[T];
    fn par_iter(&self) -> Par<Items<'_, T>> {
        par(Items(self.as_par_slice()))
    }
    fn par_chunks(&self, size: usize) -> Par<Chunks<'_, T>> {
        assert!(size > 0, "chunk size must not be zero");
        par(Chunks(self.as_par_slice(), size))
    }
    fn par_windows(&self, size: usize) -> Par<Vec<&[T]>> {
        par(self.as_par_slice().windows(size).collect())
    }
}

impl<T: Sync> ParallelSlice<T> for [T] {
    fn as_par_slice(&self) -> &[T] {
        self
    }
}

pub trait ParallelSliceMut<T: Send> {
    fn as_par_slice_mut(&mut self) -> &mut [T];
    fn par_iter_mut(&mut self) -> Par<ItemsMut<'_, T>> {
        par(ItemsMut(self.as_par_slice_mut()))
    }
    fn par_chunks_mut(&mut self, size: usize) -> Par<ChunksMut<'_, T>> {
        assert!(size > 0, "chunk size must not be zero");
        par(ChunksMut(self.as_par_slice_mut(), size))
    }
}

impl<T: Send> ParallelSliceMut<T> for [T] {
    fn as_par_slice_mut(&mut self) -> &mut [T] {
        self
    }
}
