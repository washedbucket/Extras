//! The Direct3D 12 backend (Windows 10 and newer, and Wine through vkd3d). Shaders are HLSL made by `wgsl::cgen`,
//! compiled with `D3DCompile`; every buffer is bound as a root-signature UAV (raw `RWByteAddressBuffer`), the byte
//! sizes and the workgroup counts travel as root constants, so the shader can bounds-check like WebGPU wants.
//!
//! Buffers rest in the UNORDERED_ACCESS state. A copy moves its buffers to a copy state and back around itself, and a
//! UAV barrier follows every dispatch, so each operation sees the writes of the one before it.

use std::any::Any;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::call;
use crate::com::{self, Guid, Hresult, Obj, compile_hlsl, error, failed};
use crate::hal::*;
use crate::types::*;
use crate::wgsl::cgen::{self, Dialect};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn round4(n: u64) -> u64 {
    n.div_ceil(4) * 4
}

const IID_DEVICE: Guid = Guid(0x189819f1, 0x1db6, 0x4b57, [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7]);
const IID_ROOT_SIGNATURE: Guid = Guid(0xc54a6b66, 0x72df, 0x4ee8, [0x8b, 0xe5, 0xa9, 0x46, 0xa1, 0x42, 0x92, 0x14]);
const IID_COMMAND_QUEUE: Guid = Guid(0x0ec870a6, 0x5d7e, 0x4c22, [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed]);
const IID_COMMAND_ALLOCATOR: Guid = Guid(0x6102dee4, 0xaf59, 0x4b09, [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24]);
const IID_COMMAND_LIST: Guid = Guid(0x5b160d0f, 0xac1b, 0x4185, [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55]);
const IID_FENCE: Guid = Guid(0x0a753dcf, 0xc4d8, 0x4b91, [0xad, 0xf6, 0xbe, 0x5a, 0x60, 0xd9, 0x5a, 0x76]);
const IID_RESOURCE: Guid = Guid(0x696442be, 0xa72e, 0x4059, [0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad]);
const IID_PIPELINE_STATE: Guid = Guid(0x765a30f3, 0xf624, 0x4c6f, [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45]);

/// Vtable positions (IUnknown is 0..3, ID3D12Object adds 4 more).
const DEV_CREATE_COMMAND_QUEUE: usize = 8;
const DEV_CREATE_COMMAND_ALLOCATOR: usize = 9;
const DEV_CREATE_COMPUTE_PIPELINE_STATE: usize = 11;
const DEV_CREATE_COMMAND_LIST: usize = 12;
const DEV_CREATE_ROOT_SIGNATURE: usize = 16;
const DEV_CREATE_COMMITTED_RESOURCE: usize = 27;
const DEV_CREATE_FENCE: usize = 36;
const QUEUE_EXECUTE_COMMAND_LISTS: usize = 10;
const QUEUE_SIGNAL: usize = 14;
const ALLOCATOR_RESET: usize = 8;
const LIST_CLOSE: usize = 9;
const LIST_RESET: usize = 10;
const LIST_DISPATCH: usize = 14;
const LIST_COPY_BUFFER_REGION: usize = 15;
const LIST_SET_PIPELINE_STATE: usize = 25;
const LIST_RESOURCE_BARRIER: usize = 26;
const LIST_SET_COMPUTE_ROOT_SIGNATURE: usize = 29;
const LIST_SET_COMPUTE_ROOT_32BIT_CONSTANTS: usize = 35;
const LIST_SET_COMPUTE_ROOT_UNORDERED_ACCESS_VIEW: usize = 41;
const FENCE_GET_COMPLETED_VALUE: usize = 8;
const FENCE_SET_EVENT_ON_COMPLETION: usize = 9;
const RESOURCE_MAP: usize = 8;
const RESOURCE_UNMAP: usize = 9;
const RESOURCE_GET_GPU_VIRTUAL_ADDRESS: usize = 11;
const BLOB_GET_BUFFER_POINTER: usize = 3;
const BLOB_GET_BUFFER_SIZE: usize = 4;

