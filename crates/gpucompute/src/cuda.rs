//! NVIDIA CUDA and AMD HIP (ROCm). Both runtimes expose the same calls under different prefixes, so one backend
//! serves both: shaders become C++, are compiled by NVRTC / hipRTC, and run on one in-order stream. Every library is
//! loaded at run time.

use std::any::Any;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::hal::*;
use crate::types::*;
use crate::vk::dl;
use crate::wgsl::cgen::{self, Dialect};

type Handle = *mut c_void;

macro_rules! table {
    ($name:ident { $($f:ident = $cuda:literal | $hip:literal ($($a:ty),*);)* }) => {
        struct $name { $($f: unsafe extern "system" fn($($a),*) -> i32,)* }
        impl $name {
            fn load(lib: Handle, hip: bool) -> Option<$name> {
                Some($name {
                    $($f: {
                        let p = unsafe { dl::sym(lib, if hip { $hip } else { $cuda }) };
                        if p.is_null() {
                            return None;
                        }
                        unsafe { std::mem::transmute::<*mut c_void, unsafe extern "system" fn($($a),*) -> i32>(p) }
                    },)*
                })
            }
        }
    };
}

table!(Run {
    init = "cuInit" | "hipInit" (u32);
    device_count = "cuDeviceGetCount" | "hipGetDeviceCount" (*mut i32);
    device_get = "cuDeviceGet" | "hipDeviceGet" (*mut i32, i32);
    device_name = "cuDeviceGetName" | "hipDeviceGetName" (*mut c_char, i32, i32);
    total_mem = "cuDeviceTotalMem_v2" | "hipDeviceTotalMem" (*mut usize, i32);
    attribute = "cuDeviceGetAttribute" | "hipDeviceGetAttribute" (*mut i32, i32, i32);
    ctx_retain = "cuDevicePrimaryCtxRetain" | "hipDevicePrimaryCtxRetain" (*mut Handle, i32);
    ctx_set = "cuCtxSetCurrent" | "hipCtxSetCurrent" (Handle);
    mem_alloc = "cuMemAlloc_v2" | "hipMalloc" (*mut u64, usize);
    mem_free = "cuMemFree_v2" | "hipFree" (u64);
    host_alloc = "cuMemHostAlloc" | "hipHostMalloc" (*mut *mut u8, usize, u32);
    host_free = "cuMemFreeHost" | "hipHostFree" (*mut u8);
    stream_create = "cuStreamCreate" | "hipStreamCreateWithFlags" (*mut Handle, u32);
    stream_wait = "cuStreamSynchronize" | "hipStreamSynchronize" (Handle);
    event_create = "cuEventCreate" | "hipEventCreateWithFlags" (*mut Handle, u32);
    event_record = "cuEventRecord" | "hipEventRecord" (Handle, Handle);
    event_query = "cuEventQuery" | "hipEventQuery" (Handle);
    event_wait = "cuEventSynchronize" | "hipEventSynchronize" (Handle);
    event_destroy = "cuEventDestroy_v2" | "hipEventDestroy" (Handle);
    module_load = "cuModuleLoadData" | "hipModuleLoadData" (*mut Handle, *const u8);
    module_unload = "cuModuleUnload" | "hipModuleUnload" (Handle);
    module_function = "cuModuleGetFunction" | "hipModuleGetFunction" (*mut Handle, Handle, *const c_char);
    launch = "cuLaunchKernel" | "hipModuleLaunchKernel"
        (Handle, u32, u32, u32, u32, u32, u32, u32, Handle, *mut *mut c_void, *mut *mut c_void);
});

table!(Compiler {
    create = "nvrtcCreateProgram" | "hiprtcCreateProgram"
        (*mut Handle, *const c_char, *const c_char, i32, *const *const c_char, *const *const c_char);
    compile = "nvrtcCompileProgram" | "hiprtcCompileProgram" (Handle, i32, *const *const c_char);
    log_size = "nvrtcGetProgramLogSize" | "hiprtcGetProgramLogSize" (Handle, *mut usize);
    log = "nvrtcGetProgramLog" | "hiprtcGetProgramLog" (Handle, *mut c_char);
    code_size = "nvrtcGetPTXSize" | "hiprtcGetCodeSize" (Handle, *mut usize);
    code = "nvrtcGetPTX" | "hiprtcGetCode" (Handle, *mut u8);
    destroy = "nvrtcDestroyProgram" | "hiprtcDestroyProgram" (*mut Handle);
});

