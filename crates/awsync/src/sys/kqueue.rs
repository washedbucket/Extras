//! The macOS and BSD poller: one kqueue with edge-style (EV_CLEAR) read and write filters, woken by an EVFILT_USER event.

use super::{Event, Interest, Raw, WAKE_TOKEN};
use std::io;
use std::os::raw::{c_int, c_void};
use std::ptr;
use std::time::Duration;

// The layouts and numbers below are those of each system's <sys/event.h>.
#[cfg(not(target_os = "netbsd"))]
type Filter = i16;
#[cfg(not(target_os = "netbsd"))]
type Flags = u16;
#[cfg(not(target_os = "netbsd"))]
type Count = c_int;
#[cfg(target_os = "netbsd")]
type Filter = u32;
#[cfg(target_os = "netbsd")]
type Flags = u32;
#[cfg(target_os = "netbsd")]
type Count = usize;

#[repr(C)]
#[derive(Clone, Copy)]
struct Kevent {
    ident: usize,
    filter: Filter,
    flags: Flags,
    fflags: u32,
    data: i64,
    udata: *mut c_void,
    #[cfg(target_os = "freebsd")]
    ext: [u64; 4],
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

unsafe extern "C" {
    fn kqueue() -> c_int;
    #[cfg_attr(target_os = "netbsd", link_name = "__kevent50")]
    fn kevent(
        kq: c_int,
        changes: *const Kevent,
        nchanges: Count,
        events: *mut Kevent,
        nevents: Count,
        timeout: *const Timespec,
    ) -> c_int;
    fn close(fd: c_int) -> c_int;
}

#[cfg(not(target_os = "netbsd"))]
const EVFILT_READ: Filter = -1;
#[cfg(not(target_os = "netbsd"))]
const EVFILT_WRITE: Filter = -2;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "openbsd"))]
const EVFILT_USER: Filter = -10;
#[cfg(target_os = "freebsd")]
const EVFILT_USER: Filter = -11;
#[cfg(target_os = "netbsd")]
const EVFILT_READ: Filter = 0;
#[cfg(target_os = "netbsd")]
const EVFILT_WRITE: Filter = 1;
#[cfg(target_os = "netbsd")]
const EVFILT_USER: Filter = 8;
const EV_ADD: Flags = 0x1;
const EV_DELETE: Flags = 0x2;
const EV_CLEAR: Flags = 0x20;
const EV_RECEIPT: Flags = 0x40;
const EV_ERROR: Flags = 0x4000;
const EV_EOF: Flags = 0x8000;
const NOTE_TRIGGER: u32 = 0x0100_0000;
const EINTR: i32 = 4;

fn change(ident: usize, filter: Filter, flags: Flags, fflags: u32, token: u64) -> Kevent {
    Kevent {
        ident,
        filter,
        flags,
        fflags,
        data: 0,
        udata: token as usize as *mut c_void,
        #[cfg(target_os = "freebsd")]
        ext: [0; 4],
    }
}

pub(crate) struct Poller {
    kq: c_int,
}

/// The kqueue descriptor is a plain number shared between threads; the kernel serialises the calls.
unsafe impl Send for Poller {}
unsafe impl Sync for Poller {}

impl Poller {
    pub fn new() -> io::Result<Self> {
        let kq = unsafe { kqueue() };
        if kq < 0 {
            return Err(io::Error::last_os_error());
        }
        let poller = Poller { kq };
        poller.apply(&[change(0, EVFILT_USER, EV_ADD | EV_CLEAR | EV_RECEIPT, 0, WAKE_TOKEN)])?;
        Ok(poller)
    }

    fn apply(&self, changes: &[Kevent]) -> io::Result<()> {
        let mut results = [change(0, 0, 0, 0, 0); 2];
        let count = unsafe {
            kevent(
                self.kq,
                changes.as_ptr(),
                changes.len() as Count,
                results.as_mut_ptr(),
                results.len() as Count,
                ptr::null(),
            )
        };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        for result in &results[..count as usize] {
            if result.flags & EV_ERROR != 0 && result.data != 0 {
                return Err(io::Error::from_raw_os_error(result.data as i32));
            }
        }
        Ok(())
    }

    pub fn add(&self, raw: Raw, token: u64) -> io::Result<()> {
        let flags = EV_ADD | EV_CLEAR | EV_RECEIPT;
        self.apply(&[
            change(raw as usize, EVFILT_READ, flags, 0, token),
            change(raw as usize, EVFILT_WRITE, flags, 0, token),
        ])
    }

    pub fn delete(&self, raw: Raw) {
        let flags = EV_DELETE | EV_RECEIPT;
        let _ = self
            .apply(&[change(raw as usize, EVFILT_READ, flags, 0, 0), change(raw as usize, EVFILT_WRITE, flags, 0, 0)]);
    }

    pub fn wait(
        &self,
        out: &mut Vec<Event>,
        timeout: Option<Duration>,
        _interest: &dyn Fn() -> Vec<Interest>,
    ) -> io::Result<()> {
        out.clear();
        let mut events = [change(0, 0, 0, 0, 0); 256];
        let spec = timeout
            .map(|t| Timespec { tv_sec: t.as_secs().min(i64::MAX as u64) as i64, tv_nsec: t.subsec_nanos() as i64 });
        let spec_ptr = spec.as_ref().map_or(ptr::null(), |s| s as *const Timespec);
        let count = unsafe { kevent(self.kq, ptr::null(), 0, events.as_mut_ptr(), events.len() as Count, spec_ptr) };
        if count < 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(EINTR) { Ok(()) } else { Err(error) };
        }
        for event in &events[..count as usize] {
            let token = event.udata as usize as u64;
            if event.filter == EVFILT_USER {
                continue;
            }
            let failed = event.flags & (EV_EOF | EV_ERROR) != 0;
            let read = event.filter == EVFILT_READ;
            out.push(Event { token, readable: read || failed, writable: !read || failed });
        }
        Ok(())
    }

    pub fn wake(&self) {
        let _ = self.apply(&[change(0, EVFILT_USER, EV_RECEIPT, NOTE_TRIGGER, WAKE_TOKEN)]);
    }
}

impl Drop for Poller {
    fn drop(&mut self) {
        unsafe { close(self.kq) };
    }
}
