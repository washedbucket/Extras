//! Cascade's own pseudo terminals, mirroring the part of `portable-pty` 0.9 the workspace uses: `native_pty_system`,
//! `PtySystem::openpty`, the master and slave halves, `CommandBuilder` and the spawned `Child`. Unix uses openpty;
//! Windows uses ConPTY. All FFI is our own.
//!
//! Errors are `std::io::Error` instead of `anyhow::Error`; both display the same way for callers that format them.

mod cmd;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod win;

pub use cmd::CommandBuilder;

use std::fmt;
use std::io::{Read, Write};

pub type Error = std::io::Error;
pub type Result<T> = std::result::Result<T, Error>;

/// A terminal size in cells (and pixels, which most programs ignore).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PtySize {
    pub rows: u16,
    pub cols: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

impl Default for PtySize {
    fn default() -> Self {
        PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 }
    }
}

/// How a child ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitStatus {
    code: u32,
    signal: Option<String>,
}

impl ExitStatus {
    pub fn with_exit_code(code: u32) -> ExitStatus {
        ExitStatus { code, signal: None }
    }

    pub fn with_signal(signal: &str) -> ExitStatus {
        ExitStatus { code: 1, signal: Some(signal.to_string()) }
    }

    pub fn success(&self) -> bool {
        self.signal.is_none() && self.code == 0
    }

    pub fn exit_code(&self) -> u32 {
        self.code
    }

    pub fn signal(&self) -> Option<&str> {
        self.signal.as_deref()
    }
}

impl From<std::process::ExitStatus> for ExitStatus {
    fn from(s: std::process::ExitStatus) -> ExitStatus {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(sig) = s.signal() {
                return ExitStatus::with_signal(&format!("Signal {sig}"));
            }
        }
        ExitStatus::with_exit_code(s.code().unwrap_or(1) as u32)
    }
}

impl fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.signal {
            Some(s) => write!(f, "Terminated by {s}"),
            None => write!(f, "Exited with code {}", self.code),
        }
    }
}

/// Stops a child.
pub trait ChildKiller: fmt::Debug + Send {
    fn kill(&mut self) -> std::io::Result<()>;
    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync>;
}

/// A process started in a pseudo terminal.
pub trait Child: ChildKiller + fmt::Debug + Send {
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>>;
    fn wait(&mut self) -> std::io::Result<ExitStatus>;
    fn process_id(&self) -> Option<u32>;
    #[cfg(windows)]
    fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle>;
}

/// The controlling side: read what the program writes, write what the user types, resize.
pub trait MasterPty: Send {
    fn resize(&self, size: PtySize) -> Result<()>;
    fn get_size(&self) -> Result<PtySize>;
    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>>;
    fn take_writer(&self) -> Result<Box<dyn Write + Send>>;
    #[cfg(unix)]
    fn process_group_leader(&self) -> Option<i32>;
    #[cfg(unix)]
    fn as_raw_fd(&self) -> Option<std::os::fd::RawFd>;
}

/// The program's side: spawn commands with it as their terminal.
pub trait SlavePty {
    fn spawn_command(&self, cmd: CommandBuilder) -> Result<Box<dyn Child + Send + Sync>>;
}

pub struct PtyPair {
    /// The slave goes first so it is dropped before the master, as in portable-pty.
    pub slave: Box<dyn SlavePty + Send>,
    pub master: Box<dyn MasterPty + Send>,
}

/// Opens pseudo terminals.
pub trait PtySystem {
    fn openpty(&self, size: PtySize) -> Result<PtyPair>;
}

#[cfg(unix)]
pub type NativePtySystem = unix::UnixPtySystem;
#[cfg(windows)]
pub type NativePtySystem = win::ConPtySystem;

pub fn native_pty_system() -> Box<dyn PtySystem + Send> {
    Box::<NativePtySystem>::default()
}