/// `cuMemcpyAsync` and `hipMemcpyAsync` differ by HIP's trailing copy kind; memset differs in the value's type.
struct Moves {
    copy: *mut c_void,
    fill: *mut c_void,
}

impl Moves {
    unsafe fn copy(&self, hip: bool, dst: u64, src: u64, n: usize, stream: Handle) -> i32 {
        unsafe {
            if hip {
                // 4 is hipMemcpyDefault: the runtime reads the direction from the addresses.
                type F = unsafe extern "system" fn(u64, u64, usize, i32, Handle) -> i32;
                std::mem::transmute::<*mut c_void, F>(self.copy)(dst, src, n, 4, stream)
            } else {
                type F = unsafe extern "system" fn(u64, u64, usize, Handle) -> i32;
                std::mem::transmute::<*mut c_void, F>(self.copy)(dst, src, n, stream)
            }
        }
    }
    unsafe fn zero(&self, dst: u64, n: usize, stream: Handle) -> i32 {
        // Zero reads the same whether the callee takes an unsigned char or an int.
        type F = unsafe extern "system" fn(u64, u32, usize, Handle) -> i32;
        unsafe { std::mem::transmute::<*mut c_void, F>(self.fill)(dst, 0, n, stream) }
    }
}

/// The newest library with one of these names, from the toolkit folder or the system search path.
fn open_library(dirs: &[PathBuf], prefixes: &[&str], plain: &[&str]) -> Handle {
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name.ends_with(".dll") && !name.contains("builtins") && prefixes.iter().any(|x| name.starts_with(x))
            })
            .collect();
        found.sort();
        if let Some(p) = found.pop() {
            let lib = unsafe { dl::open(&p.to_string_lossy()) };
            if !lib.is_null() {
                return lib;
            }
        }
    }
    plain.iter().map(|n| unsafe { dl::open(n) }).find(|l| !l.is_null()).unwrap_or(null_mut())
}

fn toolkit_dirs(var: &str) -> Vec<PathBuf> {
    let Some(root) = std::env::var_os(var).map(PathBuf::from) else { return Vec::new() };
    vec![root.join("bin").join("x64"), root.join("bin")]
}

struct Api {
    hip: bool,
    run: Run,
    rtc: Compiler,
    moves: Moves,
}

unsafe impl Send for Api {}
unsafe impl Sync for Api {}

fn load(hip: bool) -> Option<Api> {
    let (driver, compiler) = if hip {
        let dirs = toolkit_dirs("HIP_PATH");
        (
            open_library(&[], &[], &["amdhip64_6.dll", "amdhip64.dll", "libamdhip64.so", "libamdhip64.so.6"]),
            open_library(&dirs, &["hiprtc0"], &["hiprtc0604.dll", "hiprtc0507.dll", "libhiprtc.so"]),
        )
    } else {
        let dirs = toolkit_dirs("CUDA_PATH");
        (
            open_library(&[], &[], &["nvcuda.dll", "libcuda.so.1"]),
            open_library(&dirs, &["nvrtc64_"], &["libnvrtc.so", "libnvrtc.so.13", "libnvrtc.so.12"]),
        )
    };
    if driver.is_null() || compiler.is_null() {
        return None;
    }
    let prefix = if hip { "hip" } else { "cu" };
    let (copy, fill) = if hip { ("MemcpyAsync", "MemsetAsync") } else { ("MemcpyAsync", "MemsetD8Async") };
    let moves = unsafe {
        Moves { copy: dl::sym(driver, &format!("{prefix}{copy}")), fill: dl::sym(driver, &format!("{prefix}{fill}")) }
    };
    if moves.copy.is_null() || moves.fill.is_null() {
        return None;
    }
    Some(Api { hip, run: Run::load(driver, hip)?, rtc: Compiler::load(compiler, hip)?, moves })
}

