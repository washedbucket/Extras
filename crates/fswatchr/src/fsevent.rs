//! macOS: one FSEvents stream per watcher, delivered on a private dispatch queue. Changing the watched paths
//! rebuilds the stream, since FSEvents streams cannot change their paths.

use crate::event::*;
use crate::{Config, Error, EventHandler, RecursiveMode, Result, Watcher, WatcherKind, absolute};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_void};
use std::os::raw::{c_char, c_double};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

type CFRef = *const c_void;

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    description: *const c_void,
}

type Callback = extern "C" fn(
    stream: CFRef,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
);

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeArrayCallBacks: c_void;
    fn CFStringCreateWithCString(alloc: CFRef, s: *const c_char, encoding: u32) -> CFRef;
    fn CFArrayCreate(alloc: CFRef, values: *const CFRef, count: isize, callbacks: *const c_void) -> CFRef;
    fn CFRelease(r: CFRef);
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(
        alloc: CFRef,
        callback: Callback,
        context: *const StreamContext,
        paths: CFRef,
        since: u64,
        latency: c_double,
        flags: u32,
    ) -> CFRef;
    fn FSEventStreamSetDispatchQueue(stream: CFRef, queue: *mut c_void);
    fn FSEventStreamStart(stream: CFRef) -> u8;
    fn FSEventStreamStop(stream: CFRef);
    fn FSEventStreamInvalidate(stream: CFRef);
    fn FSEventStreamRelease(stream: CFRef);
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_release(object: *mut c_void);
}

const UTF8: u32 = 0x0800_0100;
const SINCE_NOW: u64 = u64::MAX;
const NO_DEFER: u32 = 0x2;
const FILE_EVENTS: u32 = 0x10;
const MUST_SCAN: u32 = 0x1;
const CREATED: u32 = 0x100;
const REMOVED: u32 = 0x200;
const INODE_META: u32 = 0x400;
const RENAMED: u32 = 0x800;
const MODIFIED: u32 = 0x1000;
const FINDER_INFO: u32 = 0x2000;
const OWNER: u32 = 0x4000;
const XATTR: u32 = 0x8000;
const IS_DIR: u32 = 0x20000;

/// What the callback sees: the handler and the roots with their modes, to drop events a non-recursive watch must not
/// report.
struct Sink {
    handler: Mutex<Box<dyn EventHandler>>,
    roots: Mutex<HashMap<PathBuf, RecursiveMode>>,
}

pub struct FsEventWatcher {
    sink: Arc<Sink>,
    stream: Option<CFRef>,
    queue: *mut c_void,
}

/// The stream and queue are only touched from the owning thread's methods; FSEvents calls back on its own queue.
unsafe impl Send for FsEventWatcher {}
unsafe impl Sync for FsEventWatcher {}

extern "C" fn callback(
    _stream: CFRef,
    info: *mut c_void,
    count: usize,
    paths: *mut c_void,
    flags: *const u32,
    _ids: *const u64,
) {
    let sink = unsafe { &*(info as *const Sink) };
    let paths = unsafe { std::slice::from_raw_parts(paths as *const *const c_char, count) };
    let flags = unsafe { std::slice::from_raw_parts(flags, count) };
    let roots = sink.roots.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut handler = sink.handler.lock().unwrap_or_else(|e| e.into_inner());
    for (&p, &f) in paths.iter().zip(flags) {
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(unsafe { CStr::from_ptr(p) }.to_bytes()));
        let allowed = roots.iter().any(|(root, mode)| {
            path == *root
                || match mode {
                    RecursiveMode::Recursive => path.starts_with(root),
                    RecursiveMode::NonRecursive => path.parent() == Some(root.as_path()),
                }
        });
        if !allowed {
            continue;
        }
        let dir = f & IS_DIR != 0;
        let mut kinds = Vec::new();
        if f & MUST_SCAN != 0 {
            kinds.push(EventKind::Other);
        }
        if f & CREATED != 0 {
            kinds.push(EventKind::Create(if dir { CreateKind::Folder } else { CreateKind::File }));
        }
        if f & MODIFIED != 0 {
            kinds.push(EventKind::Modify(ModifyKind::Data(DataChange::Content)));
        }
        if f & RENAMED != 0 {
            kinds.push(EventKind::Modify(ModifyKind::Name(RenameMode::Any)));
        }
        if f & (INODE_META | FINDER_INFO | OWNER | XATTR) != 0 {
            kinds.push(EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)));
        }
        if f & REMOVED != 0 {
            kinds.push(EventKind::Remove(if dir { RemoveKind::Folder } else { RemoveKind::File }));
        }
        for kind in kinds {
            handler.handle_event(Ok(Event::new(kind).add_path(path.clone())));
        }
    }
}

