//! Child processes. On Unix the pipes are registered with the driver and, on Linux, exit is watched through a
//! pidfd; elsewhere the pipes run on the blocking pool and exit is polled.

use crate::io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf};
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::process::{ExitStatus, Output, Stdio};
use std::task::{Context, Poll};

pub use std::process::Stdio as StdStdio;

/// A process builder; the std builder plus `kill_on_drop` and async `spawn`, `status` and `output`.
#[derive(Debug)]
pub struct Command {
    std: std::process::Command,
    kill_on_drop: bool,
    stdin_set: bool,
    stdout_set: bool,
    stderr_set: bool,
}

impl Command {
    pub fn new<S: AsRef<OsStr>>(program: S) -> Command {
        Command::from(std::process::Command::new(program))
    }

    pub fn as_std(&self) -> &std::process::Command {
        &self.std
    }

    pub fn as_std_mut(&mut self) -> &mut std::process::Command {
        &mut self.std
    }

    pub fn into_std(self) -> std::process::Command {
        self.std
    }

    pub fn arg<S: AsRef<OsStr>>(&mut self, arg: S) -> &mut Command {
        self.std.arg(arg);
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.std.args(args);
        self
    }

    pub fn env<K: AsRef<OsStr>, V: AsRef<OsStr>>(&mut self, key: K, val: V) -> &mut Command {
        self.std.env(key, val);
        self
    }

    pub fn envs<I, K, V>(&mut self, vars: I) -> &mut Command
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        self.std.envs(vars);
        self
    }

    pub fn env_remove<K: AsRef<OsStr>>(&mut self, key: K) -> &mut Command {
        self.std.env_remove(key);
        self
    }

    pub fn env_clear(&mut self) -> &mut Command {
        self.std.env_clear();
        self
    }

    pub fn current_dir<P: AsRef<Path>>(&mut self, dir: P) -> &mut Command {
        self.std.current_dir(dir);
        self
    }

    pub fn stdin<T: Into<Stdio>>(&mut self, cfg: T) -> &mut Command {
        self.std.stdin(cfg);
        self.stdin_set = true;
        self
    }

    pub fn stdout<T: Into<Stdio>>(&mut self, cfg: T) -> &mut Command {
        self.std.stdout(cfg);
        self.stdout_set = true;
        self
    }

    pub fn stderr<T: Into<Stdio>>(&mut self, cfg: T) -> &mut Command {
        self.std.stderr(cfg);
        self.stderr_set = true;
        self
    }

    pub fn kill_on_drop(&mut self, on: bool) -> &mut Command {
        self.kill_on_drop = on;
        self
    }

    #[cfg(windows)]
    pub fn creation_flags(&mut self, flags: u32) -> &mut Command {
        std::os::windows::process::CommandExt::creation_flags(&mut self.std, flags);
        self
    }

    #[cfg(windows)]
    pub fn raw_arg<S: AsRef<OsStr>>(&mut self, arg: S) -> &mut Command {
        std::os::windows::process::CommandExt::raw_arg(&mut self.std, arg);
        self
    }

    #[cfg(unix)]
    pub fn uid(&mut self, id: u32) -> &mut Command {
        std::os::unix::process::CommandExt::uid(&mut self.std, id);
        self
    }

    #[cfg(unix)]
    pub fn gid(&mut self, id: u32) -> &mut Command {
        std::os::unix::process::CommandExt::gid(&mut self.std, id);
        self
    }

    #[cfg(unix)]
    pub fn arg0<S: AsRef<OsStr>>(&mut self, arg: S) -> &mut Command {
        std::os::unix::process::CommandExt::arg0(&mut self.std, arg);
        self
    }

    #[cfg(unix)]
    pub fn process_group(&mut self, pgroup: i32) -> &mut Command {
        std::os::unix::process::CommandExt::process_group(&mut self.std, pgroup);
        self
    }

    /// Safety:
    /// The same rules as `std::os::unix::process::CommandExt::pre_exec`.
    #[cfg(unix)]
    pub unsafe fn pre_exec<F>(&mut self, f: F) -> &mut Command
    where
        F: FnMut() -> io::Result<()> + Send + Sync + 'static,
    {
        unsafe { std::os::unix::process::CommandExt::pre_exec(&mut self.std, f) };
        self
    }

    pub fn get_program(&self) -> &OsStr {
        self.std.get_program()
    }

    pub fn spawn(&mut self) -> io::Result<Child> {
        let mut child = self.std.spawn()?;
        let stdin = child.stdin.take().map(ChildStdin::new).transpose()?;
        let stdout = child.stdout.take().map(ChildStdout::new).transpose()?;
        let stderr = child.stderr.take().map(ChildStderr::new).transpose()?;
        Ok(Child {
            exit: Exit::new(&child),
            child: Some(child),
            kill_on_drop: self.kill_on_drop,
            status: None,
            stdin,
            stdout,
            stderr,
        })
    }

    pub async fn status(&mut self) -> io::Result<ExitStatus> {
        let mut child = self.spawn()?;
        // Like std, a status-only run does not keep pipes the caller never reads.
        drop(child.stdin.take());
        drop(child.stdout.take());
        drop(child.stderr.take());
        child.wait().await
    }

    pub async fn output(&mut self) -> io::Result<Output> {
        // Put the builder back the way the caller left it.
        if !self.stdin_set {
            self.std.stdin(Stdio::null());
        }
        if !self.stdout_set {
            self.std.stdout(Stdio::piped());
        }
        if !self.stderr_set {
            self.std.stderr(Stdio::piped());
        }
        let child = self.spawn();
        if !self.stdin_set {
            self.std.stdin(Stdio::inherit());
        }
        if !self.stdout_set {
            self.std.stdout(Stdio::inherit());
        }
        if !self.stderr_set {
            self.std.stderr(Stdio::inherit());
        }
        child?.wait_with_output().await
    }
}

