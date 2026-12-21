//! The Windows poller, built on WSAPoll. WSAPoll is level-triggered, so the driver passes in only the sockets that
//! have a task waiting; a loopback UDP socket is the wake-up line.
//!
//! Current limit: WSAPoll scans every waiting socket on each turn (O(n)) and does not watch pipes or files, which go
//! through the blocking pool instead; move to IOCP (AFD poll) when a Windows build needs thousands of open sockets.

use super::{Event, Interest, Raw, WAKE_TOKEN};
use std::io;
use std::net::UdpSocket;
use std::os::raw::c_int;
use std::os::windows::io::AsRawSocket;
use std::time::Duration;

#[repr(C)]
struct WsaPollFd {
    fd: usize,
    events: i16,
    revents: i16,
}

#[link(name = "ws2_32")]
unsafe extern "system" {
    fn WSAPoll(fds: *mut WsaPollFd, count: u32, timeout: c_int) -> c_int;
}

const POLLRDNORM: i16 = 0x0100;
const POLLRDBAND: i16 = 0x0200;
const POLLWRNORM: i16 = 0x0010;
const POLLERR: i16 = 0x0001;
const POLLHUP: i16 = 0x0002;
const POLLNVAL: i16 = 0x0004;

pub(crate) struct Poller {
    wake_rx: UdpSocket,
    wake_tx: UdpSocket,
}

impl Poller {
    pub fn new() -> io::Result<Self> {
        let wake_rx = UdpSocket::bind("127.0.0.1:0")?;
        wake_rx.set_nonblocking(true)?;
        let wake_tx = UdpSocket::bind("127.0.0.1:0")?;
        wake_tx.connect(wake_rx.local_addr()?)?;
        wake_tx.set_nonblocking(true)?;
        Ok(Poller { wake_rx, wake_tx })
    }

    pub fn add(&self, _raw: Raw, _token: u64) -> io::Result<()> {
        Ok(())
    }

    pub fn delete(&self, _raw: Raw) {}

    pub fn wait(
        &self,
        out: &mut Vec<Event>,
        timeout: Option<Duration>,
        interest: &dyn Fn() -> Vec<Interest>,
    ) -> io::Result<()> {
        out.clear();
        let wanted = interest();
        let mut fds = Vec::with_capacity(wanted.len() + 1);
        fds.push(WsaPollFd { fd: self.wake_rx.as_raw_socket() as usize, events: POLLRDNORM, revents: 0 });
        for w in &wanted {
            let events = if w.read { POLLRDNORM | POLLRDBAND } else { 0 } | if w.write { POLLWRNORM } else { 0 };
            fds.push(WsaPollFd { fd: w.raw as usize, events, revents: 0 });
        }
        let count = unsafe { WSAPoll(fds.as_mut_ptr(), fds.len() as u32, super::millis(timeout)) };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        if fds[0].revents != 0 {
            let mut buf = [0u8; 64];
            while self.wake_rx.recv(&mut buf).is_ok() {}
        }
        for (fd, w) in fds[1..].iter().zip(&wanted) {
            if fd.revents == 0 {
                continue;
            }
            let failed = fd.revents & (POLLERR | POLLHUP | POLLNVAL) != 0;
            out.push(Event {
                token: w.token,
                readable: failed || fd.revents & (POLLRDNORM | POLLRDBAND) != 0,
                writable: failed || fd.revents & POLLWRNORM != 0,
            });
        }
        let _ = WAKE_TOKEN;
        Ok(())
    }

    pub fn wake(&self) {
        let _ = self.wake_tx.send(&[1]);
    }
}
