//! Read-only mapping of a whole file. Current limit: read-only and whole-file only (no offsets, no writable or anonymous
//! maps), add them when a caller needs more than weights and data files.

use std::fs::File;
use std::io;
use std::ops::Deref;

pub struct Mmap {
    ptr: *const u8,
    len: usize,
}

/// SAFETY: the mapping is read-only memory owned by this value until drop.
unsafe impl Send for Mmap {}
unsafe impl Sync for Mmap {}

#[derive(Default, Clone, Copy)]
pub struct MmapOptions;

impl MmapOptions {
    pub fn new() -> Self {
        MmapOptions
    }
    /// Safety:
    /// Another process truncating or rewriting the file while it is mapped is undefined behaviour.
    ///
    /// # Safety
    ///
    /// The file must not be changed by anyone else while the mapping lives.
    pub unsafe fn map(&self, file: &File) -> io::Result<Mmap> {
        unsafe { Mmap::map(file) }
    }
}

impl Deref for Mmap {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        if self.len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(self.ptr, self.len) } }
    }
}

impl AsRef<[u8]> for Mmap {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl std::fmt::Debug for Mmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Mmap {{ len: {} }}", self.len)
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use core::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    unsafe extern "system" {
        fn CreateFileMappingW(
            file: *mut c_void,
            attrs: *mut c_void,
            protect: u32,
            hi: u32,
            lo: u32,
            name: *const u16,
        ) -> *mut c_void;
        fn MapViewOfFile(mapping: *mut c_void, access: u32, hi: u32, lo: u32, bytes: usize) -> *mut c_void;
        fn UnmapViewOfFile(base: *const c_void) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }
    const PAGE_READONLY: u32 = 2;
    const FILE_MAP_READ: u32 = 4;

    pub fn map(file: &File) -> io::Result<Mmap> {
        let len = file.metadata()?.len() as usize;
        if len == 0 {
            return Ok(Mmap { ptr: core::ptr::NonNull::dangling().as_ptr(), len: 0 });
        }
        unsafe {
            let mapping = CreateFileMappingW(
                file.as_raw_handle().cast(),
                core::ptr::null_mut(),
                PAGE_READONLY,
                0,
                0,
                core::ptr::null(),
            );
            if mapping.is_null() {
                return Err(io::Error::last_os_error());
            }
            let view = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0);
            let err = io::Error::last_os_error();
            // The view keeps the mapping object alive, so the handle can go straight away.
            CloseHandle(mapping);
            if view.is_null() {
                return Err(err);
            }
            Ok(Mmap { ptr: view.cast(), len })
        }
    }
    pub fn unmap(m: &mut Mmap) {
        if m.len != 0 {
            unsafe { UnmapViewOfFile(m.ptr.cast()) };
        }
    }
}

#[cfg(unix)]
mod sys {
    use super::*;
    use core::ffi::{c_int, c_void};
    use std::os::unix::io::AsRawFd;

    unsafe extern "C" {
        fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
        pub fn madvise(addr: *mut c_void, len: usize, advice: c_int) -> c_int;
        fn sysconf(name: c_int) -> isize;
    }
    const PROT_READ: c_int = 1;
    const MAP_SHARED: c_int = 1;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SC_PAGESIZE: c_int = 30;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const SC_PAGESIZE: c_int = 29;

    pub fn page() -> usize {
        unsafe { sysconf(SC_PAGESIZE) }.max(4096) as usize
    }

    pub fn map(file: &File) -> io::Result<Mmap> {
        let len = file.metadata()?.len() as usize;
        if len == 0 {
            return Ok(Mmap { ptr: core::ptr::NonNull::dangling().as_ptr(), len: 0 });
        }
        let p = unsafe { mmap(core::ptr::null_mut(), len, PROT_READ, MAP_SHARED, file.as_raw_fd(), 0) };
        if p as isize == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(Mmap { ptr: p.cast(), len })
    }
    pub fn unmap(m: &mut Mmap) {
        if m.len != 0 {
            unsafe { munmap(m.ptr as *mut c_void, m.len) };
        }
    }
}

impl Mmap {
    /// Safety:
    /// Another process truncating or rewriting the file while it is mapped is undefined behaviour.
    ///
    /// # Safety
    ///
    /// The file must not be changed by anyone else while the mapping lives.
    pub unsafe fn map(file: &File) -> io::Result<Mmap> {
        sys::map(file)
    }
}

impl Drop for Mmap {
    fn drop(&mut self) {
        sys::unmap(self)
    }
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
pub enum Advice {
    Normal = 0,
    Random = 1,
    Sequential = 2,
    WillNeed = 3,
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug)]
pub enum UncheckedAdvice {
    DontNeed = 4,
}

#[cfg(unix)]
impl Mmap {
    fn advise_raw(&self, advice: i32, offset: usize, len: usize) -> io::Result<()> {
        if offset.checked_add(len).is_none_or(|end| end > self.len) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "advice range is outside the map"));
        }
        // madvise wants a page-aligned start: round down and grow the length by the same amount.
        let start = (self.ptr as usize + offset) & !(sys::page() - 1);
        let length = self.ptr as usize + offset + len - start;
        if unsafe { sys::madvise(start as *mut _, length, advice) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub fn advise_range(&self, advice: Advice, offset: usize, len: usize) -> io::Result<()> {
        self.advise_raw(advice as i32, offset, len)
    }

    /// Safety:
    /// Advice such as `DontNeed` can change what later reads see on writable maps; on this read-only map it cannot.
    pub unsafe fn unchecked_advise_range(&self, advice: UncheckedAdvice, offset: usize, len: usize) -> io::Result<()> {
        self.advise_raw(advice as i32, offset, len)
    }
}
