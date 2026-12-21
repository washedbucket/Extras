//! POSIX declarations beyond the basics in `lib.rs`: errno access, signals, files and `stat`, sockets, `poll`, time,
//! `mmap`, `fcntl`, processes and pthreads. Values and struct layouts are written for Linux (x86_64, aarch64) and for
//! macOS and the BSDs where they differ; a layout that is not known for the target is left out so it fails to compile
//! instead of being wrong.

use super::*;

// Whether the target uses the BSD/macOS numbering (everything unix that is not Linux).
macro_rules! linux_or_bsd {
    ($name:ident: $ty:ty = $linux:expr, $bsd:expr) => {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        pub const $name: $ty = $linux;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        pub const $name: $ty = $bsd;
    };
}

pub type time_t = i64;
pub type clockid_t = c_int;
pub type socklen_t = u32;
pub type uid_t = u32;
pub type gid_t = u32;
pub type sighandler_t = size_t;
pub type pthread_t = c_ulong;
#[cfg(target_os = "linux")]
pub type nfds_t = c_ulong;
#[cfg(not(target_os = "linux"))]
pub type nfds_t = c_uint;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub type sa_family_t = u16;
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub type sa_family_t = u8;

// ---- errno ----
linux_or_bsd!(ENOSYS: c_int = 38, 78);
linux_or_bsd!(ENOTEMPTY: c_int = 39, 66);
linux_or_bsd!(EWOULDBLOCK: c_int = 11, 35);
linux_or_bsd!(EINPROGRESS: c_int = 115, 36);
linux_or_bsd!(EADDRINUSE: c_int = 98, 48);
linux_or_bsd!(EAFNOSUPPORT: c_int = 97, 47);
linux_or_bsd!(ECONNRESET: c_int = 104, 54);
linux_or_bsd!(ENOTCONN: c_int = 107, 57);
linux_or_bsd!(ETIMEDOUT: c_int = 110, 60);
linux_or_bsd!(ECONNREFUSED: c_int = 111, 61);
pub const ENOTDIR: c_int = 20;
pub const EISDIR: c_int = 21;
pub const EPIPE: c_int = 32;
pub const ECHILD: c_int = 10;
pub const EBUSY: c_int = 16;
pub const ENOSPC: c_int = 28;
pub const EDOM: c_int = 33;

/// ---- signals ----
pub const SIG_DFL: sighandler_t = 0;
pub const SIG_IGN: sighandler_t = 1;
pub const SIG_ERR: sighandler_t = !0;
pub const SIGHUP: c_int = 1;
pub const SIGINT: c_int = 2;
pub const SIGQUIT: c_int = 3;
pub const SIGILL: c_int = 4;
pub const SIGABRT: c_int = 6;
pub const SIGFPE: c_int = 8;
pub const SIGKILL: c_int = 9;
pub const SIGSEGV: c_int = 11;
pub const SIGPIPE: c_int = 13;
pub const SIGALRM: c_int = 14;
pub const SIGTERM: c_int = 15;
linux_or_bsd!(SIGBUS: c_int = 7, 10);
linux_or_bsd!(SIGUSR1: c_int = 10, 30);
linux_or_bsd!(SIGUSR2: c_int = 12, 31);
linux_or_bsd!(SIGCHLD: c_int = 17, 20);
linux_or_bsd!(SIGCONT: c_int = 18, 19);
linux_or_bsd!(SIGSTOP: c_int = 19, 17);
linux_or_bsd!(SA_RESTART: c_int = 0x1000_0000, 0x2);
linux_or_bsd!(SA_SIGINFO: c_int = 4, 0x40);
linux_or_bsd!(SA_NOCLDSTOP: c_int = 1, 0x8);

#[cfg(target_os = "android")]
pub type sigset_t = u64;
/// A signal set: 1024 bits on Linux, one 32-bit word on macOS and the BSDs (FreeBSD's is four words; left out).
#[cfg(target_os = "linux")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sigset_t {
    __val: [u64; 16],
}
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub type sigset_t = u32;

#[cfg(target_os = "android")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sigaction {
    pub sa_flags: c_int,
    pub sa_sigaction: sighandler_t,
    pub sa_mask: sigset_t,
    pub sa_restorer: Option<unsafe extern "C" fn()>,
}
#[cfg(target_os = "linux")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sigaction {
    pub sa_sigaction: sighandler_t,
    pub sa_mask: sigset_t,
    pub sa_flags: c_int,
    pub sa_restorer: Option<unsafe extern "C" fn()>,
}
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sigaction {
    pub sa_sigaction: sighandler_t,
    pub sa_mask: sigset_t,
    pub sa_flags: c_int,
}