impl From<std::process::Command> for Command {
    fn from(std: std::process::Command) -> Command {
        Command { std, kill_on_drop: false, stdin_set: false, stdout_set: false, stderr_set: false }
    }
}

/// How the end of a child is noticed.
enum Exit {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    Pidfd(crate::driver::PollEvented<std::os::fd::OwnedFd>),
    Poll,
}

impl Exit {
    #[allow(unused_variables)]
    fn new(child: &std::process::Child) -> Exit {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            use std::os::fd::FromRawFd;
            unsafe extern "C" {
                fn syscall(number: std::os::raw::c_long, ...) -> std::os::raw::c_long;
            }
            /// the same number on every Linux architecture
            #[cfg(target_arch = "x86_64")]
            const PIDFD_OPEN: std::os::raw::c_long = 434;
            #[cfg(not(target_arch = "x86_64"))]
            const PIDFD_OPEN: std::os::raw::c_long = 434;
            let fd = unsafe { syscall(PIDFD_OPEN, child.id() as std::os::raw::c_int, 0 as std::os::raw::c_int) };
            if fd >= 0 {
                let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as i32) };
                if let Ok(io) = crate::driver::PollEvented::new(owned) {
                    return Exit::Pidfd(io);
                }
            }
        }
        Exit::Poll
    }
}

pub struct Child {
    /// Always present; it only leaves in `Drop`, for the background reaper.
    child: Option<std::process::Child>,
    exit: Exit,
    kill_on_drop: bool,
    status: Option<ExitStatus>,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

impl fmt::Debug for Child {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Child").field("pid", &self.std().id()).finish()
    }
}

impl Child {
    fn std(&self) -> &std::process::Child {
        self.child.as_ref().expect("the child is present until drop")
    }

    fn std_mut(&mut self) -> &mut std::process::Child {
        self.child.as_mut().expect("the child is present until drop")
    }

    /// The process id, or `None` once the child has been reaped.
    pub fn id(&self) -> Option<u32> {
        if self.status.is_some() { None } else { Some(self.std().id()) }
    }

