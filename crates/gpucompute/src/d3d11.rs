//! The Direct3D 11 backend, for Windows machines and drivers that stop at feature level 11_0 (cs_5_0). Shaders are HLSL
//! made by `wgsl::cgen` and compiled with `D3DCompile`. Buffers are raw (`ByteAddressBuffer` views for read-only
//! bindings, `RWByteAddressBuffer` for read-write ones), and the byte sizes plus the workgroup counts reach the shader
//! in a constant buffer so it can bounds-check like WebGPU wants.
//!
//! The immediate context orders everything by itself, so each operation sees the writes of the one before it. A
//! context may be used by one thread at a time; the lock below makes that so. Direct3D 11 has no fence object, so a
//! fence is an event query that is polled.

use std::any::Any;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::call;
use crate::com::{self, Hresult, Obj, compile_hlsl, error, failed};
use crate::hal::*;
use crate::types::*;
use crate::wgsl::cgen::{self, Dialect};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn round4(n: u64) -> u64 {
    n.div_ceil(4) * 4
}

/// Vtable positions (IUnknown is 0..3).
const D11DEV_CREATE_BUFFER: usize = 3;
const D11DEV_CREATE_SHADER_RESOURCE_VIEW: usize = 7;
const D11DEV_CREATE_UNORDERED_ACCESS_VIEW: usize = 8;
const D11DEV_CREATE_COMPUTE_SHADER: usize = 18;
const D11DEV_CREATE_QUERY: usize = 24;
const CTX_MAP: usize = 14;
const CTX_UNMAP: usize = 15;
const CTX_END: usize = 28;
const CTX_GET_DATA: usize = 29;
const CTX_DISPATCH: usize = 41;
const CTX_COPY_SUBRESOURCE_REGION: usize = 46;
const CTX_UPDATE_SUBRESOURCE: usize = 48;
const CTX_CS_SET_SHADER_RESOURCES: usize = 67;
const CTX_CS_SET_UNORDERED_ACCESS_VIEWS: usize = 68;
const CTX_CS_SET_SHADER: usize = 69;
const CTX_CS_SET_CONSTANT_BUFFERS: usize = 71;
const CTX_FLUSH: usize = 111;

const USAGE_DEFAULT: u32 = 0;
const USAGE_STAGING: u32 = 3;
const BIND_SHADER_RESOURCE: u32 = 0x8;
const BIND_CONSTANT_BUFFER: u32 = 0x4;
const BIND_UNORDERED_ACCESS: u32 = 0x80;
const CPU_WRITE: u32 = 0x10000;
const CPU_READ: u32 = 0x20000;
const MISC_RAW_VIEWS: u32 = 0x20;
const FORMAT_R32_TYPELESS: u32 = 39;
const MAP_READ_WRITE: u32 = 3;
/// Read-only bindings use shader resource slots, read-write ones UAV slots; feature level 11_0 has 8 UAV slots.
const MAX_UAVS: usize = 8;
const MAX_SLOTS: usize = 32;
const ZERO_BYTES: u64 = 4 << 20;
/// One constant buffer holds the meta array of any dispatch (at most MAX_SLOTS + 3 words, rounded up to a uint4).
const META_BYTES: usize = 256;

#[repr(C)]
struct BufferDesc {
    byte_width: u32,
    usage: u32,
    bind: u32,
    cpu: u32,
    misc: u32,
    stride: u32,
}

#[repr(C)]
struct SubresourceData {
    data: *const c_void,
    pitch: u32,
    slice_pitch: u32,
}

#[repr(C)]
struct ViewDesc {
    format: u32,
    dimension: u32,
    first: u32,
    count: u32,
    flags: u32,
    pad: u32,
}

#[repr(C)]
struct Mapped {
    data: *mut c_void,
    row_pitch: u32,
    depth_pitch: u32,
}

#[repr(C)]
struct Boxed {
    left: u32,
    top: u32,
    front: u32,
    right: u32,
    bottom: u32,
    back: u32,
}

#[repr(C)]
struct QueryDesc {
    query: u32,
    misc: u32,
}

type CreateDevice = unsafe extern "system" fn(
    *mut c_void,
    u32,
    *mut c_void,
    u32,
    *const u32,
    u32,
    u32,
    *mut *mut c_void,
    *mut u32,
    *mut *mut c_void,
) -> Hresult;

const FEATURE_LEVEL_11_0: u32 = 0xb000;
const SDK_VERSION: u32 = 7;

