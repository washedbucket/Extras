//! Windows: a thread per watched directory blocked in ReadDirectoryChangesW. Watching a file watches its folder and
//! keeps only that file's events. Unwatching cancels the thread's pending read and closes the handle.

use crate::event::*;
use crate::{Config, Error, EventHandler, RecursiveMode, Result, Watcher, WatcherKind, absolute};
use std::collections::HashMap;
use std::ffi::c_void;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type Handle = *mut c_void;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn ReadDirectoryChangesW(
        dir: Handle,
        buffer: *mut c_void,
        length: u32,
        subtree: i32,
        filter: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
        routine: *mut c_void,
    ) -> i32;
    fn CancelSynchronousIo(thread: Handle) -> i32;
    fn CloseHandle(h: Handle) -> i32;
}

const FILE_LIST_DIRECTORY: u32 = 0x1;
const SHARE_ALL: u32 = 0x7;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const INVALID: Handle = -1isize as Handle;
/// names, dirs, attributes, size, last write, creation
const FILTER: u32 = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x40;

struct Watch {
    handle: usize,
    stopped: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Watch {
    fn stop(mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            use std::os::windows::io::AsRawHandle;
            // The read is synchronous; cancel it on its thread until the thread notices the stop flag.
            while !t.is_finished() {
                unsafe { CancelSynchronousIo(t.as_raw_handle()) };
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let _ = t.join();
        }
        unsafe { CloseHandle(self.handle as Handle) };
    }
}

pub struct ReadDirectoryChangesWatcher {
    handler: Arc<Mutex<Box<dyn EventHandler>>>,
    watches: HashMap<PathBuf, Watch>,
}

impl Watcher for ReadDirectoryChangesWatcher {
    fn new<F: EventHandler>(handler: F, _config: Config) -> Result<Self> {
        Ok(ReadDirectoryChangesWatcher { handler: Arc::new(Mutex::new(Box::new(handler))), watches: HashMap::new() })
    }

    fn watch(&mut self, path: &Path, mode: RecursiveMode) -> Result<()> {
        let path = absolute(path)?;
        if let Some(old) = self.watches.remove(&path) {
            old.stop();
        }
        let (dir, only, subtree) = if path.is_dir() {
            (path.clone(), None, mode.is_recursive())
        } else {
            (path.parent().map(Path::to_path_buf).unwrap_or_else(|| path.clone()), Some(path.clone()), false)
        };
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY,
                SHARE_ALL,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID {
            return Err(Error::io(std::io::Error::last_os_error()).add_path(path));
        }
        let stopped = Arc::new(AtomicBool::new(false));
        let (flag, handler, raw) = (stopped.clone(), self.handler.clone(), handle as usize);
        let thread = std::thread::Builder::new()
            .name("notify-windows".into())
            .spawn(move || run(raw, &dir, only, subtree, &flag, &handler))?;
        self.watches.insert(path, Watch { handle: raw, stopped, thread: Some(thread) });
        Ok(())
    }

    fn unwatch(&mut self, path: &Path) -> Result<()> {
        let path = absolute(path).unwrap_or_else(|_| path.to_path_buf());
        match self.watches.remove(&path) {
            Some(w) => {
                w.stop();
                Ok(())
            }
            None => Err(Error::watch_not_found().add_path(path)),
        }
    }

    fn kind() -> WatcherKind {
        WatcherKind::ReadDirectoryChangesWatcher
    }
}

impl Drop for ReadDirectoryChangesWatcher {
    fn drop(&mut self) {
        for (_, w) in self.watches.drain() {
            w.stop();
        }
    }
}

fn run(
    handle: usize,
    dir: &Path,
    only: Option<PathBuf>,
    subtree: bool,
    stopped: &AtomicBool,
    handler: &Mutex<Box<dyn EventHandler>>,
) {
    // DWORD-aligned buffer, as the API requires.
    let mut buf = vec![0u32; 16 * 1024];
    while !stopped.load(Ordering::SeqCst) {
        let mut returned = 0u32;
        let ok = unsafe {
            ReadDirectoryChangesW(
                handle as Handle,
                buf.as_mut_ptr().cast(),
                (buf.len() * 4) as u32,
                subtree as i32,
                FILTER,
                &mut returned,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            if !stopped.load(Ordering::SeqCst) {
                let e = std::io::Error::last_os_error();
                handler
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .handle_event(Err(Error::io(e).add_path(dir.to_path_buf())));
            }
            return;
        }
        if returned == 0 {
            // The buffer overflowed and the changes were lost.
            handler
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .handle_event(Ok(Event::new(EventKind::Other).add_path(dir.to_path_buf())));
            continue;
        }
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), returned as usize) };
        let mut at = 0usize;
        loop {
            if at + 12 > bytes.len() {
                break;
            }
            let next = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            let action = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap());
            let len = u32::from_le_bytes(bytes[at + 8..at + 12].try_into().unwrap()) as usize;
            let name: Vec<u16> = bytes[at + 12..(at + 12 + len).min(bytes.len())]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let path = dir.join(std::ffi::OsString::from_wide(&name));
            if only.as_ref().is_none_or(|o| *o == path) {
                let kind = match action {
                    1 => EventKind::Create(CreateKind::Any),
                    2 => EventKind::Remove(RemoveKind::Any),
                    3 => EventKind::Modify(ModifyKind::Any),
                    4 => EventKind::Modify(ModifyKind::Name(RenameMode::From)),
                    5 => EventKind::Modify(ModifyKind::Name(RenameMode::To)),
                    _ => EventKind::Other,
                };
                handler.lock().unwrap_or_else(|e| e.into_inner()).handle_event(Ok(Event::new(kind).add_path(path)));
            }
            if next == 0 {
                break;
            }
            at += next;
        }
    }
}
