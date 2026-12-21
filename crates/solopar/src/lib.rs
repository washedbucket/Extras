//! Single-threaded stand-in for `rayon`. The parallel iterator calls (`into_par_iter`, `par_iter_mut`, ...) return
//! the ordinary sequential iterators, and a `ThreadPool` runs whatever is installed on it directly. Programs that
//! only use rayon for speed give the same results, just on one core.
//! Current limit: no threads at all; swap in real worker threads (std::thread::scope) if encoding speed matters.
//! The parallel-iterator traits, implemented on top of `std` iterators.

pub mod iter {
    /// `into_par_iter()` for anything that can be iterated.
    pub trait IntoParallelIterator: IntoIterator + Sized {
        fn into_par_iter(self) -> Self::IntoIter {
            self.into_iter()
        }
    }
    impl<I: IntoIterator> IntoParallelIterator for I {}

    /// `par_iter()` for shared slices and vectors.
    pub trait IntoParallelRefIterator<'a> {
        type Iter: Iterator;
        fn par_iter(&'a self) -> Self::Iter;
    }
    impl<'a, T: 'a> IntoParallelRefIterator<'a> for [T] {
        type Iter = std::slice::Iter<'a, T>;
        fn par_iter(&'a self) -> Self::Iter {
            self.iter()
        }
    }
    impl<'a, T: 'a> IntoParallelRefIterator<'a> for Vec<T> {
        type Iter = std::slice::Iter<'a, T>;
        fn par_iter(&'a self) -> Self::Iter {
            self.iter()
        }
    }

    /// `par_iter_mut()` for mutable slices and vectors.
    pub trait IntoParallelRefMutIterator<'a> {
        type Iter: Iterator;
        fn par_iter_mut(&'a mut self) -> Self::Iter;
    }
    impl<'a, T: 'a> IntoParallelRefMutIterator<'a> for [T] {
        type Iter = std::slice::IterMut<'a, T>;
        fn par_iter_mut(&'a mut self) -> Self::Iter {
            self.iter_mut()
        }
    }
    impl<'a, T: 'a> IntoParallelRefMutIterator<'a> for Vec<T> {
        type Iter = std::slice::IterMut<'a, T>;
        fn par_iter_mut(&'a mut self) -> Self::Iter {
            self.iter_mut()
        }
    }

    /// Marker so `use rayon::iter::ParallelIterator` compiles; every `Iterator` already has the methods.
    pub trait ParallelIterator: Iterator {}
    impl<I: Iterator> ParallelIterator for I {}

    /// Marker for `IndexedParallelIterator` imports.
    pub trait IndexedParallelIterator: Iterator {}
    impl<I: Iterator> IndexedParallelIterator for I {}
}

pub mod prelude {
    pub use crate::iter::*;
}

/// Number of threads the "pool" uses: always one.
pub fn current_num_threads() -> usize {
    1
}

/// Runs both closures, one after the other.
pub fn join<A, B, RA, RB>(a: A, b: B) -> (RA, RB)
where
    A: FnOnce() -> RA,
    B: FnOnce() -> RB,
{
    (a(), b())
}

/// Runs `f` at once; spawned work inside it runs when it is spawned.
pub fn scope<'scope, F, R>(f: F) -> R
where
    F: FnOnce(&Scope<'scope>) -> R,
{
    f(&Scope { _p: std::marker::PhantomData })
}

/// Handle given to [`scope`] closures.
pub struct Scope<'scope> {
    _p: std::marker::PhantomData<&'scope ()>,
}

impl<'scope> Scope<'scope> {
    /// Runs the closure now.
    pub fn spawn<F: FnOnce(&Scope<'scope>)>(&self, f: F) {
        f(self)
    }
}

/// Error from building a pool; never produced here.
#[derive(Debug)]
pub struct ThreadPoolBuildError;

impl std::fmt::Display for ThreadPoolBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("thread pool could not be built")
    }
}

impl std::error::Error for ThreadPoolBuildError {}

/// Builder for [`ThreadPool`]; the thread count is accepted and ignored.
#[derive(Default)]
pub struct ThreadPoolBuilder {
    threads: usize,
}

impl ThreadPoolBuilder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn num_threads(mut self, n: usize) -> Self {
        self.threads = n;
        self
    }
    pub fn build(self) -> Result<ThreadPool, ThreadPoolBuildError> {
        Ok(ThreadPool { threads: self.threads })
    }
}

/// A "pool" that runs everything on the calling thread.
#[derive(Debug)]
pub struct ThreadPool {
    threads: usize,
}

impl ThreadPool {
    pub fn install<OP, R>(&self, op: OP) -> R
    where
        OP: FnOnce() -> R,
    {
        op()
    }
    pub fn current_num_threads(&self) -> usize {
        self.threads.max(1)
    }
}