const STATE_UAV: u32 = 0x8;
const STATE_COPY_DEST: u32 = 0x400;
const STATE_COPY_SOURCE: u32 = 0x800;
const STATE_GENERIC_READ: u32 = 0xAC3;
const HEAP_DEFAULT: u32 = 1;
const HEAP_UPLOAD: u32 = 2;
const HEAP_READBACK: u32 = 3;

/// Most buffers one shader may bind: a root UAV costs two of the 64 root dwords and the meta array needs the rest.
const MAX_SLOTS: usize = 16;
/// The zero source for clears; clearing a bigger range takes several copies.
const ZERO_BYTES: u64 = 4 << 20;

#[repr(C)]
struct HeapProps {
    ty: u32,
    cpu_page: u32,
    pool: u32,
    creation_mask: u32,
    visible_mask: u32,
}

#[repr(C)]
struct ResourceDesc {
    dimension: u32,
    alignment: u64,
    width: u64,
    height: u32,
    depth: u16,
    mips: u16,
    format: u32,
    samples: u32,
    quality: u32,
    layout: u32,
    flags: u32,
}

#[repr(C)]
struct QueueDesc {
    ty: u32,
    priority: i32,
    flags: u32,
    node_mask: u32,
}

#[repr(C)]
struct Barrier {
    ty: u32,
    flags: u32,
    resource: *mut c_void,
    subresource: u32,
    before: u32,
    after: u32,
}

#[repr(C)]
struct RootParam {
    ty: u32,
    /// Descriptor: register | space << 32. Constants: the same, then the dword count in the next word.
    a: u64,
    b: u64,
    visibility: u32,
}

#[repr(C)]
struct RootDesc {
    count: u32,
    params: *const RootParam,
    samplers: u32,
    sampler_ptr: *const c_void,
    flags: u32,
}

#[repr(C)]
struct PipelineDesc {
    root: *mut c_void,
    cs_code: *const u8,
    cs_len: usize,
    node_mask: u32,
    cache: *const c_void,
    cache_len: usize,
    flags: u32,
}

#[repr(C)]
struct Range {
    begin: usize,
    end: usize,
}

type CreateDevice = unsafe extern "system" fn(*mut c_void, u32, *const Guid, *mut *mut c_void) -> Hresult;
type SerializeRoot = unsafe extern "system" fn(*const RootDesc, u32, *mut *mut c_void, *mut *mut c_void) -> Hresult;

pub fn seeds() -> Vec<Seed> {
    let Some(create) = com::load::<CreateDevice>("d3d12.dll", "D3D12CreateDevice") else { return Vec::new() };
    let mut out = Vec::new();
    for a in com::adapters() {
        // Asking for no device only checks that feature level 11_0 is available.
        if failed(unsafe { create(a.obj.get(), 0xb000, &IID_DEVICE, std::ptr::null_mut()) }) {
            continue;
        }
        let limits = Limits {
            max_bind_groups: 8,
            max_bindings_per_bind_group: 1000,
            max_storage_buffers_per_shader_stage: MAX_SLOTS as u32,
            max_uniform_buffers_per_shader_stage: MAX_SLOTS as u32,
            max_uniform_buffer_binding_size: 65536,
            max_storage_buffer_binding_size: 1 << 31,
            min_uniform_buffer_offset_alignment: 256,
            min_storage_buffer_offset_alignment: 256,
            max_buffer_size: 1 << 31,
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
            backend: Backend::Dx12,
        };
        let adapter = a.obj.clone();
        out.push(Seed { info, limits, open: Box::new(move || open(&adapter).map(|d| d as Arc<dyn Hal>)) });
    }
    out
}

/// A command allocator with the list that records into it; reused after its submission finished.
struct Slot {
    allocator: Obj,
    list: Obj,
}

struct Dev {
    device: Obj,
    queue: Obj,
    fence: Obj,
    /// The last value signalled on the fence. Holding the lock also serialises use of the queue.
    value: Mutex<u64>,
    free: Mutex<Vec<Slot>>,
    zero: Obj,
    serialize: SerializeRoot,
}

