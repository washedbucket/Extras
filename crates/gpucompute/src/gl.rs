//! OpenGL 4.4 compute (WGL on Windows, surfaceless EGL elsewhere), loaded at run time. A context belongs to one
//! thread, so each device owns a thread and every GL call is sent to it.

use std::any::Any;
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use crate::hal::*;
use crate::types::*;
use crate::vk::dl;
use crate::wgsl::cgen::{self, Dialect};

const COMPUTE_SHADER: u32 = 0x91B9;
const COMPILE_STATUS: u32 = 0x8B81;
const LINK_STATUS: u32 = 0x8B82;
const STORAGE: u32 = 0x90D2;
const COPY_READ: u32 = 0x8F36;
const COPY_WRITE: u32 = 0x8F37;
/// MAP_READ, MAP_WRITE, MAP_PERSISTENT, MAP_COHERENT.
const PERSISTENT: u32 = 0x1 | 0x2 | 0x40 | 0x80;
const CLIENT_STORAGE: u32 = 0x200;
const STREAM_DRAW: u32 = 0x88E0;
const R32UI: u32 = 0x8236;
const RED_INTEGER: u32 = 0x8D94;
const UNSIGNED_INT: u32 = 0x1405;
const SYNC_DONE: u32 = 0x9117;
const TIMEOUT_EXPIRED: u32 = 0x911B;
const WAIT_FAILED: u32 = 0x911D;

macro_rules! functions {
    ($($f:ident = $name:literal ($($a:ty),*) $(-> $r:ty)?;)*) => {
        struct Gl { $($f: unsafe extern "system" fn($($a),*) $(-> $r)?,)* }
        impl Gl {
            fn load(get: &dyn Fn(&str) -> *mut c_void) -> Result<Gl, String> {
                Ok(Gl {
                    $($f: {
                        let p = get($name);
                        if p.is_null() {
                            return Err(format!("OpenGL lacks {}", $name));
                        }
                        unsafe { std::mem::transmute::<*mut c_void, unsafe extern "system" fn($($a),*) $(-> $r)?>(p) }
                    },)*
                })
            }
        }
    };
}

functions! {
    get_string = "glGetString"(u32) -> *const c_char;
    get_integer = "glGetIntegerv"(u32, *mut i32);
    get_integer_at = "glGetIntegeri_v"(u32, u32, *mut i32);
    get_integer64 = "glGetInteger64v"(u32, *mut i64);
    get_error = "glGetError"() -> u32;
    create_shader = "glCreateShader"(u32) -> u32;
    shader_source = "glShaderSource"(u32, i32, *const *const c_char, *const i32);
    compile_shader = "glCompileShader"(u32);
    shader_int = "glGetShaderiv"(u32, u32, *mut i32);
    shader_log = "glGetShaderInfoLog"(u32, i32, *mut i32, *mut c_char);
    delete_shader = "glDeleteShader"(u32);
    create_program = "glCreateProgram"() -> u32;
    attach_shader = "glAttachShader"(u32, u32);
    link_program = "glLinkProgram"(u32);
    program_int = "glGetProgramiv"(u32, u32, *mut i32);
    program_log = "glGetProgramInfoLog"(u32, i32, *mut i32, *mut c_char);
    delete_program = "glDeleteProgram"(u32);
    use_program = "glUseProgram"(u32);
    gen_buffers = "glGenBuffers"(i32, *mut u32);
    bind_buffer = "glBindBuffer"(u32, u32);
    buffer_storage = "glBufferStorage"(u32, isize, *const c_void, u32);
    buffer_data = "glBufferData"(u32, isize, *const c_void, u32);
    map_range = "glMapBufferRange"(u32, isize, isize, u32) -> *mut u8;
    bind_range = "glBindBufferRange"(u32, u32, u32, isize, isize);
    clear_range = "glClearBufferSubData"(u32, u32, isize, isize, u32, u32, *const c_void);
    copy_range = "glCopyBufferSubData"(u32, u32, isize, isize, isize);
    delete_buffers = "glDeleteBuffers"(i32, *const u32);
    dispatch = "glDispatchCompute"(u32, u32, u32);
    barrier = "glMemoryBarrier"(u32);
    fence = "glFenceSync"(u32, u32) -> *mut c_void;
    client_wait = "glClientWaitSync"(*mut c_void, u32, u64) -> u32;
    delete_sync = "glDeleteSync"(*mut c_void);
    flush = "glFlush"();
    finish = "glFinish"();
}

