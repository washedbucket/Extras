//! Linux: one inotify descriptor read by a background thread. Recursive watches add a watch per directory, and new
//! directories inside a recursive watch get their own watch as they appear.

use crate::event::*;
use crate::{Config, Error, ErrorKind, EventHandler, RecursiveMode, Result, Watcher, WatcherKind, absolute};
use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::os::raw::{c_char, c_int, c_ulong, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
    fn inotify_rm_watch(fd: c_int, wd: c_int) -> c_int;
    fn poll(fds: *mut PollFd, n: c_ulong, timeout: c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn pipe(fds: *mut c_int) -> c_int;
    fn close(fd: c_int) -> c_int;
}

const IN_MODIFY: u32 = 0x2;
const IN_ATTRIB: u32 = 0x4;
const IN_CLOSE_WRITE: u32 = 0x8;
const IN_MOVED_FROM: u32 = 0x40;
const IN_MOVED_TO: u32 = 0x80;
const IN_CREATE: u32 = 0x100;
const IN_DELETE: u32 = 0x200;
const IN_DELETE_SELF: u32 = 0x400;
const IN_MOVE_SELF: u32 = 0x800;
const IN_Q_OVERFLOW: u32 = 0x4000;
const IN_IGNORED: u32 = 0x8000;
const IN_ISDIR: u32 = 0x4000_0000;
const MASK: u32 = IN_MODIFY
    | IN_ATTRIB
    | IN_CLOSE_WRITE
    | IN_MOVED_FROM
    | IN_MOVED_TO
    | IN_CREATE
    | IN_DELETE
    | IN_DELETE_SELF
    | IN_MOVE_SELF;
const ENOSPC: i32 = 28;

#[derive(Default)]
struct State {
    /// Watch descriptor to the directory or file it covers and whether new subdirectories join it.
    watches: HashMap<c_int, (PathBuf, bool)>,
    by_path: HashMap<PathBuf, c_int>,
    roots: HashMap<PathBuf, RecursiveMode>,
}

struct Shared {
    fd: c_int,
    state: Mutex<State>,
}

impl Shared {
    fn add_one(&self, st: &mut State, path: &Path, recursive: bool) -> Result<()> {
        let c =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::generic("the path contains a NUL byte"))?;
        let wd = unsafe { inotify_add_watch(self.fd, c.as_ptr(), MASK) };
        if wd < 0 {
            let e = std::io::Error::last_os_error();
            return Err(if e.raw_os_error() == Some(ENOSPC) {
                Error::new(ErrorKind::MaxFilesWatch)
            } else {
                Error::io(e)
            }
            .add_path(path.to_path_buf()));
        }
        st.watches.insert(wd, (path.to_path_buf(), recursive));
        st.by_path.insert(path.to_path_buf(), wd);
        Ok(())
    }

    /// Adds `path` and, when recursive, every directory below it (symlinked directories are not followed).
    fn add_tree(&self, st: &mut State, path: &Path, recursive: bool) -> Result<()> {
        self.add_one(st, path, recursive)?;
        if recursive && path.is_dir() {
            let mut stack = vec![path.to_path_buf()];
            while let Some(dir) = stack.pop() {
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                for entry in entries.flatten() {
                    if entry.file_type().is_ok_and(|t| t.is_dir()) {
                        let p = entry.path();
                        // A directory may vanish between listing and watching; skip it then.
                        if self.add_one(st, &p, true).is_ok() {
                            stack.push(p);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub struct INotifyWatcher {
    shared: Arc<Shared>,
    stop: c_int,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watcher for INotifyWatcher {
    fn new<F: EventHandler>(mut handler: F, _config: Config) -> Result<Self> {
        // IN_NONBLOCK | IN_CLOEXEC
        let fd = unsafe { inotify_init1(0o4000 | 0o2000000) };
        if fd < 0 {
            return Err(Error::io(std::io::Error::last_os_error()));
        }
        let mut fds = [0 as c_int; 2];
        if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
            unsafe { close(fd) };
            return Err(Error::io(std::io::Error::last_os_error()));
        }
        let shared = Arc::new(Shared { fd, state: Mutex::new(State::default()) });
        let reader = shared.clone();
        let stop_read = fds[0];
        let thread = std::thread::Builder::new().name("notify-inotify".into()).spawn(move || {
            run(&reader, stop_read, &mut handler);
            unsafe { close(stop_read) };
        })?;
        Ok(INotifyWatcher { shared, stop: fds[1], thread: Some(thread) })
    }

    fn watch(&mut self, path: &Path, mode: RecursiveMode) -> Result<()> {
        let path = absolute(path)?;
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        self.shared.add_tree(&mut st, &path, mode.is_recursive())?;
        st.roots.insert(path, mode);
        Ok(())
    }

    fn unwatch(&mut self, path: &Path) -> Result<()> {
        let path = absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let mut st = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mode) = st.roots.remove(&path) else { return Err(Error::watch_not_found().add_path(path)) };
        let doomed: Vec<(PathBuf, c_int)> = st
            .by_path
            .iter()
            .filter(|(p, _)| **p == path || (mode.is_recursive() && p.starts_with(&path)))
            .map(|(p, w)| (p.clone(), *w))
            .collect();
        for (p, wd) in doomed {
            // Keep watches another root still needs.
            if st.roots.iter().any(|(r, m)| p == *r || (m.is_recursive() && p.starts_with(r))) {
                continue;
            }
            unsafe { inotify_rm_watch(self.shared.fd, wd) };
            st.by_path.remove(&p);
            st.watches.remove(&wd);
        }
        Ok(())
    }

    fn kind() -> WatcherKind {
        WatcherKind::Inotify
    }
}

impl Drop for INotifyWatcher {
    fn drop(&mut self) {
        let b = 1u8;
        unsafe { write(self.stop, (&b as *const u8).cast(), 1) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            close(self.stop);
            close(self.shared.fd);
        }
    }
}

fn run(shared: &Shared, stop: c_int, handler: &mut dyn EventHandler) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let mut fds = [PollFd { fd: shared.fd, events: 1, revents: 0 }, PollFd { fd: stop, events: 1, revents: 0 }];
        let n = unsafe { poll(fds.as_mut_ptr(), 2, -1) };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if fds[1].revents != 0 {
            return;
        }
        if fds[0].revents == 0 {
            continue;
        }
        let got = unsafe { read(shared.fd, buf.as_mut_ptr().cast(), buf.len()) };
        if got <= 0 {
            continue;
        }
        let mut at = 0usize;
        let got = got as usize;
        while at + 16 <= got {
            let wd = i32::from_ne_bytes(buf[at..at + 4].try_into().unwrap());
            let mask = u32::from_ne_bytes(buf[at + 4..at + 8].try_into().unwrap());
            let cookie = u32::from_ne_bytes(buf[at + 8..at + 12].try_into().unwrap());
            let len = u32::from_ne_bytes(buf[at + 12..at + 16].try_into().unwrap()) as usize;
            let name_bytes = &buf[at + 16..(at + 16 + len).min(got)];
            let name = &name_bytes[..name_bytes.iter().position(|b| *b == 0).unwrap_or(name_bytes.len())];
            at += 16 + len;
            if mask & IN_Q_OVERFLOW != 0 {
                handler.handle_event(Ok(Event::new(EventKind::Other)));
                continue;
            }
            let path = {
                let mut st = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                if mask & IN_IGNORED != 0 {
                    if let Some((p, _)) = st.watches.remove(&wd) {
                        st.by_path.remove(&p);
                    }
                    continue;
                }
                let Some((dir, recursive)) = st.watches.get(&wd).cloned() else { continue };
                let path = if name.is_empty() { dir } else { dir.join(OsStr::from_bytes(name)) };
                // A new directory in a recursive watch is watched too, with whatever already landed inside it.
                if recursive && mask & IN_ISDIR != 0 && mask & (IN_CREATE | IN_MOVED_TO) != 0 {
                    let _ = shared.add_tree(&mut st, &path, true);
                }
                path
            };
            let is_dir = mask & IN_ISDIR != 0;
            let kind = if mask & IN_CREATE != 0 {
                EventKind::Create(if is_dir { CreateKind::Folder } else { CreateKind::File })
            } else if mask & (IN_DELETE | IN_DELETE_SELF) != 0 {
                EventKind::Remove(if is_dir { RemoveKind::Folder } else { RemoveKind::File })
            } else if mask & IN_MOVED_FROM != 0 {
                EventKind::Modify(ModifyKind::Name(RenameMode::From))
            } else if mask & IN_MOVED_TO != 0 {
                EventKind::Modify(ModifyKind::Name(RenameMode::To))
            } else if mask & IN_MOVE_SELF != 0 {
                EventKind::Modify(ModifyKind::Name(RenameMode::From))
            } else if mask & IN_MODIFY != 0 {
                EventKind::Modify(ModifyKind::Data(DataChange::Any))
            } else if mask & IN_ATTRIB != 0 {
                EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any))
            } else if mask & IN_CLOSE_WRITE != 0 {
                EventKind::Access(AccessKind::Close(AccessMode::Write))
            } else {
                EventKind::Other
            };
            let mut event = Event::new(kind).add_path(path);
            if cookie != 0 {
                event = event.set_tracker(cookie as usize);
            }
            handler.handle_event(Ok(event));
        }
    }
}
