//! Ctrl-C. The first call installs a handler (SIGINT on Unix, a console control handler on Windows); from then on
//! Ctrl-C no longer ends the process and every waiting `ctrl_c()` future completes instead.
//! A self-pipe: the signal handler only writes one byte (async-signal-safe); a helper thread reads it and wakes
//! the waiting tasks.
//! The console calls the handler on its own thread, so waking tasks from it directly is safe.

use crate::sync::Notify;
use std::io;
use std::sync::OnceLock;

static NOTIFY: Notify = Notify::const_new();
static INSTALLED: OnceLock<io::Result<()>> = OnceLock::new();

/// Completes at the next Ctrl-C after this call.
pub async fn ctrl_c() -> io::Result<()> {
    let notified = NOTIFY.notified();
    if let Err(e) = INSTALLED.get_or_init(os::install) {
        return Err(io::Error::new(e.kind(), e.to_string()));
    }
    notified.await;
    Ok(())
}

#[cfg(unix)]
mod os {
    use std::io;
    use std::os::raw::{c_int, c_void};
    use std::sync::atomic::{AtomicI32, Ordering};

    unsafe extern "C" {
        fn pipe(fds: *mut c_int) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
        fn signal(signum: c_int, handler: extern "C" fn(c_int)) -> usize;
    }

    const SIGINT: c_int = 2;
    const SIG_ERR: usize = usize::MAX;
    static WRITE_FD: AtomicI32 = AtomicI32::new(-1);

    extern "C" fn on_sigint(_: c_int) {
        let fd = WRITE_FD.load(Ordering::Relaxed);
        let byte = 1u8;
        unsafe { write(fd, (&byte as *const u8).cast(), 1) };
    }

    pub(super) fn install() -> io::Result<()> {
        let mut fds = [0 as c_int; 2];
        if unsafe { pipe(fds.as_mut_ptr()) } < 0 {
            return Err(io::Error::last_os_error());
        }
        WRITE_FD.store(fds[1], Ordering::Relaxed);
        let read_fd = fds[0];
        std::thread::Builder::new().name("tokio-signal".into()).spawn(move || {
            let mut byte = 0u8;
            loop {
                let n = unsafe { read(read_fd, (&mut byte as *mut u8).cast(), 1) };
                if n > 0 {
                    super::NOTIFY.notify_waiters();
                } else if n == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                    return;
                }
            }
        })?;
        if unsafe { signal(SIGINT, on_sigint) } == SIG_ERR {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(windows)]
mod os {
    use std::io;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }

    const CTRL_C_EVENT: u32 = 0;

    unsafe extern "system" fn on_ctrl(kind: u32) -> i32 {
        if kind == CTRL_C_EVENT {
            super::NOTIFY.notify_waiters();
            1
        } else {
            0
        }
    }

    pub(super) fn install() -> io::Result<()> {
        if unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