    #[cfg(windows)]
    pub fn raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        use std::os::windows::io::AsRawHandle;
        if self.status.is_some() { None } else { Some(self.std().as_raw_handle()) }
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        if let Some(s) = self.status {
            return Ok(Some(s));
        }
        let s = self.std_mut().try_wait()?;
        if s.is_some() {
            self.status = s;
        }
        Ok(s)
    }

    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        // Close our end of stdin first so a child reading it to the end can finish, as tokio does.
        drop(self.stdin.take());
        let mut delay = std::time::Duration::from_millis(1);
        loop {
            if let Some(s) = self.try_wait()? {
                return Ok(s);
            }
            match &self.exit {
                #[cfg(any(target_os = "linux", target_os = "android"))]
                Exit::Pidfd(io) => {
                    let mut seen = None;
                    std::future::poll_fn(|cx| io.sched.poll_ready(crate::driver::Direction::Read, cx, &mut seen)).await;
                }
                // Current limit: without a pidfd the exit is polled, waking at most every 50 ms; watch SIGCHLD or use
                // kqueue EVFILT_PROC / a wait handle when that latency matters.
                Exit::Poll => {
                    crate::time::sleep(delay).await;
                    delay = (delay * 2).min(std::time::Duration::from_millis(50));
                }
            }
        }
    }

    pub fn start_kill(&mut self) -> io::Result<()> {
        if self.status.is_some() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid argument: can't kill an exited process"));
        }
        self.std_mut().kill()
    }

    pub async fn kill(&mut self) -> io::Result<()> {
        self.start_kill()?;
        self.wait().await.map(drop)
    }

    pub async fn wait_with_output(mut self) -> io::Result<Output> {
        async fn drain<R: AsyncRead + Unpin>(r: Option<R>) -> io::Result<Vec<u8>> {
            let mut out = Vec::new();
            if let Some(mut r) = r {
                r.read_to_end(&mut out).await?;
            }
            Ok(out)
        }
        let (stdout, stderr) = (self.stdout.take(), self.stderr.take());
        let (out, err) = crate::join!(drain(stdout), drain(stderr));
        let status = self.wait().await?;
        Ok(Output { status, stdout: out?, stderr: err? })
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        if self.kill_on_drop && self.status.is_none() && matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
            // Reap it in the background so it does not linger as a zombie.
            crate::runtime::spawn_blocking_job(Box::new(move || drop(child.wait())));
        }
    }
}

#[cfg(unix)]
mod pipe {
    use crate::driver::PollEvented;
    use std::fs::File;
    use std::io;
    use std::os::fd::OwnedFd;

    pub(super) type Inner = PollEvented<File>;

    pub(super) fn wrap(fd: impl Into<OwnedFd>) -> io::Result<Inner> {
        let file = File::from(fd.into());
        set_nonblocking(&file)?;
        PollEvented::new(file)
    }

    fn set_nonblocking(file: &File) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn fcntl(fd: std::os::raw::c_int, cmd: std::os::raw::c_int, ...) -> std::os::raw::c_int;
        }
        const F_GETFL: i32 = 3;
        const F_SETFL: i32 = 4;
        #[cfg(any(target_os = "linux", target_os = "android"))]
        const O_NONBLOCK: i32 = 0o4000;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        const O_NONBLOCK: i32 = 0x0004;
        let fd = file.as_raw_fd();
        let flags = unsafe { fcntl(fd, F_GETFL) };
        if flags < 0 || unsafe { fcntl(fd, F_SETFL, flags | O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

macro_rules! pipe_type {
    ($name:ident, $std:ty) => {
        pub struct $name {
            #[cfg(unix)]
            inner: pipe::Inner,
            #[cfg(windows)]
            inner: crate::io::Blocking<$std>,
        }

        impl $name {
            fn new(std: $std) -> io::Result<Self> {
                #[cfg(unix)]
                return Ok($name { inner: pipe::wrap(std)? });
                #[cfg(windows)]
                return Ok($name { inner: crate::io::Blocking::new(std) });
            }

            /// Wraps a std pipe end.
            pub fn from_std(std: $std) -> io::Result<Self> {
                $name::new(std)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(stringify!($name))
            }
        }
    };
}

pipe_type!(ChildStdin, std::process::ChildStdin);
pipe_type!(ChildStdout, std::process::ChildStdout);
pipe_type!(ChildStderr, std::process::ChildStderr);

impl AsyncWrite for ChildStdin {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        #[cfg(unix)]
        return self.inner.poll_write(cx, buf);
        #[cfg(windows)]
        return Pin::new(&mut self.get_mut().inner).poll_write(cx, buf);
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        #[cfg(unix)]
        return {
            let _ = cx;
            Poll::Ready(Ok(()))
        };
        #[cfg(windows)]
        return Pin::new(&mut self.get_mut().inner).poll_flush(cx);
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_flush(cx)
    }
}

macro_rules! read_pipe {
    ($name:ident) => {
        impl AsyncRead for $name {
            fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
                #[cfg(unix)]
                return self.inner.poll_read(cx, buf);
                #[cfg(windows)]
                return Pin::new(&mut self.get_mut().inner).poll_read(cx, buf);
            }
        }
    };
}

read_pipe!(ChildStdout);
read_pipe!(ChildStderr);