fn check(code: i32, what: &str) -> Result<(), Error> {
    match code {
        0 => Ok(()),
        // CUDA_ERROR_OUT_OF_MEMORY and hipErrorOutOfMemory share the number.
        2 => Err(Error::out_of_memory(format!("{what}: out of device memory"))),
        c => Err(Error::internal(format!("{what} failed with error {c}"))),
    }
}

pub fn seeds(hip: bool) -> Vec<Seed> {
    let Some(api) = load(hip) else { return Vec::new() };
    let api = Arc::new(api);
    let mut count = 0;
    unsafe {
        if (api.run.init)(0) != 0 || (api.run.device_count)(&mut count) != 0 {
            return Vec::new();
        }
    }
    (0..count).filter_map(|i| seed(api.clone(), i)).collect()
}

fn seed(api: Arc<Api>, index: i32) -> Option<Seed> {
    let mut device = 0;
    let mut name = [0 as c_char; 256];
    let mut memory = 0usize;
    let mut integrated = 0;
    unsafe {
        if (api.run.device_get)(&mut device, index) != 0
            || (api.run.device_name)(name.as_mut_ptr(), name.len() as i32, device) != 0
            || (api.run.total_mem)(&mut memory, device) != 0
        {
            return None;
        }
        // CU_DEVICE_ATTRIBUTE_INTEGRATED; HIP numbers its attributes differently, so it is only asked of CUDA.
        if !api.hip {
            (api.run.attribute)(&mut integrated, 18, device);
        }
    }
    let name = unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy().into_owned();
    // Shader addresses are 32 bits, so nothing bigger than 2 GiB could be used whole anyway.
    let cap = (memory as u64).clamp(1 << 27, 1 << 31);
    let limits = Limits {
        max_bind_groups: 8,
        max_bindings_per_bind_group: 1000,
        // A kernel takes at most 4 KiB of parameters.
        max_storage_buffers_per_shader_stage: 128,
        max_uniform_buffers_per_shader_stage: 128,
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
        vendor: if api.hip { 0x1002 } else { 0x10de },
        device: index as u32,
        device_type: if integrated != 0 { DeviceType::IntegratedGpu } else { DeviceType::DiscreteGpu },
        device_pci_bus_id: String::new(),
        driver: if api.hip { "HIP".into() } else { "CUDA".into() },
        driver_info: String::new(),
        backend: if api.hip { Backend::Hip } else { Backend::Cuda },
    };
    Some(Seed { info, limits, open: Box::new(move || open(api.clone(), device).map(|d| d as Arc<dyn Hal>)) })
}

struct Ctx {
    api: Arc<Api>,
    context: Handle,
    stream: Handle,
}

unsafe impl Send for Ctx {}
unsafe impl Sync for Ctx {}

impl Ctx {
    /// CUDA contexts are per thread.
    fn current(&self) {
        unsafe { (self.api.run.ctx_set)(self.context) };
    }
}

struct Dev(Arc<Ctx>);

fn open(api: Arc<Api>, device: i32) -> Result<Arc<Dev>, String> {
    let (mut context, mut stream) = (null_mut(), null_mut());
    unsafe {
        check((api.run.ctx_retain)(&mut context, device), "retaining the context").map_err(|e| e.to_string())?;
        (api.run.ctx_set)(context);
        check((api.run.stream_create)(&mut stream, 0), "creating a stream").map_err(|e| e.to_string())?;
    }
    Ok(Arc::new(Dev(Arc::new(Ctx { api, context, stream }))))
}

struct Buf {
    ctx: Arc<Ctx>,
    address: u64,
    /// Null unless the buffer is pinned host memory, which the GPU addresses directly.
    host: *mut u8,
}

unsafe impl Send for Buf {}
unsafe impl Sync for Buf {}

