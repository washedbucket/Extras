//! What the two Direct3D backends share on Windows: loading DLLs, calling COM methods through their vtables, DXGI
//! adapter enumeration and the HLSL compiler (`D3DCompile` from d3dcompiler_47.dll). Nothing is linked at build time
//! besides kernel32; every other library is loaded when an instance is created, so a machine without it just has no
//! such adapter.
//!
//! COM objects are called through `call!(object, INDEX, fn(args) -> ret, values...)`. The indices are positions in the
//! interface's vtable (IUnknown first); the constants next to each backend are checked against the Windows headers by
//! the script that is described in the README.

use std::ffi::{CString, c_char, c_void};

use crate::types::*;

pub type Hresult = i32;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

pub const IID_IDXGIFACTORY1: Guid = Guid(0x770aae78, 0xf26f, 0x4dba, [0xa8, 0x29, 0x25, 0x3c, 0x83, 0xd1, 0xb3, 0x87]);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryA(name: *const c_char) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    pub fn CreateEventA(attrs: *const c_void, manual: i32, initial: i32, name: *const c_char) -> *mut c_void;
    pub fn WaitForSingleObject(handle: *mut c_void, ms: u32) -> u32;
    pub fn CloseHandle(handle: *mut c_void) -> i32;
}

pub const WAIT_OBJECT_0: u32 = 0;
pub const WAIT_TIMEOUT: u32 = 258;

/// A function from a DLL, or None when the DLL or the function is missing.
pub fn load<F: Copy>(dll: &str, name: &str) -> Option<F> {
    assert_eq!(std::mem::size_of::<F>(), std::mem::size_of::<usize>());
    let (d, n) = (CString::new(dll).ok()?, CString::new(name).ok()?);
    unsafe {
        let lib = LoadLibraryA(d.as_ptr());
        if lib.is_null() {
            return None;
        }
        let f = GetProcAddress(lib, n.as_ptr());
        if f.is_null() { None } else { Some(std::mem::transmute_copy::<*mut c_void, F>(&f)) }
    }
}

/// The function at position `index` of the object's vtable.
///
/// Safety:
/// `obj` must be a live COM object that has at least `index + 1` methods and `F` must be that method's signature.
pub unsafe fn slot<F: Copy>(obj: *mut c_void, index: usize) -> F {
    unsafe {
        let vtbl = *(obj as *const *const usize);
        std::mem::transmute_copy::<usize, F>(&*vtbl.add(index))
    }
}

// Calls a COM method: `call!(object, INDEX, fn(A, B) -> R, a, b)`.
#[macro_export]
macro_rules! call {
    ($obj:expr, $idx:expr, fn($($t:ty),* $(,)?) -> $r:ty $(, $a:expr)* $(,)?) => {{
        let o = $obj as *mut ::std::ffi::c_void;
        let f: unsafe extern "system" fn(*mut ::std::ffi::c_void $(, $t)*) -> $r = $crate::com::slot(o, $idx);
        f(o $(, $a)*)
    }};
}

pub const IUNKNOWN_ADDREF: usize = 1;
pub const IUNKNOWN_RELEASE: usize = 2;

/// An owned COM reference: released when dropped.
pub struct Obj(pub *mut c_void);

unsafe impl Send for Obj {}
unsafe impl Sync for Obj {}

impl Obj {
    pub fn get(&self) -> *mut c_void {
        self.0
    }
}

impl Clone for Obj {
    fn clone(&self) -> Obj {
        unsafe { call!(self.0, IUNKNOWN_ADDREF, fn() -> u32) };
        Obj(self.0)
    }
}

impl Drop for Obj {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { call!(self.0, IUNKNOWN_RELEASE, fn() -> u32) };
        }
    }
}

pub fn failed(hr: Hresult) -> bool {
    hr < 0
}

