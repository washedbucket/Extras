//! The blocking pool: threads for `spawn_blocking`, file system calls and other work that would stall a worker.
//! Threads start on demand, are reused, and leave after ten idle seconds.

use crate::driver::lock;
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

type Job = Box<dyn FnOnce() + Send>;

struct Pool {
    state: Mutex<State>,
    cv: Condvar,
}

struct State {
    jobs: VecDeque<Job>,
    idle: usize,
    notified: usize,
    threads: usize,
}

const MAX_THREADS: usize = 512;
const KEEP_ALIVE: Duration = Duration::from_secs(10);

static POOL: Pool =
    Pool { state: Mutex::new(State { jobs: VecDeque::new(), idle: 0, notified: 0, threads: 0 }), cv: Condvar::new() };

pub(crate) fn spawn_blocking_job(job: Job) {
    let mut st = lock(&POOL.state);
    st.jobs.push_back(job);
    if st.idle > st.notified {
        st.notified += 1;
        drop(st);
        POOL.cv.notify_one();
    } else if st.threads < MAX_THREADS {
        st.threads += 1;
        drop(st);
        let started = std::thread::Builder::new().name("tokio-blocking".into()).spawn(run);
        if started.is_err() {
            lock(&POOL.state).threads -= 1;
        }
    }
}

fn run() {
    let mut st = lock(&POOL.state);
    loop {
        if let Some(job) = st.jobs.pop_front() {
            drop(st);
            // A panicking job is caught by its own wrapper; this guard only keeps the thread count right.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            st = lock(&POOL.state);
            continue;
        }
        st.idle += 1;
        let (next, wait) = POOL.cv.wait_timeout(st, KEEP_ALIVE).unwrap_or_else(|e| e.into_inner());
        st = next;
        st.idle -= 1;
        if st.notified > 0 {
            st.notified -= 1;
            continue;
        }
        if wait.timed_out() && st.jobs.is_empty() {
            st.threads -= 1;
            return;
        }
    }
}
