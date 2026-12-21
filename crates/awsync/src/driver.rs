//! The driver: one background thread per process that waits on the poller and on the earliest timer, then wakes the
//! tasks whose socket turned ready or whose deadline passed. Every runtime shares it, so `enable_all` is a no-op.

use crate::sys::{self, Event, Interest, Poller, Raw};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::io;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

pub(crate) struct Driver {
    poller: Poller,
    ios: Mutex<HashMap<u64, Arc<ScheduledIo>>>,
    timers: Mutex<Timers>,
    next_token: AtomicU64,
}

#[derive(Default)]
struct Timers {
    heap: BinaryHeap<Reverse<(Instant, u64)>>,
    wakers: HashMap<u64, Waker>,
    next_id: u64,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn get() -> &'static Driver {
    static DRIVER: OnceLock<&'static Driver> = OnceLock::new();
    DRIVER.get_or_init(|| {
        let poller = Poller::new().expect("the I/O poller could not start");
        let driver: &'static Driver = Box::leak(Box::new(Driver {
            poller,
            ios: Mutex::new(HashMap::new()),
            timers: Mutex::new(Timers::default()),
            next_token: AtomicU64::new(1),
        }));
        std::thread::Builder::new()
            .name("tokio-driver".into())
            .spawn(move || driver.run())
            .expect("the I/O driver thread could not start");
        driver
    })
}

impl Driver {
    fn run(&self) {
        let mut events: Vec<Event> = Vec::with_capacity(256);
        loop {
            let timeout = {
                let timers = lock(&self.timers);
                timers.heap.peek().map(|Reverse((at, _))| at.saturating_duration_since(Instant::now()))
            };
            let interest = || self.interest();
            if self.poller.wait(&mut events, timeout, &interest).is_err() {
                std::thread::sleep(Duration::from_millis(1));
            }
            for event in &events {
                let io = lock(&self.ios).get(&event.token).cloned();
                if let Some(io) = io {
                    io.ready(event.readable, event.writable);
                }
            }
            self.fire_timers();
        }
    }

    fn interest(&self) -> Vec<Interest> {
        let ios = lock(&self.ios);
        let mut wanted = Vec::new();
        for io in ios.values() {
            let w = lock(&io.wakers);
            if w.0.is_some() || w.1.is_some() {
                wanted.push(Interest { token: io.token, raw: io.raw, read: w.0.is_some(), write: w.1.is_some() });
            }
        }
        wanted
    }

    fn fire_timers(&self) {
        let now = Instant::now();
        let mut due = Vec::new();
        {
            let mut timers = lock(&self.timers);
            while let Some(Reverse((at, id))) = timers.heap.peek().copied() {
                if at > now {
                    break;
                }
                timers.heap.pop();
                if let Some(waker) = timers.wakers.remove(&id) {
                    due.push(waker);
                }
            }
        }
        for waker in due {
            waker.wake();
        }
    }

    /// Registers a timer, or refreshes its waker when `id` is still pending. Returns the timer's id.
    pub(crate) fn timer(&self, id: Option<u64>, deadline: Instant, waker: &Waker) -> u64 {
        let mut timers = lock(&self.timers);
        if let Some(id) = id
            && let Some(w) = timers.wakers.get_mut(&id)
        {
            if !w.will_wake(waker) {
                *w = waker.clone();
            }
            return id;
        }
        timers.next_id += 1;
        let id = timers.next_id;
        let earliest = timers.heap.peek().is_none_or(|Reverse((at, _))| deadline < *at);
        timers.heap.push(Reverse((deadline, id)));
        timers.wakers.insert(id, waker.clone());
        drop(timers);
        if earliest {
            self.poller.wake();
        }
        id
    }

    pub(crate) fn cancel_timer(&self, id: u64) {
        lock(&self.timers).wakers.remove(&id);
    }

    pub(crate) fn register(&self, raw: Raw) -> io::Result<Arc<ScheduledIo>> {
        let token = self.next_token.fetch_add(1, Ordering::Relaxed);
        let io = Arc::new(ScheduledIo {
            token,
            raw,
            seq: [AtomicUsize::new(0), AtomicUsize::new(0)],
            wakers: Mutex::new((None, None)),
        });
        lock(&self.ios).insert(token, io.clone());
        if let Err(e) = self.poller.add(raw, token) {
            lock(&self.ios).remove(&token);
            return Err(e);
        }
        Ok(io)
    }

