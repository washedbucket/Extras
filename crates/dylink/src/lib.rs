//! Load a shared library and look up symbols: `Library::new`, `Library::get`, `Symbol`.
//! Raw platform calls are declared here; no outside crate is involved.

use std::ffi::{CStr, OsStr};
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;

#[derive(Debug)]
pub enum Error {
    /// The platform loader refused; the text is its own message.
    Load(String),
    /// A name handed to `get` held an interior NUL or was not NUL-terminated and could not be fixed up.
    BadName,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Load(m) => f.write_str(m),
            Error::BadName => f.write_str("invalid symbol name"),
        }
    }
}
impl std::error::Error for Error {}

pub struct Library(*mut core::ffi::c_void);

/// SAFETY: a loaded module handle is a process-wide token; the platform loaders are thread-safe.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl fmt::Debug for Library {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Library({:p})", self.0)
    }
}

/// A symbol borrowed from a [`Library`]; it dereferences to the function pointer or static type `T`.
pub struct Symbol<'lib, T> {
    ptr: T,
    _lib: PhantomData<&'lib Library>,
}

impl<T> Deref for Symbol<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.ptr
    }
}

#[cfg(windows)]
mod sys {
    use super::*;
    use std::os::windows::ffi::OsStrExt;

    unsafe extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut core::ffi::c_void;
        fn GetProcAddress(module: *mut core::ffi::c_void, name: *const u8) -> *mut core::ffi::c_void;
        fn FreeLibrary(module: *mut core::ffi::c_void) -> i32;
        fn GetLastError() -> u32;
    }

    pub unsafe fn open(name: &OsStr) -> Result<*mut core::ffi::c_void, Error> {
        let wide: Vec<u16> = name.encode_wide().chain(Some(0)).collect();
        let h = unsafe { LoadLibraryW(wide.as_ptr()) };
        if h.is_null() {
            Err(Error::Load(format!("LoadLibraryW failed (error {})", unsafe { GetLastError() })))
        } else {
            Ok(h)
        }
    }
    pub unsafe fn sym(h: *mut core::ffi::c_void, name: &CStr) -> Result<*mut core::ffi::c_void, Error> {
        let p = unsafe { GetProcAddress(h, name.as_ptr().cast()) };
        if p.is_null() {
            Err(Error::Load(format!("GetProcAddress failed (error {})", unsafe { GetLastError() })))
        } else {
            Ok(p)
        }
    }
    pub unsafe fn close(h: *mut core::ffi::c_void) {
        unsafe { FreeLibrary(h) };
    }
}

#[cfg(unix)]
mod sys {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[cfg_attr(any(target_os = "linux", target_os = "android"), link(name = "dl"))]
    unsafe extern "C" {
        fn dlopen(name: *const core::ffi::c_char, flags: i32) -> *mut core::ffi::c_void;
        fn dlsym(h: *mut core::ffi::c_void, name: *const core::ffi::c_char) -> *mut core::ffi::c_void;
        fn dlclose(h: *mut core::ffi::c_void) -> i32;
        fn dlerror() -> *const core::ffi::c_char;
    }
    const RTLD_NOW: i32 = 2;

    unsafe fn last_error() -> Error {
        let e = unsafe { dlerror() };
        Error::Load(if e.is_null() {
            "unknown loader error".into()
        } else {
            unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
        })
    }

    pub unsafe fn open(name: &OsStr) -> Result<*mut core::ffi::c_void, Error> {
        let c = std::ffi::CString::new(name.as_bytes()).map_err(|_| Error::BadName)?;
        let h = unsafe { dlopen(c.as_ptr(), RTLD_NOW) };
        if h.is_null() { Err(unsafe { last_error() }) } else { Ok(h) }
    }
    pub unsafe fn sym(h: *mut core::ffi::c_void, name: &CStr) -> Result<*mut core::ffi::c_void, Error> {
        unsafe { dlerror() };
        let p = unsafe { dlsym(h, name.as_ptr()) };
        if p.is_null() { Err(unsafe { last_error() }) } else { Ok(p) }
    }
    pub unsafe fn close(h: *mut core::ffi::c_void) {
        unsafe { dlclose(h) };
    }
}

impl Library {
    /// Safety:
    /// Loading runs the library's initialisers, which may do anything.
    ///
    /// # Safety
    ///
    /// Loading a library runs its initialization code, which must be trusted.
    pub unsafe fn new<P: AsRef<OsStr>>(path: P) -> Result<Library, Error> {
        unsafe { sys::open(path.as_ref()) }.map(Library)
    }

    /// Safety:
    /// `T` must match the real type of the symbol, normally an `unsafe extern "C" fn(..)` pointer.
    ///
    /// # Safety
    ///
    /// `T` must be the real type of the symbol and must not outlive the library.
    pub unsafe fn get<T>(&self, name: &[u8]) -> Result<Symbol<'_, T>, Error> {
        assert_eq!(size_of::<T>(), size_of::<*mut core::ffi::c_void>(), "a symbol type must be pointer-sized");
        let cname = CStr::from_bytes_until_nul(name).map_err(|_| Error::BadName)?;
        let p = unsafe { sys::sym(self.0, cname) }?;
        // SAFETY: T is pointer-sized (asserted) and the caller vouches for its meaning.
        Ok(Symbol { ptr: unsafe { core::mem::transmute_copy::<*mut core::ffi::c_void, T>(&p) }, _lib: PhantomData })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { sys::close(self.0) }
    }
}
