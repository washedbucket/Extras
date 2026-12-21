//! Unix: openpty for the pair, a new session with the slave as controlling terminal for the child, TIOCSWINSZ for
//! resizing.

use crate::{Child, ChildKiller, CommandBuilder, ExitStatus, MasterPty, PtyPair, PtySize, PtySystem, Result, SlavePty};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::raw::{c_int, c_ulong, c_void};
use std::os::unix::process::CommandExt;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

#[repr(C)]
struct WinSize {
    rows: u16,
    cols: u16,
    x: u16,
    y: u16,
}

// Neither end may leak into children other than through the stdio we hand them.
#[cfg_attr(any(target_os = "linux", target_os = "android"), link(name = "util"))]
unsafe extern "C" {
    fn openpty(
        master: *mut c_int,
        slave: *mut c_int,
        name: *mut u8,
        termp: *const c_void,
        winp: *const WinSize,
    ) -> c_int;
}

unsafe extern "C" {
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    fn setsid() -> c_int;
    fn tcgetpgrp(fd: c_int) -> c_int;
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod req {
    pub const TIOCSWINSZ: super::c_ulong = 0x5414;
    pub const TIOCGWINSZ: super::c_ulong = 0x5413;
    pub const TIOCSCTTY: super::c_ulong = 0x540E;
}
#[cfg(not(any(target_os = "linux", target_os = "android")))]
mod req {
    pub const TIOCSWINSZ: super::c_ulong = 0x8008_7467;
    pub const TIOCGWINSZ: super::c_ulong = 0x4008_7468;
    pub const TIOCSCTTY: super::c_ulong = 0x2000_7461;
}

const F_SETFD: c_int = 2;
const FD_CLOEXEC: c_int = 1;

fn winsize(size: PtySize) -> WinSize {
    WinSize { rows: size.rows, cols: size.cols, x: size.pixel_width, y: size.pixel_height }
}

#[derive(Default)]
pub struct UnixPtySystem;

impl PtySystem for UnixPtySystem {
    fn openpty(&self, size: PtySize) -> Result<PtyPair> {
        let (mut master, mut slave) = (-1, -1);
        let ws = winsize(size);
        if unsafe { openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &ws) } != 0 {
            return Err(io::Error::last_os_error());
        }
        unsafe {
            fcntl(master, F_SETFD, FD_CLOEXEC);
            fcntl(slave, F_SETFD, FD_CLOEXEC);
        }
        let master = Arc::new(unsafe { File::from_raw_fd(master) });
        let slave = unsafe { File::from_raw_fd(slave) };
        Ok(PtyPair {
            slave: Box::new(UnixSlave { file: slave }),
            master: Box::new(UnixMaster { file: master, writer_taken: Mutex::new(false) }),
        })
    }
}

struct UnixSlave {
    file: File,
}

impl SlavePty for UnixSlave {
    fn spawn_command(&self, cmd: CommandBuilder) -> Result<Box<dyn Child + Send + Sync>> {
        let argv = cmd.argv();
        let Some(program) = argv.first() else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no program to run"));
        };
        let mut command = std::process::Command::new(program);
        if cmd.default_prog {
            // A shell started with a leading dash in argv[0] runs as a login shell.
            let base =
                std::path::Path::new(program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            command.arg0(format!("-{base}"));
        } else {
            command.args(&argv[1..]);
        }
        command.env_clear().envs(&cmd.envs);
        if let Some(dir) = cmd.working_dir() {
            command.current_dir(dir);
        } else if let Some(home) = cmd.envs.get(std::ffi::OsStr::new("HOME")) {
            command.current_dir(home);
        }
        command
            .stdin(Stdio::from(self.file.try_clone()?))
            .stdout(Stdio::from(self.file.try_clone()?))
            .stderr(Stdio::from(self.file.try_clone()?));
        unsafe {
            command.pre_exec(|| {
                // A new session whose controlling terminal is the slave (now fd 0).
                if setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                if ioctl(0, req::TIOCSCTTY, 0 as c_int) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        Ok(Box::new(UnixChild { inner: Arc::new(Mutex::new(child)) }))
    }
}

struct UnixMaster {
    file: Arc<File>,
    writer_taken: Mutex<bool>,
}

impl MasterPty for UnixMaster {
    fn resize(&self, size: PtySize) -> Result<()> {
        let ws = winsize(size);
        if unsafe { ioctl(self.file.as_raw_fd(), req::TIOCSWINSZ, &ws) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn get_size(&self) -> Result<PtySize> {
        let mut ws = WinSize { rows: 0, cols: 0, x: 0, y: 0 };
        if unsafe { ioctl(self.file.as_raw_fd(), req::TIOCGWINSZ, &mut ws) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(PtySize { rows: ws.rows, cols: ws.cols, pixel_width: ws.x, pixel_height: ws.y })
    }

    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>> {
        Ok(Box::new(PtyReader(self.file.try_clone()?)))
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>> {
        let mut taken = self.writer_taken.lock().unwrap_or_else(|e| e.into_inner());
        if *taken {
            return Err(io::Error::other("cannot take writer more than once"));
        }
        *taken = true;
        Ok(Box::new(self.file.try_clone()?))
    }

    fn process_group_leader(&self) -> Option<i32> {
        let pg = unsafe { tcgetpgrp(self.file.as_raw_fd()) };
        if pg > 0 { Some(pg) } else { None }
    }

    fn as_raw_fd(&self) -> Option<RawFd> {
        Some(self.file.as_raw_fd())
    }
}

/// Linux reports EIO on the master once the last slave closes; that is end of output, not an error.
struct PtyReader(File);

impl Read for PtyReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            Err(e) if e.raw_os_error() == Some(5) => Ok(0),
            other => other,
        }
    }
}

#[derive(Debug, Clone)]
struct UnixChild {
    inner: Arc<Mutex<std::process::Child>>,
}

impl ChildKiller for UnixChild {
    fn kill(&mut self) -> io::Result<()> {
        let mut c = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        match c.kill() {
            /// Already gone is fine.
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
            other => other,
        }
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(self.clone())
    }
}

impl Child for UnixChild {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Ok(self.inner.lock().unwrap_or_else(|e| e.into_inner()).try_wait()?.map(ExitStatus::from))
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        // Poll so a killer clone can still lock the child while we wait.
        loop {
            if let Some(s) = self.try_wait()? {
                return Ok(s);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn process_id(&self) -> Option<u32> {
        Some(self.inner.lock().unwrap_or_else(|e| e.into_inner()).id())
    }
}
