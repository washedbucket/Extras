//! The operating system layer: one readiness poller per platform (epoll, kqueue, WSAPoll) plus the few socket calls
//! the standard library does not offer (a connect that does not block, bind before connect, listen with a backlog).

#[cfg(any(target_os = "linux", target_os = "android"))]
mod epoll;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) use epoll::Poller;

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
mod kqueue;
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
))]
pub(crate) use kqueue::Poller;

#[cfg(windows)]
mod wsapoll;
#[cfg(windows)]
pub(crate) use wsapoll::Poller;

pub(crate) mod net;

/// The handle the poller watches: a file descriptor on Unix, a SOCKET on Windows.
#[cfg(unix)]
pub(crate) type Raw = std::os::fd::RawFd;
#[cfg(windows)]
pub(crate) type Raw = std::os::windows::io::RawSocket;

/// One readiness report from the poller.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Event {
    pub token: u64,
    pub readable: bool,
    pub writable: bool,
}

/// What a registered source is waiting for right now. Only the Windows poller, which is level-triggered, reads it.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct Interest {
    pub token: u64,
    pub raw: Raw,
    pub read: bool,
    pub write: bool,
}

/// The token the poller reports when another thread woke it up.
pub(crate) const WAKE_TOKEN: u64 = u64::MAX;

/// Turns a timeout into whole milliseconds, rounding up so a timer never wakes the driver a little early and spins.
#[cfg_attr(
    any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"),
    allow(dead_code)
)]
pub(crate) fn millis(timeout: Option<std::time::Duration>) -> i32 {
    match timeout {
        None => -1,
        Some(t) => {
            let ms = t.as_nanos().div_ceil(1_000_000);
            ms.min(i32::MAX as u128) as i32
        }
    }
}