pub fn seeds() -> Vec<Seed> {
    let Some(create) = com::load::<CreateDevice>("d3d11.dll", "D3D11CreateDevice") else { return Vec::new() };
    let level = FEATURE_LEVEL_11_0;
    let mut out = Vec::new();
    for a in com::adapters() {
        // No device pointers: only asks whether a device at level 11_0 can be made.
        let hr = unsafe {
            create(
                a.obj.get(),
                0,
                std::ptr::null_mut(),
                0,
                &level,
                1,
                SDK_VERSION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if failed(hr) {
            continue;
        }
        let limits = Limits {
            max_bind_groups: 8,
            max_bindings_per_bind_group: 1000,
            max_storage_buffers_per_shader_stage: MAX_SLOTS as u32,
            max_uniform_buffers_per_shader_stage: MAX_SLOTS as u32,
            max_uniform_buffer_binding_size: 65536,
            // Direct3D 11 guarantees resources of at least 128 MiB.
            max_storage_buffer_binding_size: 128 << 20,
            min_uniform_buffer_offset_alignment: 256,
            min_storage_buffer_offset_alignment: 256,
            max_buffer_size: 128 << 20,
            max_compute_workgroup_storage_size: 32768,
            max_compute_invocations_per_workgroup: 1024,
            max_compute_workgroup_size_x: 1024,
            max_compute_workgroup_size_y: 1024,
            max_compute_workgroup_size_z: 64,
            max_compute_workgroups_per_dimension: 65535,
            max_push_constant_size: 0,
        };
        let info = AdapterInfo {
            name: a.name.clone(),
            vendor: a.vendor,
            device: a.device,
            device_type: a.device_type,
            device_pci_bus_id: String::new(),
            driver: String::new(),
            driver_info: String::new(),
            backend: Backend::Dx11,
        };
        let adapter = a.obj.clone();
        out.push(Seed { info, limits, open: Box::new(move || open(&adapter).map(|d| d as Arc<dyn Hal>)) });
    }
    out
}

struct Dev {
    device: Obj,
    ctx: Obj,
    /// Held while the immediate context is used.
    gate: Mutex<()>,
    meta: Obj,
    zero: Obj,
}

unsafe impl Send for Dev {}
unsafe impl Sync for Dev {}

fn open(adapter: &Obj) -> Result<Arc<Dev>, String> {
    let create = com::load::<CreateDevice>("d3d11.dll", "D3D11CreateDevice").ok_or("d3d11.dll is not available")?;
    let level = FEATURE_LEVEL_11_0;
    unsafe {
        let (mut dev, mut ctx, mut got) = (std::ptr::null_mut(), std::ptr::null_mut(), 0u32);
        let hr =
            create(adapter.get(), 0, std::ptr::null_mut(), 0, &level, 1, SDK_VERSION, &mut dev, &mut got, &mut ctx);
        if failed(hr) || dev.is_null() || ctx.is_null() {
            return Err(format!("D3D11CreateDevice failed ({:#010x})", hr as u32));
        }
        let (device, ctx) = (Obj(dev), Obj(ctx));
        let meta = make_buffer(
            &device,
            &BufferDesc {
                byte_width: META_BYTES as u32,
                usage: USAGE_DEFAULT,
                bind: BIND_CONSTANT_BUFFER,
                cpu: 0,
                misc: 0,
                stride: 0,
            },
            None,
        )
        .map_err(|e| e.to_string())?;
        let zeros = vec![0u8; ZERO_BYTES as usize];
        let zero = make_buffer(
            &device,
            &BufferDesc { byte_width: ZERO_BYTES as u32, usage: USAGE_DEFAULT, bind: 0, cpu: 0, misc: 0, stride: 0 },
            Some(&zeros),
        )
        .map_err(|e| e.to_string())?;
        Ok(Arc::new(Dev { device, ctx, gate: Mutex::new(()), meta, zero }))
    }
}

fn make_buffer(device: &Obj, desc: &BufferDesc, init: Option<&[u8]>) -> Result<Obj, Error> {
    let data = init.map(|d| SubresourceData { data: d.as_ptr() as *const c_void, pitch: 0, slice_pitch: 0 });
    let mut buf = std::ptr::null_mut();
    let hr = unsafe {
        call!(
            device.get(),
            D11DEV_CREATE_BUFFER,
            fn(*const BufferDesc, *const SubresourceData, *mut *mut c_void) -> Hresult,
            desc,
            data.as_ref().map_or(std::ptr::null(), |d| d as *const _),
            &mut buf
        )
    };
    if failed(hr) {
        return Err(error("CreateBuffer", hr));
    }
    Ok(Obj(buf))
}

/// ---------------------------------------------------------------------------------------------------------------
/// Buffers, bind groups, pipelines
struct Buf {
    dev: Arc<Dev>,
    res: Obj,
    host: bool,
}

impl HalBuffer for Buf {
    fn host(&self) -> bool {
        self.host
    }
    fn map(&self) -> *mut u8 {
        let _g = lock(&self.dev.gate);
        let mut m = Mapped { data: std::ptr::null_mut(), row_pitch: 0, depth_pitch: 0 };
        let hr = unsafe {
            call!(
                self.dev.ctx.get(),
                CTX_MAP,
                fn(*mut c_void, u32, u32, u32, *mut Mapped) -> Hresult,
                self.res.get(),
                0,
                MAP_READ_WRITE,
                0,
                &mut m
            )
        };
        if failed(hr) { std::ptr::null_mut() } else { m.data as *mut u8 }
    }
    fn unmap(&self) {
        let _g = lock(&self.dev.gate);
        unsafe { call!(self.dev.ctx.get(), CTX_UNMAP, fn(*mut c_void, u32) -> (), self.res.get(), 0) };
    }
    /// Buffers made without initial data read as zero.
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
    /// The shader resource view (read-only bindings) or the unordered access view (read-write ones).
    view: Obj,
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
    shader: Obj,
    info: cgen::Shader,
}

impl HalPipeline for Pipe {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Fence {
    dev: Arc<Dev>,
    query: Obj,
}

impl Fence {
    fn finished(&self) -> bool {
        let _g = lock(&self.dev.gate);
        let mut flag = 0i32;
        let hr = unsafe {
            call!(
                self.dev.ctx.get(),
                CTX_GET_DATA,
                fn(*mut c_void, *mut i32, u32, u32) -> Hresult,
                self.query.get(),
                &mut flag,
                4,
                0
            )
        };
        // S_FALSE (1) means "not yet"; an error means the device is gone, which also ends the wait.
        hr != 1 || flag != 0
    }
}

impl HalFence for Fence {
    fn done(&self) -> bool {
        self.finished()
    }
    fn wait(&self, timeout_ns: u64) -> Wait {
        let start = Instant::now();
        let mut spins = 0u32;
        loop {
            if self.finished() {
                return Wait::Done;
            }
            if timeout_ns != u64::MAX && start.elapsed() >= Duration::from_nanos(timeout_ns) {
                return Wait::Timeout;
            }
            spins += 1;
            if spins > 100 {
                std::thread::sleep(Duration::from_micros(200));
            } else {
                std::thread::yield_now();
            }
        }
    }
}

fn view_desc(offset: u64, size: u64, dimension: u32) -> ViewDesc {
    ViewDesc {
        format: FORMAT_R32_TYPELESS,
        dimension,
        first: (offset / 4) as u32,
        count: (size / 4) as u32,
        flags: 1,
        pad: 0,
    }
}

impl Dev {
    fn arc(&self) -> Arc<Dev> {
        // SAFETY: every `Dev` is created by `open` inside an `Arc`, and `&self` only exists through that `Arc`.
        unsafe {
            Arc::increment_strong_count(self as *const Dev);
            Arc::from_raw(self as *const Dev)
        }
    }

    fn copy(&self, dst: &Obj, dst_offset: u64, src: &Obj, src_offset: u64, size: u64) {
        let b =
            Boxed { left: src_offset as u32, top: 0, front: 0, right: (src_offset + size) as u32, bottom: 1, back: 1 };
        unsafe {
            call!(
                self.ctx.get(),
                CTX_COPY_SUBRESOURCE_REGION,
                fn(*mut c_void, u32, u32, u32, u32, *mut c_void, u32, *const Boxed) -> (),
                dst.get(),
                0,
                dst_offset as u32,
                0,
                0,
                src.get(),
                0,
                &b
            )
        };
    }
}

impl Hal for Dev {
    fn new_buffer(&self, size: u64, host: bool, _read_back: bool) -> Result<Box<dyn HalBuffer>, Error> {
        let width = round4(size).max(4);
        let desc = if host {
            BufferDesc {
                byte_width: width as u32,
                usage: USAGE_STAGING,
                bind: 0,
                cpu: CPU_READ | CPU_WRITE,
                misc: 0,
                stride: 0,
            }
        } else {
            BufferDesc {
                byte_width: width as u32,
                usage: USAGE_DEFAULT,
                bind: BIND_SHADER_RESOURCE | BIND_UNORDERED_ACCESS,
                cpu: 0,
                misc: MISC_RAW_VIEWS,
                stride: 0,
            }
        };
        let res = make_buffer(&self.device, &desc, None)?;
        Ok(Box::new(Buf { dev: self.arc(), res, host }))
    }

    fn new_layout(&self, _entries: &[LayoutEntry]) -> Result<Box<dyn HalLayout>, Error> {
        Ok(Box::new(Layout))
    }

    fn new_pipeline(
        &self,
        shader: &ShaderInfo<'_>,
        _layouts: &[&dyn HalLayout],
    ) -> Result<Box<dyn HalPipeline>, Error> {
        let info = cgen::emit(shader.module, shader.entry, Dialect::Hlsl)
            .map_err(|e| Error::validation(format!("shader error: {e}")))?;
        let uavs = info.slots.iter().filter(|s| s.read_write()).count();
        if info.slots.len() > MAX_SLOTS || uavs > MAX_UAVS {
            return Err(Error::validation(format!(
                "the shader binds {} buffers ({uavs} writable), Direct3D 11 allows {MAX_SLOTS} ({MAX_UAVS} writable)",
                info.slots.len()
            )));
        }
        let code = compile_hlsl(&info.text, "cs_main", "cs_5_0")
            .map_err(|e| Error::internal(format!("HLSL compile failed: {e}")))?;
        let mut cs = std::ptr::null_mut();
        let hr = unsafe {
            call!(
                self.device.get(),
                D11DEV_CREATE_COMPUTE_SHADER,
                fn(*const u8, usize, *mut c_void, *mut *mut c_void) -> Hresult,
                code.as_ptr(),
                code.len(),
                std::ptr::null_mut(),
                &mut cs
            )
        };
        if failed(hr) {
            return Err(error("CreateComputeShader", hr));
        }
        Ok(Box::new(Pipe { shader: Obj(cs), info }))
    }

    fn new_bind_group(
        &self,
        _layout: &dyn HalLayout,
        entries: &[BindEntry<'_>],
    ) -> Result<Box<dyn HalBindGroup>, Error> {
        let mut out = Vec::new();
        for e in entries {
            let b = down::<Buf>(e.buffer.as_any());
            let size = e.size / 4 * 4;
            if size == 0 {
                return Err(Error::validation("a binding needs at least 4 bytes"));
            }
            let mut view = std::ptr::null_mut();
            let hr = unsafe {
                if e.kind == crate::wgsl::spirv::BindingKind::StorageReadWrite {
                    // The UAV description is {format, dimension BUFFER = 1, {first, count, flags RAW = 1}}.
                    let d = view_desc(e.offset, size, 1);
                    call!(
                        self.device.get(),
                        D11DEV_CREATE_UNORDERED_ACCESS_VIEW,
                        fn(*mut c_void, *const ViewDesc, *mut *mut c_void) -> Hresult,
                        b.res.get(),
                        &d,
                        &mut view
                    )
                } else {
                    // The SRV description is {format, dimension BUFFEREX = 11, {first, count, flags RAW = 1}}.
                    let d = view_desc(e.offset, size, 11);
                    call!(
                        self.device.get(),
                        D11DEV_CREATE_SHADER_RESOURCE_VIEW,
                        fn(*mut c_void, *const ViewDesc, *mut *mut c_void) -> Hresult,
                        b.res.get(),
                        &d,
                        &mut view
                    )
                }
            };
            if failed(hr) {
                return Err(error("creating a buffer view", hr));
            }
            out.push(Entry { binding: e.binding, view: Obj(view), size: e.size });
        }
        Ok(Box::new(Group { entries: out }))
    }

    fn submit(&self, ops: &[Op<'_>]) -> Result<Box<dyn HalFence>, Error> {
        let _g = lock(&self.gate);
        let ctx = self.ctx.get();
        unsafe {
            for op in ops {
                match op {
                    Op::Copy { src, dst, src_offset, dst_offset, size } => {
                        self.copy(
                            &down::<Buf>(dst.as_any()).res,
                            *dst_offset,
                            &down::<Buf>(src.as_any()).res,
                            *src_offset,
                            *size,
                        );
                    }
                    Op::Clear { buffer, offset, size } => {
                        let b = down::<Buf>(buffer.as_any());
                        let (mut at, end) = (*offset, offset + size);
                        while at < end {
                            let n = (end - at).min(ZERO_BYTES);
                            self.copy(&b.res, at, &self.zero, 0, n);
                            at += n;
                        }
                    }
                    Op::InitTexture { .. } | Op::Render { .. } | Op::CopyTexture { .. } => {}
                    Op::Dispatch { pipeline, sets, groups } => {
                        let p = down::<Pipe>(pipeline.as_any());
                        let mut meta = [0u32; META_BYTES / 4];
                        let (mut srvs, mut uavs) =
                            ([std::ptr::null_mut::<c_void>(); MAX_SLOTS], [std::ptr::null_mut::<c_void>(); MAX_UAVS]);
                        let (mut nsrv, mut nuav) = (0usize, 0usize);
                        for (i, s) in p.info.slots.iter().enumerate() {
                            let g = down::<Group>(sets[s.group as usize].as_any());
                            let e = g
                                .entries
                                .iter()
                                .find(|e| e.binding == s.binding)
                                .expect("the bind group matches the layout");
                            if s.read_write() {
                                uavs[s.register as usize] = e.view.get();
                                nuav = nuav.max(s.register as usize + 1);
                            } else {
                                srvs[s.register as usize] = e.view.get();
                                nsrv = nsrv.max(s.register as usize + 1);
                            }
                            meta[i] = e.size.min(u64::from(u32::MAX)) as u32;
                        }
                        let n = p.info.slots.len();
                        meta[n..n + 3].copy_from_slice(groups);
                        call!(
                            ctx,
                            CTX_UPDATE_SUBRESOURCE,
                            fn(*mut c_void, u32, *const Boxed, *const c_void, u32, u32) -> (),
                            self.meta.get(),
                            0,
                            std::ptr::null(),
                            meta.as_ptr() as *const c_void,
                            0,
                            0
                        );
                        call!(
                            ctx,
                            CTX_CS_SET_SHADER,
                            fn(*mut c_void, *const *mut c_void, u32) -> (),
                            p.shader.get(),
                            std::ptr::null(),
                            0
                        );
                        let cb = self.meta.get();
                        call!(ctx, CTX_CS_SET_CONSTANT_BUFFERS, fn(u32, u32, *const *mut c_void) -> (), 0, 1, &cb);
                        call!(
                            ctx,
                            CTX_CS_SET_SHADER_RESOURCES,
                            fn(u32, u32, *const *mut c_void) -> (),
                            0,
                            nsrv as u32,
                            srvs.as_ptr()
                        );
                        call!(
                            ctx,
                            CTX_CS_SET_UNORDERED_ACCESS_VIEWS,
                            fn(u32, u32, *const *mut c_void, *const u32) -> (),
                            0,
                            nuav as u32,
                            uavs.as_ptr(),
                            std::ptr::null()
                        );
                        call!(ctx, CTX_DISPATCH, fn(u32, u32, u32) -> (), groups[0], groups[1], groups[2]);
                        // Unbinding keeps the buffers free for the copies that may follow.
                        let (nulls_s, nulls_u) =
                            ([std::ptr::null_mut::<c_void>(); MAX_SLOTS], [std::ptr::null_mut::<c_void>(); MAX_UAVS]);
                        call!(
                            ctx,
                            CTX_CS_SET_UNORDERED_ACCESS_VIEWS,
                            fn(u32, u32, *const *mut c_void, *const u32) -> (),
                            0,
                            nuav as u32,
                            nulls_u.as_ptr(),
                            std::ptr::null()
                        );
                        call!(
                            ctx,
                            CTX_CS_SET_SHADER_RESOURCES,
                            fn(u32, u32, *const *mut c_void) -> (),
                            0,
                            nsrv as u32,
                            nulls_s.as_ptr()
                        );
                    }
                }
            }
            // An event query signals when everything before it has run.
            let desc = QueryDesc { query: 0, misc: 0 };
            let mut q = std::ptr::null_mut();
            let hr = call!(
                self.device.get(),
                D11DEV_CREATE_QUERY,
                fn(*const QueryDesc, *mut *mut c_void) -> Hresult,
                &desc,
                &mut q
            );
            if failed(hr) {
                return Err(error("CreateQuery", hr));
            }
            let query = Obj(q);
            call!(ctx, CTX_END, fn(*mut c_void) -> (), query.get());
            call!(ctx, CTX_FLUSH, fn() -> ());
            Ok(Box::new(Fence { dev: self.arc(), query }))
        }
    }

    fn wait_idle(&self) {
        // An event query after everything already queued.
        if let Ok(f) = self.submit(&[]) {
            f.wait(u64::MAX);
        }
    }
}