/// Maps a failed HRESULT to the error WebGPU wants: running out of memory is its own kind.
pub fn error(what: &str, hr: Hresult) -> Error {
    const E_OUTOFMEMORY: u32 = 0x8007000E;
    if hr as u32 == E_OUTOFMEMORY {
        Error::out_of_memory(format!("{what} ran out of memory"))
    } else {
        Error::internal(format!("{what} failed with HRESULT {:#010x}", hr as u32))
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// DXGI
/// IDXGIFactory1 and IDXGIAdapter1 vtable positions.
const FACTORY_ENUM_ADAPTERS1: usize = 12;
const ADAPTER_GET_DESC1: usize = 10;

#[repr(C)]
struct AdapterDesc1 {
    description: [u16; 128],
    vendor_id: u32,
    device_id: u32,
    sub_sys_id: u32,
    revision: u32,
    dedicated_video_memory: usize,
    dedicated_system_memory: usize,
    shared_system_memory: usize,
    luid_low: u32,
    luid_high: i32,
    flags: u32,
}

pub struct DxgiAdapter {
    pub obj: Obj,
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub device_type: DeviceType,
}

/// Every adapter DXGI knows, hardware first as DXGI lists them. The WARP software adapter is among them (as CPU).
pub fn adapters() -> Vec<DxgiAdapter> {
    type Create = unsafe extern "system" fn(*const Guid, *mut *mut c_void) -> Hresult;
    let Some(create) = load::<Create>("dxgi.dll", "CreateDXGIFactory1") else { return Vec::new() };
    let mut factory = std::ptr::null_mut();
    if failed(unsafe { create(&IID_IDXGIFACTORY1, &mut factory) }) || factory.is_null() {
        return Vec::new();
    }
    let factory = Obj(factory);
    let mut out = Vec::new();
    for i in 0.. {
        let mut adapter = std::ptr::null_mut();
        let hr = unsafe {
            call!(factory.get(), FACTORY_ENUM_ADAPTERS1, fn(u32, *mut *mut c_void) -> Hresult, i, &mut adapter)
        };
        if failed(hr) || adapter.is_null() {
            break;
        }
        let adapter = Obj(adapter);
        let mut desc: AdapterDesc1 = unsafe { std::mem::zeroed() };
        if failed(unsafe { call!(adapter.get(), ADAPTER_GET_DESC1, fn(*mut AdapterDesc1) -> Hresult, &mut desc) }) {
            continue;
        }
        let len = desc.description.iter().position(|&c| c == 0).unwrap_or(128);
        let name = String::from_utf16_lossy(&desc.description[..len]);
        let software = desc.flags & 2 != 0;
        let device_type = if software {
            DeviceType::Cpu
        } else if desc.dedicated_video_memory > 0 {
            DeviceType::DiscreteGpu
        } else {
            DeviceType::IntegratedGpu
        };
        out.push(DxgiAdapter { obj: adapter, name, vendor: desc.vendor_id, device: desc.device_id, device_type });
    }
    out
}

/// ---------------------------------------------------------------------------------------------------------------
/// HLSL compiler
const BLOB_GET_BUFFER_POINTER: usize = 3;
const BLOB_GET_BUFFER_SIZE: usize = 4;

/// Compiles HLSL to DXBC with `D3DCompile`. `target` is `cs_5_0`. The error is the compiler's message.
pub fn compile_hlsl(source: &str, entry: &str, target: &str) -> Result<Vec<u8>, String> {
    type Compile = unsafe extern "system" fn(
        *const c_void,
        usize,
        *const c_char,
        *const c_void,
        *const c_void,
        *const c_char,
        *const c_char,
        u32,
        u32,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> Hresult;
    let f = load::<Compile>("d3dcompiler_47.dll", "D3DCompile").ok_or("d3dcompiler_47.dll is not available")?;
    let (entry, target) =
        (CString::new(entry).map_err(|e| e.to_string())?, CString::new(target).map_err(|e| e.to_string())?);
    let (mut code, mut errors) = (std::ptr::null_mut(), std::ptr::null_mut());
    // D3DCOMPILE_OPTIMIZATION_LEVEL3 (1 << 15): the shaders are big and straight from a generator.
    let hr = unsafe {
        f(
            source.as_ptr() as *const c_void,
            source.len(),
            c"shader.hlsl".as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            entry.as_ptr(),
            target.as_ptr(),
            1 << 15,
            0,
            &mut code,
            &mut errors,
        )
    };
    let (code, errors) = (Obj(code), Obj(errors));
    if failed(hr) || code.0.is_null() {
        let msg = if errors.0.is_null() {
            format!("HRESULT {:#010x}", hr as u32)
        } else {
            blob_bytes(&errors).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
        };
        return Err(msg);
    }
    Ok(blob_bytes(&code).unwrap_or_default())
}

fn blob_bytes(b: &Obj) -> Option<Vec<u8>> {
    if b.0.is_null() {
        return None;
    }
    unsafe {
        let p = call!(b.get(), BLOB_GET_BUFFER_POINTER, fn() -> *const u8);
        let n = call!(b.get(), BLOB_GET_BUFFER_SIZE, fn() -> usize);
        Some(std::slice::from_raw_parts(p, n).to_vec())
    }
}