/// ---- files ----
pub const SEEK_SET: c_int = 0;
pub const SEEK_CUR: c_int = 1;
pub const SEEK_END: c_int = 2;
pub const F_GETFD: c_int = 1;
pub const F_SETFD: c_int = 2;
pub const F_GETFL: c_int = 3;
pub const F_SETFL: c_int = 4;
pub const FD_CLOEXEC: c_int = 1;
linux_or_bsd!(O_APPEND: c_int = 0o2000, 0x8);
linux_or_bsd!(O_TRUNC: c_int = 0o1000, 0x400);
linux_or_bsd!(O_EXCL: c_int = 0o200, 0x800);
linux_or_bsd!(O_NONBLOCK: c_int = 0o4000, 0x4);
pub const S_IFMT: u32 = 0o170000;
pub const S_IFDIR: u32 = 0o040000;
pub const S_IFREG: u32 = 0o100000;
pub const S_IFLNK: u32 = 0o120000;
pub const S_IRUSR: u32 = 0o400;
pub const S_IWUSR: u32 = 0o200;
pub const S_IXUSR: u32 = 0o100;
pub const R_OK: c_int = 4;
pub const W_OK: c_int = 2;
pub const X_OK: c_int = 1;
pub const F_OK: c_int = 0;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct timespec {
    pub tv_sec: time_t,
    pub tv_nsec: c_long,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct timeval {
    pub tv_sec: time_t,
    pub tv_usec: i64,
}

#[cfg(all(any(target_os = "linux", target_os = "android"), target_arch = "x86_64"))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct stat {
    pub st_dev: u64,
    pub st_ino: u64,
    pub st_nlink: u64,
    pub st_mode: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    __pad0: c_int,
    pub st_rdev: u64,
    pub st_size: i64,
    pub st_blksize: i64,
    pub st_blocks: i64,
    pub st_atime: i64,
    pub st_atime_nsec: i64,
    pub st_mtime: i64,
    pub st_mtime_nsec: i64,
    pub st_ctime: i64,
    pub st_ctime_nsec: i64,
    __unused: [i64; 3],
}

#[cfg(all(any(target_os = "linux", target_os = "android"), target_arch = "aarch64"))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct stat {
    pub st_dev: u64,
    pub st_ino: u64,
    pub st_mode: u32,
    pub st_nlink: u32,
    pub st_uid: u32,
    pub st_gid: u32,
    pub st_rdev: u64,
    __pad1: u64,
    pub st_size: i64,
    pub st_blksize: i32,
    __pad2: i32,
    pub st_blocks: i64,
    pub st_atime: i64,
    pub st_atime_nsec: i64,
    pub st_mtime: i64,
    pub st_mtime_nsec: i64,
    pub st_ctime: i64,
    pub st_ctime_nsec: i64,
    __unused: [u32; 2],
}

#[cfg(any(all(
    any(target_os = "linux", target_os = "android"),
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
impl stat {
    /// An all-zero value to pass to `stat`, `fstat` and `lstat`.
    pub const fn zeroed() -> stat {
        // Every field is a plain integer, so zero is a valid value.
        unsafe { core::mem::zeroed() }
    }
}