#[cfg(windows)]
fn context() -> Result<Gl, String> {
    #[repr(C)]
    #[derive(Default)]
    struct PixelFormat {
        size: u16,
        version: u16,
        flags: u32,
        rest: [u32; 8],
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExA(
            ex: u32,
            class: *const c_char,
            name: *const c_char,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: isize,
            menu: isize,
            instance: isize,
            param: *const c_void,
        ) -> isize;
        fn GetDC(window: isize) -> isize;
    }
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn ChoosePixelFormat(dc: isize, format: *const PixelFormat) -> i32;
        fn SetPixelFormat(dc: isize, index: i32, format: *const PixelFormat) -> i32;
    }
    unsafe {
        let lib = dl::open("opengl32.dll");
        if lib.is_null() {
            return Err("opengl32.dll is missing".into());
        }
        let create = dl::sym(lib, "wglCreateContext");
        let current = dl::sym(lib, "wglMakeCurrent");
        let address = dl::sym(lib, "wglGetProcAddress");
        if create.is_null() || current.is_null() || address.is_null() {
            return Err("opengl32.dll lacks WGL".into());
        }
        let create: unsafe extern "system" fn(isize) -> isize = std::mem::transmute(create);
        let current: unsafe extern "system" fn(isize, isize) -> i32 = std::mem::transmute(current);
        let address: unsafe extern "system" fn(*const c_char) -> *mut c_void = std::mem::transmute(address);
        // A message-only window (parent -3): never shown, and left out of broadcast messages.
        let window = CreateWindowExA(0, c"STATIC".as_ptr(), c"".as_ptr(), 0, 0, 0, 1, 1, -3, 0, 0, null());
        let dc = GetDC(window);
        // DRAW_TO_WINDOW | SUPPORT_OPENGL
        let format = PixelFormat { size: 40, version: 1, flags: 0x24, ..Default::default() };
        let index = ChoosePixelFormat(dc, &format);
        if index == 0 || SetPixelFormat(dc, index, &format) == 0 {
            return Err("no OpenGL pixel format".into());
        }
        let handle = create(dc);
        if handle == 0 || current(dc, handle) == 0 {
            return Err("no OpenGL context".into());
        }
        Gl::load(&|name| {
            let Ok(c) = CString::new(name) else { return null_mut() };
            let p = address(c.as_ptr());
            // 1.1 functions come from the DLL itself; some drivers answer 1, 2, 3 or -1 for "no".
            if (p as usize).wrapping_add(1) <= 4 { dl::sym(lib, name) } else { p }
        })
    }
}