impl FsEventWatcher {
    fn stop(&mut self) {
        if let Some(stream) = self.stream.take() {
            unsafe {
                FSEventStreamStop(stream);
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
            }
        }
    }

    fn restart(&mut self) -> Result<()> {
        self.stop();
        let roots: Vec<PathBuf> = self.sink.roots.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
        if roots.is_empty() {
            return Ok(());
        }
        let strings: Vec<CFRef> = roots
            .iter()
            .filter_map(|r| CString::new(r.as_os_str().as_bytes()).ok())
            .map(|c| unsafe { CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8) })
            .collect();
        let array = unsafe {
            CFArrayCreate(std::ptr::null(), strings.as_ptr(), strings.len() as isize, &kCFTypeArrayCallBacks)
        };
        for s in &strings {
            unsafe { CFRelease(*s) };
        }
        let context = StreamContext {
            version: 0,
            info: Arc::as_ptr(&self.sink) as *mut c_void,
            retain: std::ptr::null(),
            release: std::ptr::null(),
            description: std::ptr::null(),
        };
        let stream = unsafe {
            FSEventStreamCreate(std::ptr::null(), callback, &context, array, SINCE_NOW, 0.05, NO_DEFER | FILE_EVENTS)
        };
        unsafe { CFRelease(array) };
        if stream.is_null() {
            return Err(Error::generic("FSEvents could not create a stream"));
        }
        unsafe { FSEventStreamSetDispatchQueue(stream, self.queue) };
        if unsafe { FSEventStreamStart(stream) } == 0 {
            unsafe {
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
            }
            return Err(Error::generic("FSEvents could not start the stream"));
        }
        self.stream = Some(stream);
        Ok(())
    }
}

impl Watcher for FsEventWatcher {
    fn new<F: EventHandler>(handler: F, _config: Config) -> Result<Self> {
        let queue = unsafe { dispatch_queue_create(c"cascade.notify.fsevents".as_ptr(), std::ptr::null()) };
        Ok(FsEventWatcher {
            sink: Arc::new(Sink { handler: Mutex::new(Box::new(handler)), roots: Mutex::new(HashMap::new()) }),
            stream: None,
            queue,
        })
    }

    fn watch(&mut self, path: &Path, mode: RecursiveMode) -> Result<()> {
        let path = absolute(path)?;
        // FSEvents reports resolved paths (/private/var for /var); watch and compare in that form.
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        self.sink.roots.lock().unwrap_or_else(|e| e.into_inner()).insert(path, mode);
        self.restart()
    }

    fn unwatch(&mut self, path: &Path) -> Result<()> {
        let path =
            absolute(path).ok().and_then(|p| std::fs::canonicalize(p).ok()).unwrap_or_else(|| path.to_path_buf());
        if self.sink.roots.lock().unwrap_or_else(|e| e.into_inner()).remove(&path).is_none() {
            return Err(Error::watch_not_found().add_path(path));
        }
        self.restart()
    }

    fn kind() -> WatcherKind {
        WatcherKind::Fsevent
    }
}

impl Drop for FsEventWatcher {
    fn drop(&mut self) {
        self.stop();
        if !self.queue.is_null() {
            unsafe { dispatch_release(self.queue) };
        }
    }
}
