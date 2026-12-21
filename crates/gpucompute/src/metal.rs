//! The Metal backend (macOS, iOS). It talks to the Objective-C runtime directly (no `objc` crate): the Metal
//! framework is loaded with dlopen, messages go through `objc_msgSend`. Shaders are MSL made by `wgsl::cgen` and
//! compiled by the Metal driver at pipeline creation. Buffers use shared storage, so the CPU can see every one of
//! them and Metal's own hazard tracking orders the operations of a submission.
//!
//! Nothing here could be run while it was written (the only machine was Linux); it is checked by compiling for
//! aarch64-apple-darwin and by compiling the generated MSL as C++ with a small stand-in for `metal_stdlib`. A first
//! run on a Mac is the real test.

use std::any::Any;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::hal::*;
use crate::types::*;
use crate::wgsl::cgen::{self, Dialect};

type Id = *mut c_void;
type Sel = *mut c_void;

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

unsafe extern "C" {
    fn dlopen(file: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

// Sends an Objective-C message: `msg!(object, c"selector:", fn(ArgTypes) -> Ret, args...)`.
macro_rules! msg {
    ($obj:expr, $sel:expr, fn($($t:ty),*) -> $r:ty $(, $a:expr)*) => {{
        let f: unsafe extern "C" fn(Id, Sel $(, $t)*) -> $r = std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        f($obj, sel_registerName($sel.as_ptr()) $(, $a)*)
    }};
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Size {
    width: usize,
    height: usize,
    depth: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Range {
    location: usize,
    length: usize,
}

/// An owned Objective-C object: released when dropped.
struct Ob(Id);

unsafe impl Send for Ob {}
unsafe impl Sync for Ob {}

impl Ob {
    /// Takes over an object the caller owns (`new...`, `alloc`).
    fn owned(id: Id) -> Option<Ob> {
        if id.is_null() { None } else { Some(Ob(id)) }
    }
    /// Retains an object that is only autoreleased.
    fn retained(id: Id) -> Option<Ob> {
        if id.is_null() {
            return None;
        }
        unsafe { msg!(id, c"retain", fn() -> Id) };
        Some(Ob(id))
    }
}

impl Clone for Ob {
    fn clone(&self) -> Ob {
        unsafe { msg!(self.0, c"retain", fn() -> Id) };
        Ob(self.0)
    }
}

impl Drop for Ob {
    fn drop(&mut self) {
        unsafe { msg!(self.0, c"release", fn() -> ()) };
    }
}

fn nsstring(s: &str) -> Option<Ob> {
    let c = CString::new(s).ok()?;
    unsafe {
        Ob::retained(msg!(
            objc_getClass(c"NSString".as_ptr()),
            c"stringWithUTF8String:",
            fn(*const c_char) -> Id,
            c.as_ptr()
        ))
    }
}

fn rust_string(ns: Id) -> String {
    if ns.is_null() {
        return String::new();
    }
    unsafe {
        let p = msg!(ns, c"UTF8String", fn() -> *const c_char);
        if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
    }
}

/// Runs `f` inside an autorelease pool, so the temporary objects Metal hands out are freed.
fn pooled<T>(f: impl FnOnce() -> T) -> T {
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let r = f();
        objc_autoreleasePoolPop(pool);
        r
    }
}

pub fn seeds() -> Vec<Seed> {
    unsafe {
        let lib = dlopen(c"/System/Library/Frameworks/Metal.framework/Metal".as_ptr(), 2);
        if lib.is_null() {
            return Vec::new();
        }
        // Metal pulls in Foundation, but be explicit about it: NSString and NSArray are used below.
        dlopen(c"/System/Library/Frameworks/Foundation.framework/Foundation".as_ptr(), 2);
        let copy_all = dlsym(lib, c"MTLCopyAllDevices".as_ptr());
        let create_default = dlsym(lib, c"MTLCreateSystemDefaultDevice".as_ptr());
        let mut devices: Vec<Ob> = Vec::new();
        pooled(|| {
            if !copy_all.is_null() {
                let f: unsafe extern "C" fn() -> Id = std::mem::transmute(copy_all);
                if let Some(arr) = Ob::owned(f()) {
                    let n = msg!(arr.0, c"count", fn() -> usize);
                    for i in 0..n {
                        if let Some(d) = Ob::retained(msg!(arr.0, c"objectAtIndex:", fn(usize) -> Id, i)) {
                            devices.push(d);
                        }
                    }
                }
            }
            if devices.is_empty() && !create_default.is_null() {
                let f: unsafe extern "C" fn() -> Id = std::mem::transmute(create_default);
                if let Some(d) = Ob::owned(f()) {
                    devices.push(d);
                }
            }
        });
        devices.into_iter().map(seed).collect()
    }
}

fn seed(device: Ob) -> Seed {
    let (name, unified, low_power, max_len) = unsafe {
        pooled(|| {
            let name = rust_string(msg!(device.0, c"name", fn() -> Id));
            let unified = msg!(device.0, c"hasUnifiedMemory", fn() -> u8) & 1 != 0;
            let low_power = msg!(device.0, c"isLowPower", fn() -> u8) & 1 != 0;
            let max_len = msg!(device.0, c"maxBufferLength", fn() -> usize) as u64;
            (name, unified, low_power, max_len)
        })
    };
    let lower = name.to_ascii_lowercase();
    let vendor = if lower.contains("apple") {
        0x106B
    } else if lower.contains("amd") || lower.contains("radeon") {
        0x1002
    } else if lower.contains("nvidia") {
        0x10DE
    } else if lower.contains("intel") {
        0x8086
    } else {
        0
    };
    let device_type = if unified || low_power { DeviceType::IntegratedGpu } else { DeviceType::DiscreteGpu };
    // Shader addresses are 32 bits, so nothing bigger than 2 GiB could be used whole anyway.
    let cap = max_len.clamp(1 << 27, 1 << 31);
    let limits = Limits {
        max_bind_groups: 8,
        max_bindings_per_bind_group: 1000,
        /// A kernel has 31 buffer slots; one goes to the meta array.
        max_storage_buffers_per_shader_stage: 30,
        max_uniform_buffers_per_shader_stage: 30,
        max_uniform_buffer_binding_size: 65536,
        max_storage_buffer_binding_size: cap,
        min_uniform_buffer_offset_alignment: 256,
        min_storage_buffer_offset_alignment: 256,
        max_buffer_size: cap,
        max_compute_workgroup_storage_size: 32768,
        max_compute_invocations_per_workgroup: 1024,
        max_compute_workgroup_size_x: 1024,
        max_compute_workgroup_size_y: 1024,
        max_compute_workgroup_size_z: 64,
        max_compute_workgroups_per_dimension: 65535,
        max_push_constant_size: 0,
    };
    let info = AdapterInfo {
        name,
        vendor,
        device: 0,
        device_type,
        device_pci_bus_id: String::new(),
        driver: String::new(),
        driver_info: String::new(),
        backend: Backend::Metal,
    };
    Seed { info, limits, open: Box::new(move || open(device.clone()).map(|d| d as Arc<dyn Hal>)) }
}

struct Dev {
    device: Ob,
    queue: Ob,
}

fn open(device: Ob) -> Result<Arc<Dev>, String> {
    let queue =
        unsafe { Ob::owned(msg!(device.0, c"newCommandQueue", fn() -> Id)) }.ok_or("newCommandQueue returned nil")?;
    Ok(Arc::new(Dev { device, queue }))
}

/// ---------------------------------------------------------------------------------------------------------------
struct Buf {
    buffer: Ob,
}

impl HalBuffer for Buf {
    /// Shared storage: every buffer can be read and written by the CPU.
    fn host(&self) -> bool {
        true
    }
    fn map(&self) -> *mut u8 {
        unsafe { msg!(self.buffer.0, c"contents", fn() -> *mut u8) }
    }
    fn unmap(&self) {}
    /// `newBufferWithLength:` zero-fills.
    fn zeroed(&self) -> bool {
        true
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Layout;

impl HalLayout for Layout {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Entry {
    binding: u32,
    buffer: Ob,
    offset: u64,
    size: u64,
}

struct Group {
    entries: Vec<Entry>,
}

impl HalBindGroup for Group {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Pipe {
    state: Ob,
    info: cgen::Shader,
}

impl HalPipeline for Pipe {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Fence {
    command: Ob,
}

const STATUS_COMPLETED: usize = 4;

impl Fence {
    fn status(&self) -> usize {
        unsafe { msg!(self.command.0, c"status", fn() -> usize) }
    }
}

impl HalFence for Fence {
    fn done(&self) -> bool {
        // Completed (4) or Error (5): either way the GPU is finished with it.
        self.status() >= STATUS_COMPLETED
    }
    fn wait(&self, timeout_ns: u64) -> Wait {
        if timeout_ns == u64::MAX {
            unsafe { msg!(self.command.0, c"waitUntilCompleted", fn() -> ()) };
            return Wait::Done;
        }
        let start = Instant::now();
        while !self.done() {
            if start.elapsed() >= Duration::from_nanos(timeout_ns) {
                return Wait::Timeout;
            }
            std::thread::sleep(Duration::from_micros(100));
        }
        Wait::Done
    }
}

/// The encoder a submission is currently recording into.
enum Open {
    None,
    Blit(Id),
    Compute(Id),
}

fn close(e: &mut Open) {
    match std::mem::replace(e, Open::None) {
        Open::Blit(id) | Open::Compute(id) => unsafe { msg!(id, c"endEncoding", fn() -> ()) },
        Open::None => {}
    }
}

impl Hal for Dev {
    fn new_buffer(&self, size: u64, _host: bool, _read_back: bool) -> Result<Box<dyn HalBuffer>, Error> {
        // MTLResourceStorageModeShared (0) with the default cache mode.
        let b = unsafe {
            Ob::owned(msg!(
                self.device.0,
                c"newBufferWithLength:options:",
                fn(usize, usize) -> Id,
                (size.div_ceil(4) as usize * 4).max(4),
                0
            ))
        };
        match b {
            Some(buffer) => Ok(Box::new(Buf { buffer })),
            None => Err(Error::out_of_memory(format!("a buffer of {size} bytes could not be created"))),
        }
    }

    fn new_layout(&self, _entries: &[LayoutEntry]) -> Result<Box<dyn HalLayout>, Error> {
        Ok(Box::new(Layout))
    }

    fn new_pipeline(
        &self,
        shader: &ShaderInfo<'_>,
        _layouts: &[&dyn HalLayout],
    ) -> Result<Box<dyn HalPipeline>, Error> {
        let info = cgen::emit(shader.module, shader.entry, Dialect::Msl)
            .map_err(|e| Error::validation(format!("shader error: {e}")))?;
        if info.slots.len() > 30 {
            return Err(Error::validation(format!(
                "the shader binds {} buffers, Metal allows 30 here",
                info.slots.len()
            )));
        }
        pooled(|| unsafe {
            let src = nsstring(&info.text).ok_or_else(|| Error::internal("the shader text is not valid"))?;
            let options = Ob::owned(msg!(
                msg!(objc_getClass(c"MTLCompileOptions".as_ptr()), c"alloc", fn() -> Id),
                c"init",
                fn() -> Id
            ))
            .ok_or_else(|| Error::internal("MTLCompileOptions is not available"))?;
            // Fast math may reorder and assume away NaNs; WebGPU shaders get IEEE behaviour.
            msg!(options.0, c"setFastMathEnabled:", fn(u8) -> (), 0);
            let mut err: Id = std::ptr::null_mut();
            let library = msg!(
                self.device.0,
                c"newLibraryWithSource:options:error:",
                fn(Id, Id, *mut Id) -> Id,
                src.0,
                options.0,
                &mut err
            );
            let Some(library) = Ob::owned(library) else {
                return Err(Error::internal(format!(
                    "Metal could not compile the shader: {}",
                    rust_string(msg!(err, c"localizedDescription", fn() -> Id))
                )));
            };
            let name = nsstring("cs_main").ok_or_else(|| Error::internal("string"))?;
            let function = Ob::owned(msg!(library.0, c"newFunctionWithName:", fn(Id) -> Id, name.0))
                .ok_or_else(|| Error::internal("cs_main is missing in the compiled library"))?;
            let mut err: Id = std::ptr::null_mut();
            let state = msg!(
                self.device.0,
                c"newComputePipelineStateWithFunction:error:",
                fn(Id, *mut Id) -> Id,
                function.0,
                &mut err
            );
            let Some(state) = Ob::owned(state) else {
                return Err(Error::internal(format!(
                    "Metal could not make a compute pipeline: {}",
                    rust_string(msg!(err, c"localizedDescription", fn() -> Id))
                )));
            };
            let max = msg!(state.0, c"maxTotalThreadsPerThreadgroup", fn() -> usize);
            let [x, y, z] = info.workgroup_size;
            if (x as usize) * (y as usize) * (z as usize) > max {
                return Err(Error::validation(format!(
                    "the workgroup has {} invocations, this device allows {max} for this shader",
                    x * y * z
                )));
            }
            Ok(Box::new(Pipe { state, info }) as Box<dyn HalPipeline>)
        })
    }

    fn new_bind_group(
        &self,
        _layout: &dyn HalLayout,
        entries: &[BindEntry<'_>],
    ) -> Result<Box<dyn HalBindGroup>, Error> {
        let entries = entries
            .iter()
            .map(|e| Entry {
                binding: e.binding,
                buffer: down::<Buf>(e.buffer.as_any()).buffer.clone(),
                offset: e.offset,
                size: e.size,
            })
            .collect();
        Ok(Box::new(Group { entries }))
    }

    fn submit(&self, ops: &[Op<'_>]) -> Result<Box<dyn HalFence>, Error> {
        // An empty command buffer completes after everything queued before it.
        pooled(|| unsafe {
            let command = Ob::retained(msg!(self.queue.0, c"commandBuffer", fn() -> Id))
                .ok_or_else(|| Error::internal("commandBuffer returned nil"))?;
            let mut open = Open::None;
            for op in ops {
                match op {
                    Op::Copy { src, dst, src_offset, dst_offset, size } => {
                        let enc = match open {
                            Open::Blit(e) => e,
                            _ => {
                                close(&mut open);
                                let e = msg!(command.0, c"blitCommandEncoder", fn() -> Id);
                                open = Open::Blit(e);
                                e
                            }
                        };
                        let (s, d) = (down::<Buf>(src.as_any()), down::<Buf>(dst.as_any()));
                        msg!(
                            enc,
                            c"copyFromBuffer:sourceOffset:toBuffer:destinationOffset:size:",
                            fn(Id, usize, Id, usize, usize) -> (),
                            s.buffer.0,
                            *src_offset as usize,
                            d.buffer.0,
                            *dst_offset as usize,
                            *size as usize
                        );
                    }
                    Op::Clear { buffer, offset, size } => {
                        let enc = match open {
                            Open::Blit(e) => e,
                            _ => {
                                close(&mut open);
                                let e = msg!(command.0, c"blitCommandEncoder", fn() -> Id);
                                open = Open::Blit(e);
                                e
                            }
                        };
                        let b = down::<Buf>(buffer.as_any());
                        msg!(
                            enc,
                            c"fillBuffer:range:value:",
                            fn(Id, Range, u8) -> (),
                            b.buffer.0,
                            Range { location: *offset as usize, length: *size as usize },
                            0
                        );
                    }
                    Op::InitTexture { .. } | Op::Render { .. } | Op::CopyTexture { .. } => {}
                    Op::Dispatch { pipeline, sets, groups } => {
                        let enc = match open {
                            Open::Compute(e) => e,
                            _ => {
                                close(&mut open);
                                let e = msg!(command.0, c"computeCommandEncoder", fn() -> Id);
                                open = Open::Compute(e);
                                e
                            }
                        };
                        let p = down::<Pipe>(pipeline.as_any());
                        msg!(enc, c"setComputePipelineState:", fn(Id) -> (), p.state.0);
                        let mut meta = vec![0u32; p.info.meta_words as usize];
                        for (i, s) in p.info.slots.iter().enumerate() {
                            let g = down::<Group>(sets[s.group as usize].as_any());
                            let e = g
                                .entries
                                .iter()
                                .find(|e| e.binding == s.binding)
                                .expect("the bind group matches the layout");
                            msg!(
                                enc,
                                c"setBuffer:offset:atIndex:",
                                fn(Id, usize, usize) -> (),
                                e.buffer.0,
                                e.offset as usize,
                                s.index as usize
                            );
                            meta[i] = e.size.min(u64::from(u32::MAX)) as u32;
                        }
                        let n = p.info.slots.len();
                        meta[n..n + 3].copy_from_slice(groups);
                        msg!(
                            enc,
                            c"setBytes:length:atIndex:",
                            fn(*const c_void, usize, usize) -> (),
                            meta.as_ptr() as *const c_void,
                            meta.len() * 4,
                            n
                        );
                        let ws = p.info.workgroup_size;
                        let grid =
                            Size { width: groups[0] as usize, height: groups[1] as usize, depth: groups[2] as usize };
                        let per = Size { width: ws[0] as usize, height: ws[1] as usize, depth: ws[2] as usize };
                        msg!(enc, c"dispatchThreadgroups:threadsPerThreadgroup:", fn(Size, Size) -> (), grid, per);
                    }
                }
            }
            close(&mut open);
            msg!(command.0, c"commit", fn() -> ());
            Ok(Box::new(Fence { command }) as Box<dyn HalFence>)
        })
    }

    fn wait_idle(&self) {
        pooled(|| unsafe {
            if let Some(c) = Ob::retained(msg!(self.queue.0, c"commandBuffer", fn() -> Id)) {
                msg!(c.0, c"commit", fn() -> ());
                msg!(c.0, c"waitUntilCompleted", fn() -> ());
            }
        });
    }
}