#[cfg(all(unix, not(target_vendor = "apple")))]
fn context() -> Result<Gl, String> {
    unsafe {
        let lib = ["libEGL.so.1", "libEGL.so"].iter().map(|n| dl::open(n)).find(|l| !l.is_null());
        let lib = lib.ok_or("libEGL is missing")?;
        macro_rules! egl {
            ($name:literal ($($a:ty),*) -> $r:ty) => {{
                let p = dl::sym(lib, $name);
                if p.is_null() {
                    return Err(format!("libEGL lacks {}", $name));
                }
                std::mem::transmute::<*mut c_void, unsafe extern "system" fn($($a),*) -> $r>(p)
            }};
        }
        type H = *mut c_void;
        let display = egl!("eglGetDisplay"(H) -> H)(null_mut());
        if display.is_null()
            || egl!("eglInitialize"(H, *mut i32, *mut i32) -> u32)(display, null_mut(), null_mut()) == 0
        {
            return Err("no EGL display".into());
        }
        // EGL_OPENGL_API
        egl!("eglBindAPI"(u32) -> u32)(0x30A2);
        // SURFACE_TYPE = PBUFFER, RENDERABLE_TYPE = OPENGL, NONE
        let wanted = [0x3033, 1, 0x3040, 8, 0x3038];
        let (mut config, mut count) = (null_mut(), 0);
        egl!("eglChooseConfig"(H, *const i32, *mut H, i32, *mut i32) -> u32)(
            display,
            wanted.as_ptr(),
            &mut config,
            1,
            &mut count,
        );
        // CONTEXT_MAJOR_VERSION 4, CONTEXT_MINOR_VERSION 4, NONE
        let version = [0x3098, 4, 0x30FB, 4, 0x3038];
        let handle = egl!("eglCreateContext"(H, H, H, *const i32) -> H)(display, config, null_mut(), version.as_ptr());
        if count == 0
            || handle.is_null()
            || egl!("eglMakeCurrent"(H, H, H, H) -> u32)(display, null_mut(), null_mut(), handle) == 0
        {
            return Err("no OpenGL 4.4 context".into());
        }
        let address = egl!("eglGetProcAddress"(*const c_char) -> H);
        Gl::load(&|name| {
            let Ok(c) = CString::new(name) else { return null_mut() };
            address(c.as_ptr())
        })
    }
}

/// Apple stops at OpenGL 4.1, which has no compute shaders.
#[cfg(target_vendor = "apple")]
fn context() -> Result<Gl, String> {
    Err("no compute shaders".into())
}

type Job = Box<dyn FnOnce(&Gl) + Send>;

struct Thread(Mutex<Sender<Job>>);

