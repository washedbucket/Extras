//! Cascade's own file watching, mirroring the part of `notify` 8 the workspace uses: `recommended_watcher`, the
//! `Watcher` trait, `RecursiveMode` and the `Event`/`EventKind` model. Linux uses inotify, macOS FSEvents and
//! Windows ReadDirectoryChangesW, all through our own FFI. Events arrive on a background thread.

pub mod event;
// Also built under test, so its test runs on every system.
#[cfg(any(
    test,
    not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios", windows))
))]
mod poll;

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod fsevent;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod inotify;
#[cfg(windows)]
mod windows;

pub use event::{Event, EventKind};

#[cfg(any(target_os = "linux", target_os = "android"))]
pub use inotify::INotifyWatcher;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub type RecommendedWatcher = INotifyWatcher;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub use fsevent::FsEventWatcher;
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub type RecommendedWatcher = FsEventWatcher;
#[cfg(windows)]
pub use windows::ReadDirectoryChangesWatcher;
#[cfg(windows)]
pub type RecommendedWatcher = ReadDirectoryChangesWatcher;
/// Systems without a native backend here (the BSDs) compare snapshots instead.
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios", windows)))]
pub type RecommendedWatcher = PollWatcher;
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios", windows)))]
pub use poll::PollWatcher;

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Whether a watch covers subdirectories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecursiveMode {
    Recursive,
    NonRecursive,
}

impl RecursiveMode {
    pub fn is_recursive(&self) -> bool {
        *self == RecursiveMode::Recursive
    }
}

/// Watcher settings. The native backends ignore the poll interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Config {
    poll_interval: Option<Duration>,
    compare_contents: bool,
    follow_symlinks: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { poll_interval: Some(Duration::from_secs(30)), compare_contents: false, follow_symlinks: true }
    }
}

impl Config {
    pub fn with_poll_interval(mut self, d: Duration) -> Self {
        self.poll_interval = Some(d);
        self
    }

    pub fn with_manual_polling(mut self) -> Self {
        self.poll_interval = None;
        self
    }

    pub fn with_compare_contents(mut self, on: bool) -> Self {
        self.compare_contents = on;
        self
    }

    pub fn with_follow_symlinks(mut self, on: bool) -> Self {
        self.follow_symlinks = on;
        self
    }

    pub fn poll_interval(&self) -> Option<Duration> {
        self.poll_interval
    }

    pub fn follow_symlinks(&self) -> bool {
        self.follow_symlinks
    }
}

#[derive(Debug)]
pub enum ErrorKind {
    Generic(String),
    Io(std::io::Error),
    PathNotFound,
    WatchNotFound,
    InvalidConfig(Config),
    MaxFilesWatch,
}

#[derive(Debug)]
pub struct Error {
    pub kind: ErrorKind,
    pub paths: Vec<PathBuf>,
}

impl Error {
    pub fn new(kind: ErrorKind) -> Error {
        Error { kind, paths: Vec::new() }
    }

    pub fn generic(message: &str) -> Error {
        Error::new(ErrorKind::Generic(message.to_string()))
    }

    pub fn io(e: std::io::Error) -> Error {
        Error::new(ErrorKind::Io(e))
    }

    pub fn path_not_found() -> Error {
        Error::new(ErrorKind::PathNotFound)
    }

    pub fn watch_not_found() -> Error {
        Error::new(ErrorKind::WatchNotFound)
    }

    pub fn add_path(mut self, path: PathBuf) -> Error {
        self.paths.push(path);
        self
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match &self.kind {
            ErrorKind::Generic(m) => m.clone(),
            ErrorKind::Io(e) => e.to_string(),
            ErrorKind::PathNotFound => "No path was found.".into(),
            ErrorKind::WatchNotFound => "No watch was found.".into(),
            ErrorKind::InvalidConfig(c) => format!("Invalid configuration: {c:?}"),
            ErrorKind::MaxFilesWatch => "OS file watch limit reached.".into(),
        };
        if self.paths.is_empty() { f.write_str(&what) } else { write!(f, "{what} about {:?}", self.paths) }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            ErrorKind::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Error {
        Error::io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Receives events from a watcher.
pub trait EventHandler: Send + 'static {
    fn handle_event(&mut self, event: Result<Event>);
}

impl<F: FnMut(Result<Event>) + Send + 'static> EventHandler for F {
    fn handle_event(&mut self, event: Result<Event>) {
        self(event)
    }
}

impl EventHandler for std::sync::mpsc::Sender<Result<Event>> {
    fn handle_event(&mut self, event: Result<Event>) {
        let _ = self.send(event);
    }
}

/// A file watcher.
pub trait Watcher {
    fn new<F: EventHandler>(event_handler: F, config: Config) -> Result<Self>
    where
        Self: Sized;
    fn watch(&mut self, path: &Path, recursive_mode: RecursiveMode) -> Result<()>;
    fn unwatch(&mut self, path: &Path) -> Result<()>;
    fn configure(&mut self, _option: Config) -> Result<bool> {
        Ok(false)
    }
    fn kind() -> WatcherKind
    where
        Self: Sized;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WatcherKind {
    Inotify,
    Fsevent,
    Kqueue,
    PollWatcher,
    ReadDirectoryChangesWatcher,
    NullWatcher,
}

/// The best watcher for this platform.
pub fn recommended_watcher<F: EventHandler>(event_handler: F) -> Result<RecommendedWatcher> {
    RecommendedWatcher::new(event_handler, Config::default())
}

/// Makes a path absolute against the current directory, as the real watchers report absolute paths.
pub(crate) fn absolute(path: &Path) -> Result<PathBuf> {
    if !path.exists() {
        return Err(Error::path_not_found().add_path(path.to_path_buf()));
    }
    Ok(if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir()?.join(path) })
}
