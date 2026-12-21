//! The Linux poller: one edge-triggered epoll set and an eventfd that other threads write to wake the driver.

use super::{Event, Interest, Raw, WAKE_TOKEN};
use std::io;
use std::os::raw::{c_int, c_void};
use std::time::Duration;

#[cfg_attr(target_arch = "x86_64", repr(C, packed))]
#[cfg_attr(not(target_arch = "x86_64"), repr(C))]
#[derive(Clone, Copy)]
struct EpollEvent {
    events: u32,
    data: u64,
}

unsafe extern "C" {
    fn epoll_create1(flags: c_int) -> c_int;
    fn epoll_ctl(epfd: c_int, op: c_int, fd: c_int, event: *mut EpollEvent) -> c_int;
    fn epoll_wait(epfd: c_int, events: *mut EpollEvent, max: c_int, timeout: c_int) -> c_int;
    fn eventfd(initval: u32, flags: c_int) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
}

const EPOLL_CLOEXEC: c_int = 0o2000000;
const EFD_CLOEXEC: c_int = 0o2000000;
const EFD_NONBLOCK: c_int = 0o4000;
const EPOLL_CTL_ADD: c_int = 1;
const EPOLL_CTL_DEL: c_int = 2;
const EPOLLIN: u32 = 0x1;
const EPOLLPRI: u32 = 0x2;
const EPOLLOUT: u32 = 0x4;
const EPOLLERR: u32 = 0x8;
const EPOLLHUP: u32 = 0x10;
const EPOLLRDHUP: u32 = 0x2000;
const EPOLLET: u32 = 1 << 31;
const EINTR: i32 = 4;

pub(crate) struct Poller {
    epfd: c_int,
    wake_fd: c_int,
}

impl Poller {
    pub fn new() -> io::Result<Self> {
        let epfd = unsafe { epoll_create1(EPOLL_CLOEXEC) };
        if epfd < 0 {
            return Err(io::Error::last_os_error());
        }
        let wake_fd = unsafe { eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK) };
        if wake_fd < 0 {
            let error = io::Error::last_os_error();
            unsafe { close(epfd) };
            return Err(error);
        }
        let poller = Poller { epfd, wake_fd };
        poller.add(wake_fd, WAKE_TOKEN)?;
        Ok(poller)
    }

    pub fn add(&self, raw: Raw, token: u64) -> io::Result<()> {
        let mut event = EpollEvent { events: EPOLLIN | EPOLLOUT | EPOLLRDHUP | EPOLLPRI | EPOLLET, data: token };
        if unsafe { epoll_ctl(self.epfd, EPOLL_CTL_ADD, raw, &mut event) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn delete(&self, raw: Raw) {
        let mut event = EpollEvent { events: 0, data: 0 };
        unsafe { epoll_ctl(self.epfd, EPOLL_CTL_DEL, raw, &mut event) };
    }

    pub fn wait(
        &self,
        out: &mut Vec<Event>,
        timeout: Option<Duration>,
        _interest: &dyn Fn() -> Vec<Interest>,
    ) -> io::Result<()> {
        out.clear();
        let mut events = [EpollEvent { events: 0, data: 0 }; 256];
        let count =
            unsafe { epoll_wait(self.epfd, events.as_mut_ptr(), events.len() as c_int, super::millis(timeout)) };
        if count < 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(EINTR) { Ok(()) } else { Err(error) };
        }
        for event in &events[..count as usize] {
            let (bits, token) = (event.events, event.data);
            if token == WAKE_TOKEN {
                let mut buf = [0u8; 8];
                unsafe { read(self.wake_fd, buf.as_mut_ptr().cast(), 8) };
                continue;
            }
            let failed = bits & (EPOLLERR | EPOLLHUP) != 0;
            out.push(Event {
                token,
                readable: failed || bits & (EPOLLIN | EPOLLRDHUP | EPOLLPRI) != 0,
                writable: failed || bits & EPOLLOUT != 0,
            });
        }
        Ok(())
    }

    pub fn wake(&self) {
        let one = 1u64.to_ne_bytes();
        unsafe { write(self.wake_fd, one.as_ptr().cast(), 8) };
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        unsafe {
            close(self.wake_fd);
            close(self.epfd);
        }
    }
}