impl Thread {
    fn start() -> Result<Arc<Thread>, String> {
        let (send, jobs) = channel::<Job>();
        let (ready, answer) = channel();
        std::thread::Builder::new()
            .name("opengl".into())
            .spawn(move || match context() {
                Ok(gl) => {
                    let _ = ready.send(Ok(()));
                    for job in jobs {
                        job(&gl);
                    }
                }
                Err(e) => {
                    let _ = ready.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        answer.recv().map_err(|e| e.to_string())??;
        Ok(Arc::new(Thread(Mutex::new(send))))
    }

    /// Runs on the GL thread without waiting.
    fn send(&self, job: impl FnOnce(&Gl) + Send + 'static) {
        if let Ok(tx) = self.0.lock() {
            let _ = tx.send(Box::new(job));
        }
    }

    /// Runs on the GL thread and returns the answer.
    fn call<R: Send + 'static>(&self, job: impl FnOnce(&Gl) -> R + Send + 'static) -> Result<R, Error> {
        let (send, receive) = channel();
        self.send(move |gl| {
            let _ = send.send(job(gl));
        });
        receive.recv().map_err(|_| Error::internal("the OpenGL thread is gone"))
    }
}

struct Info {
    name: String,
    vendor: String,
    version: String,
    major: i32,
    minor: i32,
    block: i64,
    blocks: i32,
    invocations: i32,
    shared: i32,
    size: [i32; 3],
    count: i32,
}

fn query(gl: &Gl) -> Info {
    unsafe {
        let text = |n| {
            let p = (gl.get_string)(n);
            if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
        };
        let int = |n| {
            let mut v = 0;
            (gl.get_integer)(n, &mut v);
            v
        };
        let at = |n, i| {
            let mut v = 0;
            (gl.get_integer_at)(n, i, &mut v);
            v
        };
        let mut block = 0;
        (gl.get_integer64)(0x90DE, &mut block);
        Info {
            name: text(0x1F01),
            vendor: text(0x1F00),
            version: text(0x1F02),
            major: int(0x821B),
            minor: int(0x821C),
            block,
            blocks: int(0x90DB),
            invocations: int(0x90EB),
            shared: int(0x8262),
            size: [at(0x91BF, 0), at(0x91BF, 1), at(0x91BF, 2)],
            count: at(0x91BE, 0),
        }
    }
}

pub fn seeds() -> Vec<Seed> {
    let Ok(thread) = Thread::start() else { return Vec::new() };
    let Ok(i) = thread.call(query) else { return Vec::new() };
    if (i.major, i.minor) < (4, 4) || i.blocks < 2 {
        return Vec::new();
    }
    let lower = i.name.to_lowercase();
    let device_type = if lower.contains("llvmpipe") || lower.contains("gdi generic") {
        DeviceType::Cpu
    } else if lower.contains("intel") {
        DeviceType::IntegratedGpu
    } else {
        DeviceType::DiscreteGpu
    };
    let cap = (i.block.max(0) as u64).clamp(1 << 27, 1 << 31);
    let blocks = (i.blocks - 1) as u32;
    let limits = Limits {
        max_bind_groups: 8,
        max_bindings_per_bind_group: 1000,
        max_storage_buffers_per_shader_stage: blocks,
        max_uniform_buffers_per_shader_stage: blocks,
        max_uniform_buffer_binding_size: 65536,
        max_storage_buffer_binding_size: cap,
        min_uniform_buffer_offset_alignment: 256,
        min_storage_buffer_offset_alignment: 256,
        max_buffer_size: cap,
        max_compute_workgroup_storage_size: i.shared.max(16384) as u32,
        max_compute_invocations_per_workgroup: i.invocations as u32,
        max_compute_workgroup_size_x: i.size[0] as u32,
        max_compute_workgroup_size_y: i.size[1] as u32,
        max_compute_workgroup_size_z: i.size[2] as u32,
        max_compute_workgroups_per_dimension: i.count.clamp(0, 65535) as u32,
        max_push_constant_size: 0,
    };
    let info = AdapterInfo {
        name: i.name,
        vendor: 0,
        device: 0,
        device_type,
        device_pci_bus_id: String::new(),
        driver: i.vendor,
        driver_info: i.version,
        backend: Backend::Gl,
    };
    let open = move || {
        let mut meta = 0;
        meta = thread
            .call(move |gl| {
                unsafe { (gl.gen_buffers)(1, &mut meta) };
                meta
            })
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(Dev { thread: thread.clone(), meta }) as Arc<dyn Hal>)
    };
    vec![Seed { info, limits, open: Box::new(open) }]
}

struct Dev {
    thread: Arc<Thread>,
    /// The buffer that carries each dispatch's sizes.
    meta: u32,
}

struct Buf {
    thread: Arc<Thread>,
    name: u32,
    /// The persistent mapping of a host buffer, or 0.
    pointer: usize,
}

impl HalBuffer for Buf {
    fn host(&self) -> bool {
        self.pointer != 0
    }
    fn map(&self) -> *mut u8 {
        self.pointer as *mut u8
    }
    fn unmap(&self) {}
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Drop for Buf {
    fn drop(&mut self) {
        let name = self.name;
        // Deleting also unmaps.
        self.thread.send(move |gl| unsafe { (gl.delete_buffers)(1, &name) });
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
    name: u32,
    offset: u64,
    size: u64,
}

struct Group(Vec<Entry>);

impl HalBindGroup for Group {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Pipe {
    thread: Arc<Thread>,
    program: u32,
    info: cgen::Shader,
}

impl HalPipeline for Pipe {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let program = self.program;
        self.thread.send(move |gl| unsafe { (gl.delete_program)(program) });
    }
}

struct Fence {
    thread: Arc<Thread>,
    sync: usize,
}

impl Fence {
    fn status(&self, timeout_ns: u64) -> u32 {
        let sync = self.sync;
        // 1 is SYNC_FLUSH_COMMANDS_BIT.
        self.thread
            .call(move |gl| unsafe { (gl.client_wait)(sync as *mut c_void, 1, timeout_ns) })
            .unwrap_or(WAIT_FAILED)
    }
}

impl HalFence for Fence {
    fn done(&self) -> bool {
        self.status(0) != TIMEOUT_EXPIRED
    }
    fn wait(&self, timeout_ns: u64) -> Wait {
        loop {
            // In slices, so a long wait does not keep other work from the GL thread.
            match self.status(timeout_ns.min(1_000_000)) {
                WAIT_FAILED => return Wait::Lost,
                TIMEOUT_EXPIRED if timeout_ns == u64::MAX => {}
                TIMEOUT_EXPIRED => return Wait::Timeout,
                _ => return Wait::Done,
            }
        }
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        let sync = self.sync;
        self.thread.send(move |gl| unsafe { (gl.delete_sync)(sync as *mut c_void) });
    }
}

fn build(gl: &Gl, source: &CStr) -> Result<u32, String> {
    unsafe {
        let log = |id: u32, f: unsafe extern "system" fn(u32, i32, *mut i32, *mut c_char)| {
            let mut text = vec![0u8; 4096];
            let mut n = 0;
            f(id, text.len() as i32, &mut n, text.as_mut_ptr().cast());
            String::from_utf8_lossy(&text[..(n.max(0) as usize).min(text.len())]).into_owned()
        };
        let shader = (gl.create_shader)(COMPUTE_SHADER);
        (gl.shader_source)(shader, 1, &source.as_ptr(), null());
        (gl.compile_shader)(shader);
        let mut ok = 0;
        (gl.shader_int)(shader, COMPILE_STATUS, &mut ok);
        if ok == 0 {
            let e = log(shader, gl.shader_log);
            (gl.delete_shader)(shader);
            return Err(e);
        }
        let program = (gl.create_program)();
        (gl.attach_shader)(program, shader);
        (gl.link_program)(program);
        (gl.delete_shader)(shader);
        (gl.program_int)(program, LINK_STATUS, &mut ok);
        if ok == 0 {
            let e = log(program, gl.program_log);
            (gl.delete_program)(program);
            return Err(e);
        }
        Ok(program)
    }
}

/// One operation, with every handle resolved to a GL name so it can cross to the GL thread.
enum Step {
    Clear(u32, u64, u64),
    Copy(u32, u32, u64, u64, u64),
    Dispatch { program: u32, binds: Vec<(u32, u32, u64, u64)>, meta: Vec<u32>, groups: [u32; 3] },
}

impl Hal for Dev {
    fn new_buffer(&self, size: u64, host: bool, _read_back: bool) -> Result<Box<dyn HalBuffer>, Error> {
        let n = (size.div_ceil(4) * 4).max(4) as isize;
        let (name, pointer) = self.thread.call(move |gl| unsafe {
            while (gl.get_error)() != 0 {}
            let mut name = 0;
            (gl.gen_buffers)(1, &mut name);
            (gl.bind_buffer)(STORAGE, name);
            let mut pointer = 0;
            let flags = if host { PERSISTENT | CLIENT_STORAGE } else { 0 };
            (gl.buffer_storage)(STORAGE, n, null(), flags);
            if (gl.get_error)() != 0 {
                (gl.delete_buffers)(1, &name);
                return (0, 0);
            }
            if host {
                pointer = (gl.map_range)(STORAGE, 0, n, PERSISTENT) as usize;
            }
            (name, pointer)
        })?;
        if name == 0 || (host && pointer == 0) {
            return Err(Error::out_of_memory(format!("a buffer of {size} bytes could not be created")));
        }
        Ok(Box::new(Buf { thread: self.thread.clone(), name, pointer }))
    }

    fn new_layout(&self, _entries: &[LayoutEntry]) -> Result<Box<dyn HalLayout>, Error> {
        Ok(Box::new(Layout))
    }

    fn new_pipeline(
        &self,
        shader: &ShaderInfo<'_>,
        _layouts: &[&dyn HalLayout],
    ) -> Result<Box<dyn HalPipeline>, Error> {
        let info = cgen::emit(shader.module, shader.entry, Dialect::Glsl)
            .map_err(|e| Error::validation(format!("shader error: {e}")))?;
        let source = CString::new(info.text.as_str()).map_err(|_| Error::internal("the shader text is not valid"))?;
        let program = self
            .thread
            .call(move |gl| build(gl, &source))?
            .map_err(|e| Error::internal(format!("shader did not compile: {e}")))?;
        Ok(Box::new(Pipe { thread: self.thread.clone(), program, info }))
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
                    name: down::<Buf>(e.buffer.as_any()).name,
                    offset: e.offset,
                    size: e.size,
                })
                .collect(),
        )))
    }

    fn submit(&self, ops: &[Op<'_>]) -> Result<Box<dyn HalFence>, Error> {
        let name = |b: &dyn HalBuffer| down::<Buf>(b.as_any()).name;
        let mut steps = Vec::with_capacity(ops.len());
        for op in ops {
            match op {
                Op::Copy { src, dst, src_offset, dst_offset, size } => {
                    steps.push(Step::Copy(name(*src), name(*dst), *src_offset, *dst_offset, *size))
                }
                Op::Clear { buffer, offset, size } => steps.push(Step::Clear(name(*buffer), *offset, *size)),
                Op::Dispatch { pipeline, sets, groups } => {
                    let p = down::<Pipe>(pipeline.as_any());
                    let mut binds = Vec::with_capacity(p.info.slots.len());
                    let mut meta = vec![0u32; p.info.meta_words as usize];
                    for (i, s) in p.info.slots.iter().enumerate() {
                        let g = down::<Group>(sets[s.group as usize].as_any());
                        let e = g.0.iter().find(|e| e.binding == s.binding).expect("the bind group matches the layout");
                        binds.push((s.index, e.name, e.offset, e.size));
                        meta[i] = e.size.min(u64::from(u32::MAX)) as u32;
                    }
                    let n = p.info.slots.len();
                    meta[n..n + 3].copy_from_slice(groups);
                    steps.push(Step::Dispatch { program: p.program, binds, meta, groups: *groups });
                }
                Op::InitTexture { .. } | Op::Render { .. } | Op::CopyTexture { .. } => {}
            }
        }
        let meta_buffer = self.meta;
        let sync = self.thread.call(move |gl| unsafe {
            for step in steps {
                match step {
                    Step::Clear(buffer, offset, size) => {
                        (gl.bind_buffer)(STORAGE, buffer);
                        (gl.clear_range)(
                            STORAGE,
                            R32UI,
                            offset as isize,
                            size as isize,
                            RED_INTEGER,
                            UNSIGNED_INT,
                            null(),
                        );
                    }
                    Step::Copy(src, dst, from, to, size) => {
                        (gl.bind_buffer)(COPY_READ, src);
                        (gl.bind_buffer)(COPY_WRITE, dst);
                        (gl.copy_range)(COPY_READ, COPY_WRITE, from as isize, to as isize, size as isize);
                    }
                    Step::Dispatch { program, binds, meta, groups } => {
                        (gl.use_program)(program);
                        for &(index, buffer, offset, size) in &binds {
                            (gl.bind_range)(STORAGE, index, buffer, offset as isize, size as isize);
                        }
                        (gl.bind_buffer)(STORAGE, meta_buffer);
                        (gl.buffer_data)(STORAGE, (meta.len() * 4) as isize, meta.as_ptr().cast(), STREAM_DRAW);
                        (gl.bind_range)(STORAGE, binds.len() as u32, meta_buffer, 0, (meta.len() * 4) as isize);
                        (gl.dispatch)(groups[0], groups[1], groups[2]);
                    }
                }
                // Every operation sees the writes of the one before it.
                (gl.barrier)(u32::MAX);
            }
            // SYNC_GPU_COMMANDS_COMPLETE
            let sync = (gl.fence)(SYNC_DONE, 0) as usize;
            (gl.flush)();
            sync
        })?;
        Ok(Box::new(Fence { thread: self.thread.clone(), sync }))
    }

    fn wait_idle(&self) {
        let _ = self.thread.call(|gl| unsafe { (gl.finish)() });
    }
}