    pub(crate) fn deregister(&self, io: &ScheduledIo) {
        self.poller.delete(io.raw);
        lock(&self.ios).remove(&io.token);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Direction {
    Read = 0,
    Write = 1,
}

/// Readiness for one registered socket or pipe. Each direction has a counter the driver bumps on every event, so a
/// task that saw WouldBlock can tell whether an event slipped in before it stored its waker.
pub(crate) struct ScheduledIo {
    token: u64,
    raw: Raw,
    seq: [AtomicUsize; 2],
    wakers: Mutex<(Option<Waker>, Option<Waker>)>,
}

impl ScheduledIo {
    fn ready(&self, read: bool, write: bool) {
        if read {
            self.seq[0].fetch_add(1, Ordering::AcqRel);
        }
        if write {
            self.seq[1].fetch_add(1, Ordering::AcqRel);
        }
        let (r, w) = {
            let mut wakers = lock(&self.wakers);
            (if read { wakers.0.take() } else { None }, if write { wakers.1.take() } else { None })
        };
        if let Some(r) = r {
            r.wake();
        }
        if let Some(w) = w {
            w.wake();
        }
    }

    /// Runs `op` until it stops returning WouldBlock, or parks the task until the driver reports readiness.
    pub(crate) fn poll_io<R>(
        &self,
        dir: Direction,
        cx: &mut Context<'_>,
        mut op: impl FnMut() -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        loop {
            let seq = self.seq[dir as usize].load(Ordering::Acquire);
            match op() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let mut wakers = lock(&self.wakers);
                    if self.seq[dir as usize].load(Ordering::Acquire) != seq {
                        continue;
                    }
                    let slot = if dir == Direction::Read { &mut wakers.0 } else { &mut wakers.1 };
                    *slot = Some(cx.waker().clone());
                    drop(wakers);
                    // The Windows poller only watches sockets with a waiting task, so it must rebuild its list.
                    #[cfg(windows)]
                    get().poller.wake();
                    return Poll::Pending;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => return Poll::Ready(other),
            }
        }
    }

    /// The event count of `dir` now; passed as `seen` to `poll_ready` after a state check, so an event that lands
    /// between the check and the wait is not missed.
    pub(crate) fn mark(&self, dir: Direction) -> Option<usize> {
        Some(self.seq[dir as usize].load(Ordering::Acquire))
    }

    /// Waits until the driver reports an event in `dir` after this call started.
    pub(crate) fn poll_ready(&self, dir: Direction, cx: &mut Context<'_>, seen: &mut Option<usize>) -> Poll<()> {
        let now = self.seq[dir as usize].load(Ordering::Acquire);
        match seen {
            Some(s) if *s != now => Poll::Ready(()),
            _ => {
                *seen = Some(now);
                let mut wakers = lock(&self.wakers);
                if self.seq[dir as usize].load(Ordering::Acquire) != now {
                    return Poll::Ready(());
                }
                let slot = if dir == Direction::Read { &mut wakers.0 } else { &mut wakers.1 };
                *slot = Some(cx.waker().clone());
                drop(wakers);
                #[cfg(windows)]
                get().poller.wake();
                Poll::Pending
            }
        }
    }
}

/// A source registered with the driver for as long as it lives; it leaves the poller before the handle closes.
pub(crate) struct PollEvented<T: AsRaw> {
    io: Option<T>,
    pub(crate) sched: Arc<ScheduledIo>,
}

pub(crate) trait AsRaw {
    fn raw(&self) -> Raw;
}

#[cfg(unix)]
impl<T: std::os::fd::AsRawFd> AsRaw for T {
    fn raw(&self) -> Raw {
        self.as_raw_fd()
    }
}

#[cfg(windows)]
impl<T: std::os::windows::io::AsRawSocket> AsRaw for T {
    fn raw(&self) -> Raw {
        self.as_raw_socket()
    }
}

impl<T: AsRaw> PollEvented<T> {
    pub(crate) fn new(io: T) -> io::Result<Self> {
        let sched = get().register(io.raw())?;
        Ok(PollEvented { io: Some(io), sched })
    }

    pub(crate) fn get_ref(&self) -> &T {
        self.io.as_ref().expect("the I/O source is gone")
    }

    pub(crate) fn poll_io<R>(
        &self,
        dir: Direction,
        cx: &mut Context<'_>,
        mut op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        let io = self.get_ref();
        self.sched.poll_io(dir, cx, || op(io))
    }

    pub(crate) async fn io<R>(&self, dir: Direction, mut op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        std::future::poll_fn(|cx| self.poll_io(dir, cx, &mut op)).await
    }

    pub(crate) fn into_inner(mut self) -> T {
        get().deregister(&self.sched);
        self.io.take().expect("the I/O source is gone")
    }
}

impl<T: AsRaw> Drop for PollEvented<T> {
    fn drop(&mut self) {
        if self.io.is_some() {
            get().deregister(&self.sched);
        }
    }
}

#[allow(dead_code)]
fn _assert_send_sync() {
    fn is<T: Send + Sync>() {}
    is::<Driver>();
    let _ = sys::WAKE_TOKEN;
}

impl<T: AsRaw> PollEvented<T>
where
    for<'a> &'a T: io::Read + io::Write,
{
    pub(crate) fn poll_read(&self, cx: &mut Context<'_>, buf: &mut crate::io::ReadBuf<'_>) -> Poll<io::Result<()>> {
        use std::io::Read;
        let dst = buf.initialize_unfilled();
        match self.poll_io(Direction::Read, cx, |mut t| t.read(dst)) {
            Poll::Ready(Ok(n)) => {
                buf.advance(n);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }

    pub(crate) fn poll_write(&self, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        use std::io::Write;
        self.poll_io(Direction::Write, cx, |mut t| t.write(data))
    }

    pub(crate) fn poll_write_vectored(
        &self,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        use std::io::Write;
        self.poll_io(Direction::Write, cx, |mut t| t.write_vectored(bufs))
    }
}