impl HalBuffer for Buf {
    fn host(&self) -> bool {
        !self.host.is_null()
    }
    fn map(&self) -> *mut u8 {
        self.host
    }
    fn unmap(&self) {}
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Drop for Buf {
    fn drop(&mut self) {
        self.ctx.current();
        unsafe {
            if self.host.is_null() {
                (self.ctx.api.run.mem_free)(self.address);
            } else {
                (self.ctx.api.run.host_free)(self.host);
            }
        }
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
    address: u64,
    size: u64,
}

struct Group(Vec<Entry>);

impl HalBindGroup for Group {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Pipe {
    ctx: Arc<Ctx>,
    module: Handle,
    function: Handle,
    info: cgen::Shader,
}

unsafe impl Send for Pipe {}
unsafe impl Sync for Pipe {}

impl HalPipeline for Pipe {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.ctx.current();
        unsafe {
            (self.ctx.api.run.stream_wait)(self.ctx.stream);
            (self.ctx.api.run.module_unload)(self.module);
        }
    }
}

struct Fence {
    ctx: Arc<Ctx>,
    event: Handle,
}

unsafe impl Send for Fence {}
unsafe impl Sync for Fence {}

impl HalFence for Fence {
    fn done(&self) -> bool {
        self.ctx.current();
        // 600 is "not ready" in both runtimes; any other answer means the stream is past it or lost.
        unsafe { (self.ctx.api.run.event_query)(self.event) != 600 }
    }
    fn wait(&self, timeout_ns: u64) -> Wait {
        self.ctx.current();
        if timeout_ns == u64::MAX {
            return match unsafe { (self.ctx.api.run.event_wait)(self.event) } {
                0 => Wait::Done,
                _ => Wait::Lost,
            };
        }
        let start = Instant::now();
        while !self.done() {
            if start.elapsed() >= Duration::from_nanos(timeout_ns) {
                return Wait::Timeout;
            }
            std::thread::sleep(Duration::from_micros(50));
        }
        Wait::Done
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        self.ctx.current();
        unsafe { (self.ctx.api.run.event_destroy)(self.event) };
    }
}

impl Dev {
    fn compile(&self, source: &str) -> Result<Vec<u8>, Error> {
        let rtc = &self.0.api.rtc;
        let source = CString::new(source).map_err(|_| Error::internal("the shader text is not valid"))?;
        let mut program = null_mut();
        unsafe {
            check(
                (rtc.create)(
                    &mut program,
                    source.as_ptr(),
                    c"shader.cu".as_ptr(),
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                ),
                "creating the program",
            )?;
            let failed = (rtc.compile)(program, 0, std::ptr::null());
            let result = if failed != 0 {
                let mut n = 0;
                (rtc.log_size)(program, &mut n);
                let mut log = vec![0u8; n.max(1)];
                (rtc.log)(program, log.as_mut_ptr().cast());
                Err(Error::internal(format!("shader did not compile: {}", String::from_utf8_lossy(&log))))
            } else {
                let mut n = 0;
                check((rtc.code_size)(program, &mut n), "sizing the code").and_then(|()| {
                    let mut code = vec![0u8; n];
                    check((rtc.code)(program, code.as_mut_ptr()), "reading the code").map(|()| code)
                })
            };
            (rtc.destroy)(&mut program);
            result
        }
    }
}

impl Hal for Dev {
    fn new_buffer(&self, size: u64, host: bool, _read_back: bool) -> Result<Box<dyn HalBuffer>, Error> {
        let ctx = self.0.clone();
        ctx.current();
        let n = (size.div_ceil(4) as usize * 4).max(4);
        let (mut address, mut pointer) = (0u64, null_mut::<u8>());
        unsafe {
            if host {
                // DEVICEMAP: the same number on both.
                check((ctx.api.run.host_alloc)(&mut pointer, n, 2), "allocating host memory")?;
                address = pointer as u64;
            } else {
                check((ctx.api.run.mem_alloc)(&mut address, n), "allocating a buffer")?;
            }
        }
        Ok(Box::new(Buf { ctx, address, host: pointer }))
    }

    fn new_layout(&self, _entries: &[LayoutEntry]) -> Result<Box<dyn HalLayout>, Error> {
        Ok(Box::new(Layout))
    }

    fn new_pipeline(
        &self,
        shader: &ShaderInfo<'_>,
        _layouts: &[&dyn HalLayout],
    ) -> Result<Box<dyn HalPipeline>, Error> {
        let info = cgen::emit(shader.module, shader.entry, Dialect::Cuda)
            .map_err(|e| Error::validation(format!("shader error: {e}")))?;
        let ctx = self.0.clone();
        ctx.current();
        let code = self.compile(&info.text)?;
        let (mut module, mut function) = (null_mut(), null_mut());
        unsafe {
            check((ctx.api.run.module_load)(&mut module, code.as_ptr()), "loading the kernel")?;
            let found = (ctx.api.run.module_function)(&mut function, module, c"cs_main".as_ptr());
            if found != 0 {
                (ctx.api.run.module_unload)(module);
                check(found, "finding the kernel")?;
            }
        }
        Ok(Box::new(Pipe { ctx, module, function, info }))
    }

    fn new_bind_group(
        &self,
        _layout: &dyn HalLayout,
        entries: &[BindEntry<'_>],
    ) -> Result<Box<dyn HalBindGroup>, Error> {
        Ok(Box::new(Group(
            entries
                .iter()
                .map(|e| Entry {
                    binding: e.binding,
                    address: down::<Buf>(e.buffer.as_any()).address + e.offset,
                    size: e.size,
                })
                .collect(),
        )))
    }

    fn submit(&self, ops: &[Op<'_>]) -> Result<Box<dyn HalFence>, Error> {
        let ctx = self.0.clone();
        ctx.current();
        let api = &ctx.api;
        let stream = ctx.stream;
        for op in ops {
            match op {
                Op::Copy { src, dst, src_offset, dst_offset, size } => {
                    let (s, d) = (down::<Buf>(src.as_any()), down::<Buf>(dst.as_any()));
                    unsafe {
                        check(
                            api.moves.copy(
                                api.hip,
                                d.address + dst_offset,
                                s.address + src_offset,
                                *size as usize,
                                stream,
                            ),
                            "copying",
                        )?;
                    }
                }
                Op::Clear { buffer, offset, size } => {
                    let b = down::<Buf>(buffer.as_any());
                    unsafe { check(api.moves.zero(b.address + offset, *size as usize, stream), "clearing")? };
                }
                Op::Dispatch { pipeline, sets, groups } => {
                    if groups.contains(&0) {
                        continue;
                    }
                    let p = down::<Pipe>(pipeline.as_any());
                    let mut addresses = vec![0u64; p.info.slots.len()];
                    let mut meta = vec![0u32; p.info.meta_words as usize];
                    for (i, s) in p.info.slots.iter().enumerate() {
                        let g = down::<Group>(sets[s.group as usize].as_any());
                        let e = g.0.iter().find(|e| e.binding == s.binding).expect("the bind group matches the layout");
                        addresses[i] = e.address;
                        meta[i] = e.size.min(u64::from(u32::MAX)) as u32;
                    }
                    let n = p.info.slots.len();
                    meta[n..n + 3].copy_from_slice(groups);
                    // One pointer per parameter: the buffer addresses, then the meta struct itself.
                    let mut params: Vec<*mut c_void> = addresses.iter_mut().map(|a| (a as *mut u64).cast()).collect();
                    params.push(meta.as_mut_ptr().cast());
                    let [x, y, z] = p.info.workgroup_size;
                    unsafe {
                        check(
                            (api.run.launch)(
                                p.function,
                                groups[0],
                                groups[1],
                                groups[2],
                                x,
                                y,
                                z,
                                0,
                                stream,
                                params.as_mut_ptr(),
                                null_mut(),
                            ),
                            "launching the kernel",
                        )?;
                    }
                }
                Op::InitTexture { .. } | Op::Render { .. } | Op::CopyTexture { .. } => {}
            }
        }
        let mut event = null_mut();
        unsafe { check((api.run.event_create)(&mut event, 0), "creating an event")? };
        let fence = Fence { ctx: ctx.clone(), event };
        unsafe { check((api.run.event_record)(event, stream), "recording an event")? };
        Ok(Box::new(fence))
    }

    fn wait_idle(&self) {
        self.0.current();
        unsafe { (self.0.api.run.stream_wait)(self.0.stream) };
    }
}
