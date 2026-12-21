//! The socket calls the standard library lacks: creating a TCP socket before it connects, binding it, a connect that
//! returns at once, SO_REUSEADDR and listen with a chosen backlog. Each result is wrapped in a std type at once.

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::raw::c_int;

#[repr(C, align(4))]
struct SockAddr {
    bytes: [u8; 28],
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
const AF_INET6: u16 = 30;
#[cfg(target_os = "freebsd")]
const AF_INET6: u16 = 28;
#[cfg(any(target_os = "netbsd", target_os = "openbsd"))]
const AF_INET6: u16 = 24;
#[cfg(any(target_os = "linux", target_os = "android"))]
const AF_INET6: u16 = 10;
#[cfg(windows)]
const AF_INET6: u16 = 23;

fn encode(addr: &SocketAddr) -> (SockAddr, u32) {
    let mut b = [0u8; 28];
    let len = match addr {
        SocketAddr::V4(a) => {
            family(&mut b, 2, 16);
            b[2..4].copy_from_slice(&a.port().to_be_bytes());
            b[4..8].copy_from_slice(&a.ip().octets());
            16
        }
        SocketAddr::V6(a) => {
            family(&mut b, AF_INET6, 28);
            b[2..4].copy_from_slice(&a.port().to_be_bytes());
            b[4..8].copy_from_slice(&a.flowinfo().to_ne_bytes());
            b[8..24].copy_from_slice(&a.ip().octets());
            b[24..28].copy_from_slice(&a.scope_id().to_ne_bytes());
            28
        }
    };
    (SockAddr { bytes: b }, len)
}

/// BSD systems start the address with a length byte and a one-byte family; Linux and Windows use a two-byte family.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
fn family(b: &mut [u8; 28], family: u16, len: u8) {
    b[0] = len;
    b[1] = family as u8;
}
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
fn family(b: &mut [u8; 28], family: u16, _len: u8) {
    b[0..2].copy_from_slice(&family.to_ne_bytes());
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, RawFd};

    unsafe extern "C" {
        fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int;
        fn bind(fd: c_int, addr: *const SockAddr, len: u32) -> c_int;
        fn connect(fd: c_int, addr: *const SockAddr, len: u32) -> c_int;
        fn listen(fd: c_int, backlog: c_int) -> c_int;
        fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_int, len: u32) -> c_int;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        ))]
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    }

    /// with SOCK_CLOEXEC
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SOCK_STREAM: c_int = 1 | 0o2000000;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    const SOCK_STREAM: c_int = 1;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SOL_SOCKET: c_int = 1;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SO_REUSEADDR: c_int = 2;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    const SOL_SOCKET: c_int = 0xffff;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    const SO_REUSEADDR: c_int = 4;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const IN_PROGRESS: i32 = 115;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    pub const IN_PROGRESS: i32 = 36;

    fn check(r: c_int) -> io::Result<c_int> {
        if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
    }

    pub fn tcp_socket(v6: bool) -> io::Result<TcpStream> {
        let domain = if v6 { super::AF_INET6 as c_int } else { 2 };
        let fd = check(unsafe { socket(domain, SOCK_STREAM, 0) })?;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        ))]
        unsafe {
            // F_SETFD, FD_CLOEXEC
            fcntl(fd, 2, 1);
        }
        Ok(unsafe { TcpStream::from_raw_fd(fd as RawFd) })
    }

    pub fn bind_raw(s: &TcpStream, addr: &SocketAddr) -> io::Result<()> {
        let (a, len) = encode(addr);
        check(unsafe { bind(s.as_raw_fd(), &a, len) }).map(drop)
    }

    pub fn connect_raw(s: &TcpStream, addr: &SocketAddr) -> io::Result<()> {
        let (a, len) = encode(addr);
        check(unsafe { connect(s.as_raw_fd(), &a, len) }).map(drop)
    }

    pub fn listen_raw(s: &TcpStream, backlog: u32) -> io::Result<()> {
        check(unsafe { listen(s.as_raw_fd(), backlog.min(c_int::MAX as u32) as c_int) }).map(drop)
    }

    pub fn reuse_raw(s: &TcpStream, on: bool) -> io::Result<()> {
        let v: c_int = on as c_int;
        check(unsafe { setsockopt(s.as_raw_fd(), SOL_SOCKET, SO_REUSEADDR, &v, 4) }).map(drop)
    }

    pub fn into_listener(s: TcpStream) -> TcpListener {
        use std::os::fd::IntoRawFd;
        unsafe { TcpListener::from_raw_fd(s.into_raw_fd()) }
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::io::{AsRawSocket, FromRawSocket, IntoRawSocket};

    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSASocketW(af: c_int, ty: c_int, protocol: c_int, info: *mut u8, group: u32, flags: u32) -> usize;
        fn bind(s: usize, addr: *const SockAddr, len: c_int) -> c_int;
        fn connect(s: usize, addr: *const SockAddr, len: c_int) -> c_int;
        fn listen(s: usize, backlog: c_int) -> c_int;
        fn setsockopt(s: usize, level: c_int, name: c_int, value: *const c_int, len: c_int) -> c_int;
    }

    /// WSAEWOULDBLOCK
    pub const IN_PROGRESS: i32 = 10035;

    fn check(r: c_int) -> io::Result<()> {
        if r != 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    pub fn tcp_socket(v6: bool) -> io::Result<TcpStream> {
        /// The standard library starts Winsock the first time it makes a socket; make sure that has happened.
        static START: std::sync::Once = std::sync::Once::new();
        START.call_once(|| drop(std::net::UdpSocket::bind("127.0.0.1:0")));
        let domain = if v6 { super::AF_INET6 as c_int } else { 2 };
        let s = unsafe { WSASocketW(domain, 1, 0, std::ptr::null_mut(), 0, 0x01 | 0x80) };
        if s == usize::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { TcpStream::from_raw_socket(s as u64) })
    }

    pub fn bind_raw(s: &TcpStream, addr: &SocketAddr) -> io::Result<()> {
        let (a, len) = encode(addr);
        check(unsafe { bind(s.as_raw_socket() as usize, &a, len as c_int) })
    }

    pub fn connect_raw(s: &TcpStream, addr: &SocketAddr) -> io::Result<()> {
        let (a, len) = encode(addr);
        check(unsafe { connect(s.as_raw_socket() as usize, &a, len as c_int) })
    }

    pub fn listen_raw(s: &TcpStream, backlog: u32) -> io::Result<()> {
        check(unsafe { listen(s.as_raw_socket() as usize, backlog.min(c_int::MAX as u32) as c_int) })
    }

    pub fn reuse_raw(s: &TcpStream, on: bool) -> io::Result<()> {
        let v: c_int = on as c_int;
        check(unsafe { setsockopt(s.as_raw_socket() as usize, 0xffff, 4, &v, 4) })
    }

    pub fn into_listener(s: TcpStream) -> TcpListener {
        unsafe { TcpListener::from_raw_socket(s.into_raw_socket()) }
    }
}

pub(crate) use os::{bind_raw, into_listener, listen_raw, reuse_raw, tcp_socket};

/// Starts a connect without waiting. `Ok(true)` means it finished at once, `Ok(false)` that it is under way and the
/// socket turns writable when it ends.
pub(crate) fn start_connect(s: &TcpStream, addr: &SocketAddr) -> io::Result<bool> {
    match os::connect_raw(s, addr) {
        Ok(()) => Ok(true),
        Err(e) if e.raw_os_error() == Some(os::IN_PROGRESS) || e.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(e) => Err(e),
    }
}