unsafe impl Send for Dev {}
unsafe impl Sync for Dev {}

fn open(adapter: &Obj) -> Result<Arc<Dev>, String> {
    let create = com::load::<CreateDevice>("d3d12.dll", "D3D12CreateDevice").ok_or("d3d12.dll is not available")?;
    let serialize = com::load::<SerializeRoot>("d3d12.dll", "D3D12SerializeRootSignature")
        .ok_or("D3D12SerializeRootSignature is missing")?;
    unsafe {
        let mut dev = std::ptr::null_mut();
        let hr = create(adapter.get(), 0xb000, &IID_DEVICE, &mut dev);
        if failed(hr) || dev.is_null() {
            return Err(format!("D3D12CreateDevice failed ({:#010x})", hr as u32));
        }
        let device = Obj(dev);
        let desc = QueueDesc { ty: 0, priority: 0, flags: 0, node_mask: 0 };
        let mut queue = std::ptr::null_mut();
        let hr = call!(
            device.get(),
            DEV_CREATE_COMMAND_QUEUE,
            fn(*const QueueDesc, *const Guid, *mut *mut c_void) -> Hresult,
            &desc,
            &IID_COMMAND_QUEUE,
            &mut queue
        );
        if failed(hr) {
            return Err(format!("CreateCommandQueue failed ({:#010x})", hr as u32));
        }
        let queue = Obj(queue);
        let mut fence = std::ptr::null_mut();
        let hr = call!(
            device.get(),
            DEV_CREATE_FENCE,
            fn(u64, u32, *const Guid, *mut *mut c_void) -> Hresult,
            0,
            0,
            &IID_FENCE,
            &mut fence
        );
        if failed(hr) {
            return Err(format!("CreateFence failed ({:#010x})", hr as u32));
        }
        let fence = Obj(fence);
        let zero = new_resource(&device, ZERO_BYTES, HEAP_UPLOAD).map_err(|e| e.to_string())?;
        Ok(Arc::new(Dev { device, queue, fence, value: Mutex::new(0), free: Mutex::new(Vec::new()), zero, serialize }))
    }
}

/// A committed buffer in the given kind of heap.
fn new_resource(device: &Obj, size: u64, heap: u32) -> Result<Obj, Error> {
    let props = HeapProps { ty: heap, cpu_page: 0, pool: 0, creation_mask: 1, visible_mask: 1 };
    let desc = ResourceDesc {
        dimension: 1,
        alignment: 0,
        width: round4(size).max(4),
        height: 1,
        depth: 1,
        mips: 1,
        format: 0,
        samples: 1,
        quality: 0,
        layout: 1,
        flags: if heap == HEAP_DEFAULT { 0x4 } else { 0 },
    };
    let state = match heap {
        HEAP_UPLOAD => STATE_GENERIC_READ,
        HEAP_READBACK => STATE_COPY_DEST,
        _ => STATE_UAV,
    };
    let mut res = std::ptr::null_mut();
    let hr = unsafe {
        call!(
            device.get(),
            DEV_CREATE_COMMITTED_RESOURCE,
            fn(
                *const HeapProps,
                u32,
                *const ResourceDesc,
                u32,
                *const c_void,
                *const Guid,
                *mut *mut c_void,
            ) -> Hresult,
            &props,
            0,
            &desc,
            state,
            std::ptr::null(),
            &IID_RESOURCE,
            &mut res
        )
    };
    if failed(hr) {
        return Err(error("CreateCommittedResource", hr));
    }
    Ok(Obj(res))
}