// ---- sockets ----
linux_or_bsd!(AF_INET6: c_int = 10, 30);
pub const AF_UNSPEC: c_int = 0;
pub const AF_UNIX: c_int = 1;
pub const AF_INET: c_int = 2;
pub const SOCK_STREAM: c_int = 1;
pub const SOCK_DGRAM: c_int = 2;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub const SOCK_NONBLOCK: c_int = 0o4000;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub const SOCK_CLOEXEC: c_int = 0o2000000;
linux_or_bsd!(SOL_SOCKET: c_int = 1, 0xffff);
linux_or_bsd!(SO_REUSEADDR: c_int = 2, 4);
linux_or_bsd!(SO_KEEPALIVE: c_int = 9, 8);
linux_or_bsd!(SO_BROADCAST: c_int = 6, 0x20);
linux_or_bsd!(SO_SNDBUF: c_int = 7, 0x1001);
linux_or_bsd!(SO_RCVBUF: c_int = 8, 0x1002);
linux_or_bsd!(SO_ERROR: c_int = 4, 0x1007);
linux_or_bsd!(SO_REUSEPORT: c_int = 15, 0x200);
linux_or_bsd!(IPV6_V6ONLY: c_int = 26, 27);
pub const IPPROTO_IP: c_int = 0;
pub const IPPROTO_TCP: c_int = 6;
pub const IPPROTO_UDP: c_int = 17;
pub const IPPROTO_IPV6: c_int = 41;
pub const TCP_NODELAY: c_int = 1;
pub const SHUT_RD: c_int = 0;
pub const SHUT_WR: c_int = 1;
pub const SHUT_RDWR: c_int = 2;
pub const MSG_PEEK: c_int = 2;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub const MSG_NOSIGNAL: c_int = 0x4000;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct in_addr {
    /// The address in network byte order.
    pub s_addr: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct in6_addr {
    pub s6_addr: [u8; 16],
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sockaddr {
    pub sa_family: sa_family_t,
    pub sa_data: [c_char; 14],
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sockaddr {
    pub sa_len: u8,
    pub sa_family: sa_family_t,
    pub sa_data: [c_char; 14],
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sockaddr_in {
    pub sin_family: sa_family_t,
    pub sin_port: u16,
    pub sin_addr: in_addr,
    pub sin_zero: [u8; 8],
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sockaddr_in {
    pub sin_len: u8,
    pub sin_family: sa_family_t,
    pub sin_port: u16,
    pub sin_addr: in_addr,
    pub sin_zero: [u8; 8],
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sockaddr_in6 {
    pub sin6_family: sa_family_t,
    pub sin6_port: u16,
    pub sin6_flowinfo: u32,
    pub sin6_addr: in6_addr,
    pub sin6_scope_id: u32,
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sockaddr_in6 {
    pub sin6_len: u8,
    pub sin6_family: sa_family_t,
    pub sin6_port: u16,
    pub sin6_flowinfo: u32,
    pub sin6_addr: in6_addr,
    pub sin6_scope_id: u32,
}

/// Room for any socket address (128 bytes, 8-byte aligned).
#[cfg(any(target_os = "linux", target_os = "android"))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sockaddr_storage {
    pub ss_family: sa_family_t,
    __ss_pad: [u8; 118],
    __ss_align: u64,
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct sockaddr_storage {
    pub ss_len: u8,
    pub ss_family: sa_family_t,
    __ss_pad: [u8; 118],
    __ss_align: i64,
}

/// ---- poll ----
pub const POLLIN: i16 = 0x1;
pub const POLLOUT: i16 = 0x4;
pub const POLLERR: i16 = 0x8;
pub const POLLHUP: i16 = 0x10;
pub const POLLNVAL: i16 = 0x20;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct pollfd {
    pub fd: c_int,
    pub events: i16,
    pub revents: i16,
}

/// ---- time, memory mapping, sysconf ----
pub const CLOCK_REALTIME: clockid_t = 0;
linux_or_bsd!(CLOCK_MONOTONIC: clockid_t = 1, 6);
pub const PROT_NONE: c_int = 0;
pub const PROT_READ: c_int = 1;
pub const PROT_WRITE: c_int = 2;
pub const PROT_EXEC: c_int = 4;
pub const MAP_SHARED: c_int = 1;
pub const MAP_PRIVATE: c_int = 2;
linux_or_bsd!(MAP_ANONYMOUS: c_int = 0x20, 0x1000);
pub const MAP_FAILED: *mut c_void = !0usize as *mut c_void;
#[cfg(not(target_os = "android"))]
linux_or_bsd!(_SC_PAGESIZE: c_int = 30, 29);
#[cfg(not(target_os = "android"))]
linux_or_bsd!(_SC_NPROCESSORS_ONLN: c_int = 84, 58);
#[cfg(target_os = "android")]
pub const _SC_PAGESIZE: c_int = 39;
#[cfg(target_os = "android")]
pub const _SC_NPROCESSORS_ONLN: c_int = 97;
pub const WNOHANG: c_int = 1;

/// ---- pthreads ----
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[repr(C)]
pub struct pthread_attr_t {
    __size: [u64; 7],
}
/// Thread attributes, opaque: 56 bytes on Linux x86_64, 64 on Linux aarch64 and macOS.
#[cfg(any(all(target_os = "linux", target_arch = "aarch64"), target_os = "macos"))]
#[repr(C)]
pub struct pthread_attr_t {
    __size: [u64; 8],
}

/// A mutex, opaque: 40 bytes on Linux x86_64, 48 on Linux aarch64, 64 on macOS.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[repr(C)]
pub struct pthread_mutex_t {
    __size: [u64; 5],
}
/// macOS needs its signature word, `0x32AAABA7`, so the static initializer is not all zeros there.
///
/// Android:
///
/// Bionic shares the Linux numbers, but `sigaction`, `sigset_t`, the pthread types, `nfds_t`, the `sysconf` names and
/// the `errno` accessor (`__errno`, exposed under the Linux name `__errno_location`) differ and are declared separately.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[repr(C)]
pub struct pthread_mutex_t {
    __size: [u64; 6],
}
#[cfg(target_os = "macos")]
#[repr(C)]
pub struct pthread_mutex_t {
    __sig: i64,
    __opaque: [u64; 7],
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub const PTHREAD_MUTEX_INITIALIZER: pthread_mutex_t =
    pthread_mutex_t { __size: [0; if cfg!(target_arch = "x86_64") { 5 } else { 6 }] };
#[cfg(target_os = "macos")]
pub const PTHREAD_MUTEX_INITIALIZER: pthread_mutex_t = pthread_mutex_t { __sig: 0x32AA_ABA7, __opaque: [0; 7] };

#[cfg(target_os = "android")]
#[repr(C)]
pub struct pthread_attr_t {
    __size: [u64; 7],
}
#[cfg(target_os = "android")]
#[repr(C)]
pub struct pthread_mutex_t {
    __size: [u64; 5],
}
#[cfg(target_os = "android")]
pub const PTHREAD_MUTEX_INITIALIZER: pthread_mutex_t = pthread_mutex_t { __size: [0; 5] };

unsafe extern "C" {
    #[cfg(target_os = "linux")]
    pub fn __errno_location() -> *mut c_int;
    #[cfg(target_os = "android")]
    #[link_name = "__errno"]
    pub fn __errno_location() -> *mut c_int;
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd", target_os = "dragonfly"))]
    pub fn __error() -> *mut c_int;
    #[cfg(any(target_os = "netbsd", target_os = "openbsd"))]
    pub fn __errno() -> *mut c_int;
    pub fn strerror(errnum: c_int) -> *mut c_char;

    pub fn signal(signum: c_int, handler: sighandler_t) -> sighandler_t;
    pub fn raise(sig: c_int) -> c_int;
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios"))]
    pub fn sigaction(signum: c_int, act: *const sigaction, oldact: *mut sigaction) -> c_int;
    #[cfg(any(any(target_os = "linux", target_os = "android"), target_os = "macos", target_os = "ios"))]
    pub fn sigemptyset(set: *mut sigset_t) -> c_int;
    #[cfg(any(any(target_os = "linux", target_os = "android"), target_os = "macos", target_os = "ios"))]
    pub fn sigaddset(set: *mut sigset_t, signum: c_int) -> c_int;

    pub fn lseek(fd: c_int, offset: off_t, whence: c_int) -> off_t;
    pub fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    pub fn dup(fd: c_int) -> c_int;
    pub fn dup2(old: c_int, new: c_int) -> c_int;
    pub fn pipe(fds: *mut c_int) -> c_int;
    pub fn isatty(fd: c_int) -> c_int;
    pub fn unlink(path: *const c_char) -> c_int;
    pub fn rmdir(path: *const c_char) -> c_int;
    pub fn rename(old: *const c_char, new: *const c_char) -> c_int;
    pub fn mkdir(path: *const c_char, mode: mode_t) -> c_int;
    pub fn chdir(path: *const c_char) -> c_int;
    pub fn access(path: *const c_char, mode: c_int) -> c_int;
    pub fn getcwd(buf: *mut c_char, size: size_t) -> *mut c_char;
    pub fn ftruncate(fd: c_int, len: off_t) -> c_int;
    pub fn fsync(fd: c_int) -> c_int;
    #[cfg(all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub fn stat(path: *const c_char, buf: *mut stat) -> c_int;
    #[cfg(all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub fn fstat(fd: c_int, buf: *mut stat) -> c_int;
    #[cfg(all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub fn lstat(path: *const c_char, buf: *mut stat) -> c_int;

    pub fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int;
    pub fn bind(fd: c_int, addr: *const sockaddr, len: socklen_t) -> c_int;
    pub fn listen(fd: c_int, backlog: c_int) -> c_int;
    pub fn accept(fd: c_int, addr: *mut sockaddr, len: *mut socklen_t) -> c_int;
    pub fn connect(fd: c_int, addr: *const sockaddr, len: socklen_t) -> c_int;
    pub fn send(fd: c_int, buf: *const c_void, len: size_t, flags: c_int) -> ssize_t;
    pub fn recv(fd: c_int, buf: *mut c_void, len: size_t, flags: c_int) -> ssize_t;
    pub fn shutdown(fd: c_int, how: c_int) -> c_int;
    pub fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_void, len: socklen_t) -> c_int;
    pub fn getsockopt(fd: c_int, level: c_int, name: c_int, value: *mut c_void, len: *mut socklen_t) -> c_int;
    pub fn getsockname(fd: c_int, addr: *mut sockaddr, len: *mut socklen_t) -> c_int;
    pub fn getpeername(fd: c_int, addr: *mut sockaddr, len: *mut socklen_t) -> c_int;
    pub fn poll(fds: *mut pollfd, nfds: nfds_t, timeout: c_int) -> c_int;

    pub fn clock_gettime(clock: clockid_t, ts: *mut timespec) -> c_int;
    pub fn nanosleep(req: *const timespec, rem: *mut timespec) -> c_int;
    pub fn gettimeofday(tv: *mut timeval, tz: *mut c_void) -> c_int;
    pub fn time(out: *mut time_t) -> time_t;

    pub fn mmap(addr: *mut c_void, len: size_t, prot: c_int, flags: c_int, fd: c_int, offset: off_t) -> *mut c_void;
    pub fn munmap(addr: *mut c_void, len: size_t) -> c_int;
    pub fn mprotect(addr: *mut c_void, len: size_t, prot: c_int) -> c_int;
    pub fn sysconf(name: c_int) -> c_long;

    pub fn getenv(name: *const c_char) -> *mut c_char;
    pub fn setenv(name: *const c_char, value: *const c_char, overwrite: c_int) -> c_int;
    pub fn unsetenv(name: *const c_char) -> c_int;
    pub fn getgid() -> gid_t;
    pub fn geteuid() -> uid_t;
    pub fn getegid() -> gid_t;
    pub fn fork() -> pid_t;
    pub fn waitpid(pid: pid_t, status: *mut c_int, options: c_int) -> pid_t;
    pub fn execvp(file: *const c_char, argv: *const *const c_char) -> c_int;
    pub fn _exit(code: c_int) -> !;
    pub fn abort() -> !;
    pub fn exit(code: c_int) -> !;

    pub fn pthread_self() -> pthread_t;
    pub fn pthread_equal(a: pthread_t, b: pthread_t) -> c_int;
    pub fn pthread_join(thread: pthread_t, value: *mut *mut c_void) -> c_int;
    pub fn pthread_detach(thread: pthread_t) -> c_int;
    #[cfg(any(
        all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "aarch64")),
        target_os = "macos"
    ))]
    pub fn pthread_create(
        thread: *mut pthread_t,
        attr: *const pthread_attr_t,
        start: extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
    ) -> c_int;
    #[cfg(any(
        all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "aarch64")),
        target_os = "macos"
    ))]
    pub fn pthread_mutex_init(m: *mut pthread_mutex_t, attr: *const c_void) -> c_int;
    #[cfg(any(
        all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "aarch64")),
        target_os = "macos"
    ))]
    pub fn pthread_mutex_lock(m: *mut pthread_mutex_t) -> c_int;
    #[cfg(any(
        all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "aarch64")),
        target_os = "macos"
    ))]
    pub fn pthread_mutex_unlock(m: *mut pthread_mutex_t) -> c_int;
    #[cfg(any(
        all(any(target_os = "linux", target_os = "android"), any(target_arch = "x86_64", target_arch = "aarch64")),
        target_os = "macos"
    ))]
    pub fn pthread_mutex_destroy(m: *mut pthread_mutex_t) -> c_int;
    pub fn sched_yield() -> c_int;
}
