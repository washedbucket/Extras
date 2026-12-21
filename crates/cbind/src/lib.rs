//! Cascade's own raw C library bindings, mirroring the few `libc` items the workspace uses: process limits,
//! `setsid`, `open`/`close`, `syscall` (Landlock), `unshare`, `prctl` and `EAGAIN`.
//!
//! Also the plain types, errno values, `malloc`/`mem*` and `read`/`write` that the own AV1 decoder and others name.
//!
//! `posix.rs` adds errno access, signals, `stat`, sockets, `poll`, time, `mmap`, processes and pthreads.
//!
//! Values are per target; only Linux (x86_64, aarch64), macOS and Windows (`EAGAIN` only) are covered.

#![allow(non_camel_case_types, non_upper_case_globals)]

pub use core::ffi::{
    c_char, c_double, c_float, c_int, c_long, c_longlong, c_schar, c_short, c_uchar, c_uint, c_ulong, c_ulonglong,
    c_ushort, c_void,
};

pub type size_t = usize;
pub type ssize_t = isize;
pub type ptrdiff_t = isize;
pub type intptr_t = isize;
pub type uintptr_t = usize;
pub type off_t = i64;

#[cfg(unix)]
mod unix {
    use super::*;

    pub type pid_t = i32;
    #[cfg(target_os = "macos")]
    pub type mode_t = u16;
    #[cfg(not(target_os = "macos"))]
    pub type mode_t = u32;
    pub type rlim_t = u64;

    #[cfg(target_os = "linux")]
    pub type __rlimit_resource_t = c_uint;
    #[cfg(not(target_os = "linux"))]
    pub type __rlimit_resource_t = c_int;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct rlimit {
        pub rlim_cur: rlim_t,
        pub rlim_max: rlim_t,
    }

    pub const RLIMIT_CPU: __rlimit_resource_t = 0;
    pub const RLIMIT_FSIZE: __rlimit_resource_t = 1;
    pub const RLIMIT_CORE: __rlimit_resource_t = 4;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const RLIMIT_AS: __rlimit_resource_t = 9;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    pub const RLIMIT_AS: __rlimit_resource_t = 5;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const EAGAIN: c_int = 11;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    pub const EAGAIN: c_int = 35;

    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const O_CLOEXEC: c_int = 0x80000;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    pub const O_CLOEXEC: c_int = 0x1000000;

    /// errno values: Linux (every architecture covered) and macOS differ only for EAGAIN and ENOPROTOOPT.
    pub const EPERM: c_int = 1;
    pub const ENOENT: c_int = 2;
    pub const EINTR: c_int = 4;
    pub const EIO: c_int = 5;
    pub const EBADF: c_int = 9;
    pub const ENOMEM: c_int = 12;
    pub const EACCES: c_int = 13;
    pub const EEXIST: c_int = 17;
    pub const EINVAL: c_int = 22;
    pub const ERANGE: c_int = 34;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const ENOPROTOOPT: c_int = 92;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    pub const ENOPROTOOPT: c_int = 42;

    pub const O_RDONLY: c_int = 0;
    pub const O_WRONLY: c_int = 1;
    pub const O_RDWR: c_int = 2;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub const O_CREAT: c_int = 0o100;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    pub const O_CREAT: c_int = 0x200;

    pub const STDIN_FILENO: c_int = 0;
    pub const STDOUT_FILENO: c_int = 1;
    pub const STDERR_FILENO: c_int = 2;

    unsafe extern "C" {
        pub fn malloc(size: size_t) -> *mut c_void;
        pub fn calloc(count: size_t, size: size_t) -> *mut c_void;
        pub fn realloc(ptr: *mut c_void, size: size_t) -> *mut c_void;
        pub fn free(ptr: *mut c_void);
        pub fn memcpy(dst: *mut c_void, src: *const c_void, n: size_t) -> *mut c_void;
        pub fn memmove(dst: *mut c_void, src: *const c_void, n: size_t) -> *mut c_void;
        pub fn memset(dst: *mut c_void, c: c_int, n: size_t) -> *mut c_void;
        pub fn memcmp(a: *const c_void, b: *const c_void, n: size_t) -> c_int;
        pub fn strlen(s: *const c_char) -> size_t;
        pub fn read(fd: c_int, buf: *mut c_void, count: size_t) -> ssize_t;
        pub fn write(fd: c_int, buf: *const c_void, count: size_t) -> ssize_t;
        pub fn getuid() -> u32;
        pub fn getppid() -> pid_t;
        pub fn kill(pid: pid_t, sig: c_int) -> c_int;
        pub fn setrlimit(resource: __rlimit_resource_t, rlim: *const rlimit) -> c_int;
        pub fn getrlimit(resource: __rlimit_resource_t, rlim: *mut rlimit) -> c_int;
        pub fn setsid() -> pid_t;
        pub fn getpid() -> pid_t;
        pub fn open(path: *const c_char, oflag: c_int, ...) -> c_int;
        pub fn close(fd: c_int) -> c_int;
    }
}

#[cfg(unix)]
pub use unix::*;

#[cfg(unix)]
mod posix;
#[cfg(unix)]
pub use posix::*;

#[cfg(any(target_os = "linux", target_os = "android"))]
mod linux {
    use super::*;

    /// The Landlock syscalls share one number on every architecture (added after the table was unified).
    pub const SYS_landlock_create_ruleset: c_long = 444;
    pub const SYS_landlock_add_rule: c_long = 445;
    pub const SYS_landlock_restrict_self: c_long = 446;

    pub const O_PATH: c_int = 0x200000;
    pub const CLONE_NEWUSER: c_int = 0x10000000;
    pub const CLONE_NEWNET: c_int = 0x40000000;
    pub const PR_SET_NO_NEW_PRIVS: c_int = 38;

    unsafe extern "C" {
        pub fn syscall(num: c_long, ...) -> c_long;
        pub fn unshare(flags: c_int) -> c_int;
        pub fn prctl(option: c_int, ...) -> c_int;
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub use linux::*;

#[cfg(windows)]
pub const EAGAIN: c_int = 11;