impl Dev {
    fn slot(&self) -> Result<Slot, Error> {
        if let Some(s) = lock(&self.free).pop() {
            return Ok(s);
        }
        unsafe {
            let mut alloc = std::ptr::null_mut();
            let hr = call!(
                self.device.get(),
                DEV_CREATE_COMMAND_ALLOCATOR,
                fn(u32, *const Guid, *mut *mut c_void) -> Hresult,
                0,
                &IID_COMMAND_ALLOCATOR,
                &mut alloc
            );
            if failed(hr) {
                return Err(error("CreateCommandAllocator", hr));
            }
            let allocator = Obj(alloc);
            let mut list = std::ptr::null_mut();
            let hr = call!(
                self.device.get(),
                DEV_CREATE_COMMAND_LIST,
                fn(u32, u32, *mut c_void, *mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
                0,
                0,
                allocator.get(),
                std::ptr::null_mut(),
                &IID_COMMAND_LIST,
                &mut list
            );
            if failed(hr) {
                return Err(error("CreateCommandList", hr));
            }
            let list = Obj(list);
            // A new list starts open; every use below begins with Reset, which needs it closed.
            call!(list.get(), LIST_CLOSE, fn() -> Hresult);
            Ok(Slot { allocator, list })
        }
    }

    fn completed(&self) -> u64 {
        unsafe { call!(self.fence.get(), FENCE_GET_COMPLETED_VALUE, fn() -> u64) }
    }

    fn wait_value(&self, value: u64, timeout_ns: u64) -> Wait {
        if self.completed() >= value {
            return Wait::Done;
        }
        unsafe {
            let event = com::CreateEventA(std::ptr::null(), 0, 0, std::ptr::null());
            if event.is_null() {
                return Wait::Lost;
            }
            let hr =
                call!(self.fence.get(), FENCE_SET_EVENT_ON_COMPLETION, fn(u64, *mut c_void) -> Hresult, value, event);
            let r = if failed(hr) {
                Wait::Lost
            } else {
                let ms = if timeout_ns == u64::MAX {
                    u32::MAX
                } else {
                    timeout_ns.div_ceil(1_000_000).min(u64::from(u32::MAX - 1)) as u32
                };
                match com::WaitForSingleObject(event, ms) {
                    com::WAIT_OBJECT_0 => Wait::Done,
                    com::WAIT_TIMEOUT => Wait::Timeout,
                    _ => Wait::Lost,
                }
            };
            com::CloseHandle(event);
            r
        }
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Buffers, layouts, bind groups, pipelines
struct Buf {
    res: Obj,
    va: u64,
    heap: u32,
}

impl HalBuffer for Buf {
    fn host(&self) -> bool {
        self.heap != HEAP_DEFAULT
    }
    fn map(&self) -> *mut u8 {
        // An upload buffer is never read by the CPU; saying so lets the driver skip cache work.
        let none = Range { begin: 0, end: 0 };
        let mut p = std::ptr::null_mut::<c_void>();
        let read = if self.heap == HEAP_UPLOAD { &none as *const Range } else { std::ptr::null() };
        let hr = unsafe {
            call!(self.res.get(), RESOURCE_MAP, fn(u32, *const Range, *mut *mut c_void) -> Hresult, 0, read, &mut p)
        };
        if failed(hr) { std::ptr::null_mut() } else { p as *mut u8 }
    }
    fn unmap(&self) {
        // A readback buffer is never written by the CPU.
        let none = Range { begin: 0, end: 0 };
        let written = if self.heap == HEAP_READBACK { &none as *const Range } else { std::ptr::null() };
        unsafe { call!(self.res.get(), RESOURCE_UNMAP, fn(u32, *const Range) -> (), 0, written) };
    }
    /// Committed resources are zeroed by the runtime.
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
    va: u64,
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
    pso: Obj,
    root: Obj,
    shader: cgen::Shader,
}

impl HalPipeline for Pipe {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Fence {
    dev: Arc<Dev>,
    value: u64,
    slot: Option<Slot>,
    /// Scratch resources the submission uses, freed with the fence.
    _keep: Vec<Obj>,
}

impl HalFence for Fence {
    fn done(&self) -> bool {
        self.dev.completed() >= self.value
    }
    fn wait(&self, timeout_ns: u64) -> Wait {
        self.dev.wait_value(self.value, timeout_ns)
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            // The allocator may only be reset once the GPU is done with it.
            self.dev.wait_value(self.value, u64::MAX);
            lock(&self.dev.free).push(slot);
        }
    }
}

/// Moves a resource between states around a copy. Only the default heap has states to change.
fn transition(list: &Obj, res: &Obj, before: u32, after: u32) {
    let b = Barrier { ty: 0, flags: 0, resource: res.get(), subresource: 0xFFFF_FFFF, before, after };
    unsafe { call!(list.get(), LIST_RESOURCE_BARRIER, fn(u32, *const Barrier) -> (), 1, &b) };
}

fn uav_barrier(list: &Obj) {
    let b = Barrier { ty: 2, flags: 0, resource: std::ptr::null_mut(), subresource: 0, before: 0, after: 0 };
    unsafe { call!(list.get(), LIST_RESOURCE_BARRIER, fn(u32, *const Barrier) -> (), 1, &b) };
}

fn copy_region(list: &Obj, dst: &Obj, dst_offset: u64, src: &Obj, src_offset: u64, size: u64) {
    unsafe {
        call!(
            list.get(),
            LIST_COPY_BUFFER_REGION,
            fn(*mut c_void, u64, *mut c_void, u64, u64) -> (),
            dst.get(),
            dst_offset,
            src.get(),
            src_offset,
            size
        )
    };
}

impl Hal for Dev {
    fn new_buffer(&self, size: u64, host: bool, read_back: bool) -> Result<Box<dyn HalBuffer>, Error> {
        let heap = if !host {
            HEAP_DEFAULT
        } else if read_back {
            HEAP_READBACK
        } else {
            HEAP_UPLOAD
        };
        let res = new_resource(&self.device, size, heap)?;
        let va = unsafe { call!(res.get(), RESOURCE_GET_GPU_VIRTUAL_ADDRESS, fn() -> u64) };
        Ok(Box::new(Buf { res, va, heap }))
    }

    fn new_layout(&self, _entries: &[LayoutEntry]) -> Result<Box<dyn HalLayout>, Error> {
        Ok(Box::new(Layout))
    }

    fn new_pipeline(
        &self,
        shader: &ShaderInfo<'_>,
        _layouts: &[&dyn HalLayout],
    ) -> Result<Box<dyn HalPipeline>, Error> {
        let sh = cgen::emit(shader.module, shader.entry, Dialect::HlslUav)
            .map_err(|e| Error::validation(format!("shader error: {e}")))?;
        if sh.slots.len() > MAX_SLOTS {
            return Err(Error::validation(format!(
                "the shader binds {} buffers, Direct3D 12 allows {MAX_SLOTS} here",
                sh.slots.len()
            )));
        }
        let code = compile_hlsl(&sh.text, "cs_main", "cs_5_0")
            .map_err(|e| Error::internal(format!("HLSL compile failed: {e}")))?;
        unsafe {
            // One root UAV per buffer (register u#), then the meta array as root constants (register b0).
            let mut params: Vec<RootParam> =
                sh.slots.iter().map(|s| RootParam { ty: 4, a: u64::from(s.register), b: 0, visibility: 0 }).collect();
            params.push(RootParam { ty: 1, a: 0, b: u64::from(sh.meta_words), visibility: 0 });
            let desc = RootDesc {
                count: params.len() as u32,
                params: params.as_ptr(),
                samplers: 0,
                sampler_ptr: std::ptr::null(),
                flags: 0,
            };
            let (mut blob, mut errs) = (std::ptr::null_mut(), std::ptr::null_mut());
            let hr = (self.serialize)(&desc, 1, &mut blob, &mut errs);
            let (blob, _errs) = (Obj(blob), Obj(errs));
            if failed(hr) {
                return Err(error("D3D12SerializeRootSignature", hr));
            }
            let (p, n) = (
                call!(blob.get(), BLOB_GET_BUFFER_POINTER, fn() -> *const u8),
                call!(blob.get(), BLOB_GET_BUFFER_SIZE, fn() -> usize),
            );
            let mut root = std::ptr::null_mut();
            let hr = call!(
                self.device.get(),
                DEV_CREATE_ROOT_SIGNATURE,
                fn(u32, *const u8, usize, *const Guid, *mut *mut c_void) -> Hresult,
                0,
                p,
                n,
                &IID_ROOT_SIGNATURE,
                &mut root
            );
            if failed(hr) {
                return Err(error("CreateRootSignature", hr));
            }
            let root = Obj(root);
            let pd = PipelineDesc {
                root: root.get(),
                cs_code: code.as_ptr(),
                cs_len: code.len(),
                node_mask: 0,
                cache: std::ptr::null(),
                cache_len: 0,
                flags: 0,
            };
            let mut pso = std::ptr::null_mut();
            let hr = call!(
                self.device.get(),
                DEV_CREATE_COMPUTE_PIPELINE_STATE,
                fn(*const PipelineDesc, *const Guid, *mut *mut c_void) -> Hresult,
                &pd,
                &IID_PIPELINE_STATE,
                &mut pso
            );
            if failed(hr) {
                return Err(error("CreateComputePipelineState", hr));
            }
            Ok(Box::new(Pipe { pso: Obj(pso), root, shader: sh }))
        }
    }

    fn new_bind_group(
        &self,
        _layout: &dyn HalLayout,
        entries: &[BindEntry<'_>],
    ) -> Result<Box<dyn HalBindGroup>, Error> {
        let entries = entries
            .iter()
            .map(|e| {
                let b = down::<Buf>(e.buffer.as_any());
                Entry { binding: e.binding, va: b.va + e.offset, size: e.size }
            })
            .collect();
        Ok(Box::new(Group { entries }))
    }

    fn submit(&self, ops: &[Op<'_>]) -> Result<Box<dyn HalFence>, Error> {
        let slot = self.slot()?;
        // Intermediate buffers for copies inside one buffer; they must outlive the submission.
        let mut keep: Vec<Obj> = Vec::new();
        if let Err(e) = self.record(&slot, ops, &mut keep) {
            // The list may still be open; closing it makes the slot reusable.
            unsafe { call!(slot.list.get(), LIST_CLOSE, fn() -> Hresult) };
            lock(&self.free).push(slot);
            return Err(e);
        }
        let list = slot.list.get();
        let mut v = lock(&self.value);
        unsafe { call!(self.queue.get(), QUEUE_EXECUTE_COMMAND_LISTS, fn(u32, *const *mut c_void) -> (), 1, &list) };
        *v += 1;
        let value = *v;
        let hr =
            unsafe { call!(self.queue.get(), QUEUE_SIGNAL, fn(*mut c_void, u64) -> Hresult, self.fence.get(), value) };
        drop(v);
        if failed(hr) {
            return Err(error("ID3D12CommandQueue::Signal", hr));
        }
        Ok(Box::new(Fence { dev: self.arc(), value, slot: Some(slot), _keep: keep }))
    }

    fn wait_idle(&self) {
        let v = *lock(&self.value);
        self.wait_value(v, u64::MAX);
    }
}

impl Dev {
    /// Records the operations into the slot's list and closes it.
    fn record(&self, slot: &Slot, ops: &[Op<'_>], temps: &mut Vec<Obj>) -> Result<(), Error> {
        let list = &slot.list;
        unsafe {
            let hr = call!(slot.allocator.get(), ALLOCATOR_RESET, fn() -> Hresult);
            if failed(hr) {
                return Err(error("ID3D12CommandAllocator::Reset", hr));
            }
            let hr = call!(
                list.get(),
                LIST_RESET,
                fn(*mut c_void, *mut c_void) -> Hresult,
                slot.allocator.get(),
                std::ptr::null_mut()
            );
            if failed(hr) {
                return Err(error("ID3D12GraphicsCommandList::Reset", hr));
            }
            for op in ops {
                match op {
                    Op::Copy { src, dst, src_offset, dst_offset, size } => {
                        let (s, d) = (down::<Buf>(src.as_any()), down::<Buf>(dst.as_any()));
                        if s.res.get() == d.res.get() {
                            // One resource cannot be in both copy states; bounce through a scratch buffer.
                            let tmp = new_resource(&self.device, *size, HEAP_DEFAULT)?;
                            transition(list, &s.res, STATE_UAV, STATE_COPY_SOURCE);
                            copy_region(list, &tmp, 0, &s.res, *src_offset, *size);
                            transition(list, &s.res, STATE_COPY_SOURCE, STATE_COPY_DEST);
                            transition(list, &tmp, STATE_UAV, STATE_COPY_SOURCE);
                            copy_region(list, &s.res, *dst_offset, &tmp, 0, *size);
                            transition(list, &s.res, STATE_COPY_DEST, STATE_UAV);
                            temps.push(tmp);
                            continue;
                        }
                        if s.heap == HEAP_DEFAULT {
                            transition(list, &s.res, STATE_UAV, STATE_COPY_SOURCE);
                        }
                        if d.heap == HEAP_DEFAULT {
                            transition(list, &d.res, STATE_UAV, STATE_COPY_DEST);
                        }
                        copy_region(list, &d.res, *dst_offset, &s.res, *src_offset, *size);
                        if s.heap == HEAP_DEFAULT {
                            transition(list, &s.res, STATE_COPY_SOURCE, STATE_UAV);
                        }
                        if d.heap == HEAP_DEFAULT {
                            transition(list, &d.res, STATE_COPY_DEST, STATE_UAV);
                        }
                    }
                    Op::Clear { buffer, offset, size } => {
                        let b = down::<Buf>(buffer.as_any());
                        if b.heap == HEAP_DEFAULT {
                            transition(list, &b.res, STATE_UAV, STATE_COPY_DEST);
                        }
                        let (mut at, end) = (*offset, offset + size);
                        while at < end {
                            let n = (end - at).min(ZERO_BYTES);
                            copy_region(list, &b.res, at, &self.zero, 0, n);
                            at += n;
                        }
                        if b.heap == HEAP_DEFAULT {
                            transition(list, &b.res, STATE_COPY_DEST, STATE_UAV);
                        }
                    }
                    Op::InitTexture { .. } | Op::Render { .. } | Op::CopyTexture { .. } => {}
                    Op::Dispatch { pipeline, sets, groups } => {
                        let p = down::<Pipe>(pipeline.as_any());
                        call!(list.get(), LIST_SET_COMPUTE_ROOT_SIGNATURE, fn(*mut c_void) -> (), p.root.get());
                        call!(list.get(), LIST_SET_PIPELINE_STATE, fn(*mut c_void) -> (), p.pso.get());
                        let mut meta = vec![0u32; p.shader.meta_words as usize];
                        for (i, s) in p.shader.slots.iter().enumerate() {
                            let g = down::<Group>(sets[s.group as usize].as_any());
                            let e = g
                                .entries
                                .iter()
                                .find(|e| e.binding == s.binding)
                                .expect("the bind group matches the layout");
                            call!(
                                list.get(),
                                LIST_SET_COMPUTE_ROOT_UNORDERED_ACCESS_VIEW,
                                fn(u32, u64) -> (),
                                i as u32,
                                e.va
                            );
                            meta[i] = e.size.min(u64::from(u32::MAX)) as u32;
                        }
                        let n = p.shader.slots.len();
                        meta[n..n + 3].copy_from_slice(groups);
                        call!(
                            list.get(),
                            LIST_SET_COMPUTE_ROOT_32BIT_CONSTANTS,
                            fn(u32, u32, *const u32, u32) -> (),
                            n as u32,
                            meta.len() as u32,
                            meta.as_ptr(),
                            0
                        );
                        call!(list.get(), LIST_DISPATCH, fn(u32, u32, u32) -> (), groups[0], groups[1], groups[2]);
                        uav_barrier(list);
                    }
                }
            }
            let hr = call!(list.get(), LIST_CLOSE, fn() -> Hresult);
            if failed(hr) {
                return Err(error("ID3D12GraphicsCommandList::Close", hr));
            }
        }
        Ok(())
    }

    /// The `Arc` this device lives in (see the same helper in the Vulkan backend).
    fn arc(&self) -> Arc<Dev> {
        // SAFETY: every `Dev` is created by `open` inside an `Arc`, and `&self` only exists through that `Arc`.
        unsafe {
            Arc::increment_strong_count(self as *const Dev);
            Arc::from_raw(self as *const Dev)
        }
    }
}
