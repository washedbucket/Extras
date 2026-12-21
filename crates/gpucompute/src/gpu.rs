//! The backend-independent runtime behind the wgpu-shaped API: adapters, devices, buffers, bind groups, compute
//! pipelines, command recording, submission order, buffer mapping and error scopes. A `Hal` (Vulkan, Metal, Direct3D)
//! does the actual GPU work.
//!
//! Commands are recorded on the CPU into a list and only handed to the backend at `Queue::submit`. The backend
//! guarantees that an operation sees the writes of the one before it, which is what WebGPU promises (a dispatch sees
//! the writes of the one before it). Everything a submission uses is held by an `Arc` until its fence signals.

use std::collections::VecDeque;
use std::future::{Ready, ready};
use std::ops::{Bound, Deref, DerefMut, RangeBounds};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant as Clock};

mod render;
pub use render::*;

use crate::hal::{
    BindEntry, Draw, Hal, HalBindGroup, HalBuffer, HalFence, HalLayout, HalPipeline, LayoutEntry, Op, Seed, ShaderInfo,
    Wait,
};
use crate::types::*;
use crate::wgsl::{self, spirv::BindingKind};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn round4(n: u64) -> u64 {
    n.div_ceil(4) * 4
}

/// ---------------------------------------------------------------------------------------------------------------
/// Instance and adapters
pub struct Instance {
    seeds: Vec<Arc<Seed>>,
}

impl Default for Instance {
    fn default() -> Self {
        Instance::new(InstanceDescriptor::default())
    }
}

/// Loads the backends the descriptor allows, in the order of preference of the platform.
fn find_seeds(backends: Backends) -> Vec<Seed> {
    let mut out = Vec::new();
    #[cfg(target_vendor = "apple")]
    if backends.contains(Backends::METAL) {
        out.extend(crate::metal::seeds());
    }
    #[cfg(windows)]
    {
        if backends.contains(Backends::DX12) {
            out.extend(crate::d3d12::seeds());
        }
        if backends.contains(Backends::DX11) {
            out.extend(crate::d3d11::seeds());
        }
    }
    if backends.contains(Backends::VULKAN)
        && let Ok(v) = crate::vk::Instance::new()
    {
        out.extend(crate::vulkan::seeds(&Arc::new(v)));
    }
    if backends.contains(Backends::GL) {
        out.extend(crate::gl::seeds());
    }
    // Last, so that a graphics API stays the default: only Vulkan renders.
    if backends.contains(Backends::CUDA) {
        out.extend(crate::cuda::seeds(false));
    }
    if backends.contains(Backends::HIP) {
        out.extend(crate::cuda::seeds(true));
    }
    out
}

impl Instance {
    pub fn new(desc: InstanceDescriptor) -> Instance {
        Instance { seeds: find_seeds(desc.backends).into_iter().map(Arc::new).collect() }
    }

    pub fn enumerate_adapters(&self, backends: Backends) -> Ready<Vec<Adapter>> {
        let wanted = |b: Backend| match b {
            Backend::Vulkan => backends.contains(Backends::VULKAN),
            Backend::Metal => backends.contains(Backends::METAL),
            Backend::Dx12 => backends.contains(Backends::DX12),
            Backend::Dx11 => backends.contains(Backends::DX11),
            Backend::Cuda => backends.contains(Backends::CUDA),
            Backend::Gl => backends.contains(Backends::GL),
            Backend::Hip => backends.contains(Backends::HIP),
            _ => false,
        };
        ready(self.seeds.iter().filter(|s| wanted(s.info.backend)).map(|s| Adapter { seed: s.clone() }).collect())
    }

    pub fn request_adapter(
        &self,
        options: &RequestAdapterOptions<'_, '_>,
    ) -> Ready<Result<Adapter, RequestAdapterError>> {
        let mut all = self.enumerate_adapters(Backends::all()).into_inner();
        if options.force_fallback_adapter {
            all.retain(|a| a.seed.info.device_type == DeviceType::Cpu);
        }
        let rank = |t: DeviceType| -> u32 {
            let order = match options.power_preference {
                PowerPreference::LowPower => [
                    DeviceType::IntegratedGpu,
                    DeviceType::DiscreteGpu,
                    DeviceType::VirtualGpu,
                    DeviceType::Other,
                    DeviceType::Cpu,
                ],
                _ => [
                    DeviceType::DiscreteGpu,
                    DeviceType::IntegratedGpu,
                    DeviceType::VirtualGpu,
                    DeviceType::Other,
                    DeviceType::Cpu,
                ],
            };
            order.iter().position(|&o| o == t).unwrap_or(9) as u32
        };
        // Stable sort: among equal device types the order of `find_seeds` (native API first) stays.
        all.sort_by_key(|a| rank(a.seed.info.device_type));
        ready(all.into_iter().next().ok_or_else(|| RequestAdapterError("there is no graphics device".into())))
    }

    pub fn poll_all(&self, _force_wait: bool) -> bool {
        true
    }
}

#[derive(Clone)]
pub struct Adapter {
    seed: Arc<Seed>,
}

impl Adapter {
    pub fn get_info(&self) -> AdapterInfo {
        self.seed.info.clone()
    }
    pub fn limits(&self) -> Limits {
        self.seed.limits.clone()
    }
    pub fn features(&self) -> Features {
        Features::empty()
    }
    pub fn get_downlevel_capabilities(&self) -> DownlevelCapabilities {
        DownlevelCapabilities {
            flags: DownlevelFlags::COMPUTE_SHADERS
                | DownlevelFlags::INDIRECT_EXECUTION
                | DownlevelFlags::BUFFER_BINDINGS_NOT_16_BYTE_ALIGNED,
            limits: DownlevelLimits {},
            shader_model: ShaderModel::Sm5,
        }
    }

    pub fn request_device(&self, desc: &DeviceDescriptor<'_>) -> Ready<Result<(Device, Queue), RequestDeviceError>> {
        ready(self.open(desc))
    }

    fn open(&self, desc: &DeviceDescriptor<'_>) -> Result<(Device, Queue), RequestDeviceError> {
        if !desc.required_features.is_empty() {
            return Err(RequestDeviceError("this backend offers no optional features".into()));
        }
        let (req, have) = (&desc.required_limits, &self.seed.limits);
        let over = |name: &str, want: u64, max: u64| {
            if want > max {
                Err(RequestDeviceError(format!("the limit {name} asks for {want}, the adapter offers {max}")))
            } else {
                Ok(())
            }
        };
        over("max_bind_groups", req.max_bind_groups.into(), have.max_bind_groups.into())?;
        over(
            "max_bindings_per_bind_group",
            req.max_bindings_per_bind_group.into(),
            have.max_bindings_per_bind_group.into(),
        )?;
        over(
            "max_storage_buffers_per_shader_stage",
            req.max_storage_buffers_per_shader_stage.into(),
            have.max_storage_buffers_per_shader_stage.into(),
        )?;
        over(
            "max_uniform_buffers_per_shader_stage",
            req.max_uniform_buffers_per_shader_stage.into(),
            have.max_uniform_buffers_per_shader_stage.into(),
        )?;
        over(
            "max_uniform_buffer_binding_size",
            req.max_uniform_buffer_binding_size,
            have.max_uniform_buffer_binding_size,
        )?;
        over(
            "max_storage_buffer_binding_size",
            req.max_storage_buffer_binding_size,
            have.max_storage_buffer_binding_size,
        )?;
        over("max_buffer_size", req.max_buffer_size, have.max_buffer_size)?;
        over(
            "max_compute_workgroup_storage_size",
            req.max_compute_workgroup_storage_size.into(),
            have.max_compute_workgroup_storage_size.into(),
        )?;
        over(
            "max_compute_invocations_per_workgroup",
            req.max_compute_invocations_per_workgroup.into(),
            have.max_compute_invocations_per_workgroup.into(),
        )?;
        over(
            "max_compute_workgroup_size_x",
            req.max_compute_workgroup_size_x.into(),
            have.max_compute_workgroup_size_x.into(),
        )?;
        over(
            "max_compute_workgroup_size_y",
            req.max_compute_workgroup_size_y.into(),
            have.max_compute_workgroup_size_y.into(),
        )?;
        over(
            "max_compute_workgroup_size_z",
            req.max_compute_workgroup_size_z.into(),
            have.max_compute_workgroup_size_z.into(),
        )?;
        over(
            "max_compute_workgroups_per_dimension",
            req.max_compute_workgroups_per_dimension.into(),
            have.max_compute_workgroups_per_dimension.into(),
        )?;
        over("max_push_constant_size", req.max_push_constant_size.into(), 0)?;
        // Alignments are the other way round: the device may be stricter than asked only if the request allows it.
        if req.min_uniform_buffer_offset_alignment < have.min_uniform_buffer_offset_alignment
            || req.min_storage_buffer_offset_alignment < have.min_storage_buffer_offset_alignment
        {
            return Err(RequestDeviceError("an offset alignment limit is smaller than the adapter's".into()));
        }
        let hal = (self.seed.open)().map_err(RequestDeviceError)?;
        let inner = Arc::new(DeviceInner {
            hal,
            adapter: self.seed.clone(),
            limits: desc.required_limits.clone(),
            sub: Mutex::new(Sub::default()),
            scopes: Mutex::new(Vec::new()),
            handler: Mutex::new(None),
        });
        let guard = Arc::new(Guard { inner });
        Ok((Device { guard: guard.clone() }, Queue { guard }))
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Device
/// Shuts the device down once the last `Device` or `Queue` handle is gone: waits for the GPU and drops what the
/// in-flight submissions held, which breaks the cycle between the device and the resources it keeps alive.
struct Guard {
    inner: Arc<DeviceInner>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        let d = &self.inner;
        d.hal.wait_idle();
        let (keep, _) = d.reap(u64::MAX, None);
        drop(keep);
        let maps = std::mem::take(&mut lock(&d.sub).maps);
        for m in maps {
            (m.callback)(Err(BufferAsyncError));
        }
    }
}

struct DeviceInner {
    hal: Arc<dyn Hal>,
    adapter: Arc<Seed>,
    limits: Limits,
    sub: Mutex<Sub>,
    scopes: Mutex<Vec<Scope>>,
    handler: Mutex<Option<Arc<dyn Fn(Error) + Send + Sync>>>,
}

struct Scope {
    filter: ErrorFilter,
    error: Option<Error>,
}

// held only so the Arc lives until the fence signals
#[allow(dead_code)]
enum Keep {
    Buffer(Arc<BufferInner>),
    Bind(Arc<BindGroupInner>),
    Pipeline(Arc<PipelineInner>),
    Texture(Arc<render::TextureInner>),
    Render(Arc<render::RenderInner>),
}

struct Inflight {
    index: u64,
    fence: Box<dyn HalFence>,
    keep: Vec<Keep>,
    // staging memory is freed when the submission is collected
    #[allow(dead_code)]
    staging: Vec<Box<dyn HalBuffer>>,
}

struct Upload {
    staging: Box<dyn HalBuffer>,
    dst: Arc<BufferInner>,
    offset: u64,
    size: u64,
}

struct PendingMap {
    buffer: Arc<BufferInner>,
    offset: u64,
    size: u64,
    after: u64,
    callback: Box<dyn FnOnce(Result<(), BufferAsyncError>) + Send>,
}

#[derive(Default)]
struct Sub {
    last: u64,
    completed: u64,
    inflight: VecDeque<Inflight>,
    uploads: Vec<Upload>,
    upload_bytes: u64,
    /// Buffers whose device memory must be zeroed before first use.
    init: Vec<Arc<BufferInner>>,
    /// New textures that still have to be zeroed.
    textures: Vec<Arc<render::TextureInner>>,
    maps: Vec<PendingMap>,
    done: Vec<(u64, Box<dyn FnOnce() + Send>)>,
}

impl DeviceInner {
    /// Reports an error the way WebGPU does: the innermost scope that filters for it takes it, otherwise the
    /// uncaptured-error handler gets it (and without one the call panics, like wgpu).
    fn report(&self, e: Error) {
        {
            let mut scopes = lock(&self.scopes);
            if let Some(s) = scopes.iter_mut().rev().find(|s| s.filter == e.filter()) {
                if s.error.is_none() {
                    s.error = Some(e);
                }
                return;
            }
        }
        let handler = lock(&self.handler).clone();
        match handler {
            Some(h) => h(e),
            None => panic!("wgpu error: {e}"),
        }
    }

    fn make_buffer(
        self: &Arc<Self>,
        label: Label<'_>,
        size: u64,
        usage: BufferUsages,
        mapped_at_creation: bool,
        zero: bool,
    ) -> Buffer {
        let invalid = |this: &Arc<Self>, e: Error| {
            this.report(e);
            Buffer {
                inner: Arc::new(BufferInner {
                    dev: this.clone(),
                    raw: None,
                    size,
                    usage,
                    label: label.map(str::to_string),
                    map: Mutex::new(MapState::Unmapped),
                }),
            }
        };
        if usage.is_empty() {
            return invalid(self, Error::validation("a buffer needs at least one usage"));
        }
        if usage.contains(BufferUsages::MAP_READ)
            && (usage - BufferUsages::MAP_READ - BufferUsages::COPY_DST) != BufferUsages::empty()
        {
            return invalid(self, Error::validation("MAP_READ may only be combined with COPY_DST"));
        }
        if usage.contains(BufferUsages::MAP_WRITE)
            && (usage - BufferUsages::MAP_WRITE - BufferUsages::COPY_SRC) != BufferUsages::empty()
        {
            return invalid(self, Error::validation("MAP_WRITE may only be combined with COPY_SRC"));
        }
        if size > self.limits.max_buffer_size {
            return invalid(
                self,
                Error::validation(format!(
                    "buffer size {size} is larger than max_buffer_size {}",
                    self.limits.max_buffer_size
                )),
            );
        }
        if mapped_at_creation && !size.is_multiple_of(4) {
            return invalid(
                self,
                Error::validation("a buffer mapped at creation needs a size that is a multiple of 4"),
            );
        }
        let host = usage.intersects(BufferUsages::MAP_READ | BufferUsages::MAP_WRITE);
        let raw = match self.hal.new_buffer(size, host, usage.contains(BufferUsages::MAP_READ)) {
            Ok(r) => r,
            Err(e) => return invalid(self, e),
        };
        let mut map = MapState::Unmapped;
        let direct = raw.host();
        if direct && zero {
            let p = raw.map();
            unsafe { std::ptr::write_bytes(p, 0, round4(size) as usize) };
            raw.unmap();
        }
        if mapped_at_creation {
            if direct {
                map = MapState::Mapped { offset: 0, size, staging: None, ptr: Ptr(raw.map()) };
            } else {
                match self.hal.new_buffer(size, true, false) {
                    Ok(staging) => {
                        let p = staging.map();
                        if zero {
                            unsafe { std::ptr::write_bytes(p, 0, round4(size) as usize) };
                        }
                        map = MapState::Mapped { offset: 0, size, staging: Some(staging), ptr: Ptr(p) };
                    }
                    Err(e) => return invalid(self, e),
                }
            }
        }
        let inner = Arc::new(BufferInner {
            dev: self.clone(),
            raw: Some(raw),
            size,
            usage,
            label: label.map(str::to_string),
            map: Mutex::new(map),
        });
        if !direct && zero && !mapped_at_creation && !inner.raw.as_ref().is_some_and(|r| r.zeroed()) {
            lock(&self.sub).init.push(inner.clone());
        }
        Buffer { inner }
    }

    fn queue_upload(self: &Arc<Self>, staging: Box<dyn HalBuffer>, dst: Arc<BufferInner>, offset: u64, size: u64) {
        let big = {
            let mut sub = lock(&self.sub);
            sub.upload_bytes += size;
            sub.uploads.push(Upload { staging, dst, offset, size });
            sub.upload_bytes > (256 << 20)
        };
        // Staging memory piles up otherwise when a whole model is uploaded before the first submit.
        if big {
            self.submit(Vec::new());
        }
    }

    /// Hands pending zeroing and uploads followed by the given command lists to the backend.
    fn submit(self: &Arc<Self>, lists: Vec<Vec<Cmd>>) -> SubmissionIndex {
        let mut sub = lock(&self.sub);
        let uploads = std::mem::take(&mut sub.uploads);
        sub.upload_bytes = 0;
        let init = std::mem::take(&mut sub.init);
        let textures = std::mem::take(&mut sub.textures);
        if uploads.is_empty() && init.is_empty() && textures.is_empty() && lists.iter().all(Vec::is_empty) {
            return SubmissionIndex(sub.last);
        }
        let sets: Vec<Vec<&dyn HalBindGroup>> = lists
            .iter()
            .flatten()
            .filter_map(|c| {
                if let Cmd::Dispatch { sets, .. } = c {
                    Some(sets.iter().filter_map(|s| s.raw.as_deref()).collect())
                } else {
                    None
                }
            })
            .collect();
        let renders: Vec<Vec<Draw<'_>>> = lists
            .iter()
            .flatten()
            .filter_map(|c| match c {
                Cmd::Render { draws, .. } => Some(draws.iter().filter_map(hal_draw).collect()),
                _ => None,
            })
            .collect();
        let mut ops: Vec<Op<'_>> = Vec::new();
        for t in &textures {
            if let Some(raw) = &t.raw {
                ops.push(Op::InitTexture { texture: &**raw });
            }
        }
        for b in &init {
            if let Some(raw) = &b.raw {
                ops.push(Op::Clear { buffer: &**raw, offset: 0, size: round4(b.size).max(4) });
            }
        }
        for u in &uploads {
            if let Some(raw) = &u.dst.raw {
                ops.push(Op::Copy { src: &*u.staging, dst: &**raw, src_offset: 0, dst_offset: u.offset, size: u.size });
            }
        }
        let mut next_set = 0;
        let mut next_render = 0;
        for cmd in lists.iter().flatten() {
            match cmd {
                Cmd::Copy { src, dst, src_offset, dst_offset, size } => {
                    if let (Some(s), Some(d)) = (&src.raw, &dst.raw) {
                        ops.push(Op::Copy {
                            src: &**s,
                            dst: &**d,
                            src_offset: *src_offset,
                            dst_offset: *dst_offset,
                            size: *size,
                        });
                    }
                }
                Cmd::Clear { buffer, offset, size } => {
                    if let Some(r) = &buffer.raw {
                        ops.push(Op::Clear { buffer: &**r, offset: *offset, size: *size });
                    }
                }
                Cmd::Dispatch { pipeline, groups, .. } => {
                    let s = &sets[next_set];
                    next_set += 1;
                    if let Some(p) = &pipeline.raw {
                        ops.push(Op::Dispatch { pipeline: &**p, sets: s, groups: *groups });
                    }
                }
                Cmd::Render { texture, clear, .. } => {
                    let draws = &renders[next_render];
                    next_render += 1;
                    if let Some(t) = &texture.raw {
                        ops.push(Op::Render { texture: &**t, clear: *clear, draws });
                    }
                }
                Cmd::CopyTexture { texture, buffer, offset, bytes_per_row } => {
                    if let (Some(t), Some(b)) = (&texture.raw, &buffer.raw) {
                        ops.push(Op::CopyTexture {
                            texture: &**t,
                            buffer: &**b,
                            offset: *offset,
                            bytes_per_row: *bytes_per_row,
                        });
                    }
                }
            }
        }
        let fence = if ops.is_empty() { None } else { Some(self.hal.submit(&ops)) };
        drop(ops);
        let staging: Vec<Box<dyn HalBuffer>> = uploads.into_iter().map(|u| u.staging).collect();
        let fence = match fence {
            None => return SubmissionIndex(sub.last),
            Some(Err(e)) => {
                let last = sub.last;
                // Finished work is collected on every submit so memory does not wait for a poll.
                drop(sub);
                self.report(e);
                return SubmissionIndex(last);
            }
            Some(Ok(f)) => f,
        };
        let mut keep: Vec<Keep> = init.into_iter().map(Keep::Buffer).collect();
        keep.extend(textures.into_iter().map(Keep::Texture));
        for cmd in lists.into_iter().flatten() {
            match cmd {
                Cmd::Copy { src, dst, .. } => keep.extend([Keep::Buffer(src), Keep::Buffer(dst)]),
                Cmd::Clear { buffer, .. } => keep.push(Keep::Buffer(buffer)),
                Cmd::Dispatch { pipeline, sets, .. } => {
                    keep.push(Keep::Pipeline(pipeline));
                    keep.extend(sets.into_iter().map(Keep::Bind));
                }
                Cmd::Render { texture, draws, .. } => {
                    keep.push(Keep::Texture(texture));
                    for d in draws {
                        keep.push(Keep::Render(d.pipeline));
                        keep.extend(d.sets.into_iter().map(Keep::Bind));
                        keep.extend(d.vertex.into_iter().map(|v| Keep::Buffer(v.1)));
                        keep.extend(d.index.map(|i| Keep::Buffer(i.0)));
                    }
                }
                Cmd::CopyTexture { texture, buffer, .. } => {
                    keep.extend([Keep::Texture(texture), Keep::Buffer(buffer)]);
                }
            }
        }
        sub.last += 1;
        let index = sub.last;
        sub.inflight.push_back(Inflight { index, fence, keep, staging });
        drop(sub);
        let (keep, _) = self.reap(0, None);
        drop(keep);
        SubmissionIndex(index)
    }

    /// Collects finished submissions. With `wait_for` > 0 it blocks until that submission index is done (or the
    /// timeout runs out). Returns what the finished submissions held, to be dropped without the lock, and whether
    /// the wait timed out.
    fn reap(&self, wait_for: u64, timeout: Option<Duration>) -> (Vec<Keep>, bool) {
        let mut out = Vec::new();
        let start = Clock::now();
        let mut timed_out = false;
        let mut sub = lock(&self.sub);
        while let Some(front) = sub.inflight.front() {
            if !front.fence.done() {
                if front.index > wait_for {
                    break;
                    // `Lost` never signals again; the submission is dropped like a finished one so callers do not hang.
                }
                let remaining = timeout.map(|t| t.saturating_sub(start.elapsed()));
                let ns = remaining.map_or(u64::MAX, |d| d.as_nanos().min(u128::from(u64::MAX - 1)) as u64);
                if let Wait::Timeout = front.fence.wait(ns) {
                    timed_out = true;
                    break;
                    // The fence and the staging buffers go with `done`.
                }
            }
            let done = sub.inflight.pop_front().expect("front exists");
            sub.completed = done.index;
            out.extend(done.keep);
        }
        (out, timed_out)
    }

    /// Runs the map and work-done callbacks whose submissions have finished.
    fn fire(&self) {
        let (maps, done) = {
            let mut sub = lock(&self.sub);
            let completed = sub.completed;
            let (ready_maps, rest): (Vec<_>, Vec<_>) =
                std::mem::take(&mut sub.maps).into_iter().partition(|m| m.after <= completed);
            sub.maps = rest;
            let (ready_done, rest): (Vec<_>, Vec<_>) =
                std::mem::take(&mut sub.done).into_iter().partition(|(after, _)| *after <= completed);
            sub.done = rest;
            (ready_maps, ready_done)
        };
        for m in maps {
            let ok = {
                let mut state = lock(&m.buffer.map);
                if matches!(*state, MapState::Pending) {
                    let ptr = m.buffer.raw.as_ref().map_or(std::ptr::null_mut(), |r| r.map());
                    *state = MapState::Mapped { offset: m.offset, size: m.size, staging: None, ptr: Ptr(ptr) };
                    true
                } else {
                    false
                }
            };
            (m.callback)(if ok { Ok(()) } else { Err(BufferAsyncError) });
        }
        for (_, cb) in done {
            cb();
        }
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Device and queue handles
#[derive(Clone)]
pub struct Device {
    guard: Arc<Guard>,
}

#[derive(Clone)]
pub struct Queue {
    guard: Arc<Guard>,
}

impl Device {
    fn d(&self) -> &Arc<DeviceInner> {
        &self.guard.inner
    }

    pub fn limits(&self) -> Limits {
        self.d().limits.clone()
    }
    pub fn features(&self) -> Features {
        Features::empty()
    }
    pub fn adapter_info(&self) -> AdapterInfo {
        self.d().adapter.info.clone()
    }

    pub fn poll(&self, poll_type: PollType) -> Result<PollStatus, PollError> {
        let d = self.d();
        let last = lock(&d.sub).last;
        let (wait_for, timeout, waiting) = match &poll_type {
            PollType::Wait { submission_index, timeout } => {
                if let Some(SubmissionIndex(i)) = submission_index
                    && *i > last
                {
                    return Err(PollError::WrongSubmissionIndex(*i, last));
                }
                (submission_index.map_or(last, |s| s.0), *timeout, true)
            }
            PollType::Poll => (0, None, false),
        };
        let (keep, timed_out) = d.reap(wait_for, timeout);
        drop(keep);
        if timed_out {
            return Err(PollError::Timeout);
        }
        d.fire();
        let empty = lock(&d.sub).inflight.is_empty();
        Ok(if empty {
            PollStatus::QueueEmpty
        } else if waiting {
            PollStatus::WaitSucceeded
        } else {
            PollStatus::Poll
        })
    }

    pub fn create_buffer(&self, desc: &BufferDescriptor<'_>) -> Buffer {
        self.d().make_buffer(desc.label, desc.size, desc.usage, desc.mapped_at_creation, true)
    }

    pub fn create_shader_module(&self, desc: ShaderModuleDescriptor<'_>) -> ShaderModule {
        let ShaderSource::Wgsl(src) = &desc.source;
        let module = wgsl::compile(src).map_err(|e| format!("{e}"));
        if let Err(e) = &module {
            self.d().report(Error::validation(format!("Shader '{}' parsing error: {e}", desc.label.unwrap_or(""))));
        }
        ShaderModule { inner: Arc::new(ShaderInner { module }) }
    }

    pub fn create_compute_pipeline(&self, desc: &ComputePipelineDescriptor<'_>) -> ComputePipeline {
        let d = self.d();
        match build_pipeline(d, desc) {
            Ok(p) => ComputePipeline { inner: Arc::new(p) },
            Err(e) => {
                d.report(e);
                ComputePipeline { inner: Arc::new(PipelineInner { raw: None, sets: Vec::new(), dev: d.clone() }) }
            }
        }
    }

    pub fn create_bind_group(&self, desc: &BindGroupDescriptor<'_>) -> BindGroup {
        let d = self.d();
        match build_bind_group(d, desc) {
            Ok(b) => BindGroup { inner: Arc::new(b) },
            Err(e) => {
                d.report(e);
                BindGroup { inner: Arc::new(BindGroupInner { layout: None, raw: None, buffers: Vec::new() }) }
            }
        }
    }

    pub fn create_command_encoder(&self, desc: &CommandEncoderDescriptor<'_>) -> CommandEncoder {
        CommandEncoder { dev: self.d().clone(), cmds: Vec::new(), error: None, label: desc.label.map(str::to_string) }
    }

    pub fn on_uncaptured_error(&self, handler: Arc<dyn Fn(Error) + Send + Sync>) {
        *lock(&self.d().handler) = Some(handler);
    }

    pub fn push_error_scope(&self, filter: ErrorFilter) -> ErrorScopeGuard {
        lock(&self.d().scopes).push(Scope { filter, error: None });
        ErrorScopeGuard { dev: self.d().clone(), popped: false }
    }

    pub fn destroy(&self) {}
}

#[derive(Debug)]
pub struct ErrorScopeGuard {
    dev: Arc<DeviceInner>,
    popped: bool,
}

impl std::fmt::Debug for DeviceInner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Device")
    }
}

impl ErrorScopeGuard {
    pub fn pop(mut self) -> Ready<Option<Error>> {
        self.popped = true;
        ready(lock(&self.dev.scopes).pop().and_then(|s| s.error))
    }
}

impl Drop for ErrorScopeGuard {
    fn drop(&mut self) {
        if !self.popped {
            lock(&self.dev.scopes).pop();
        }
    }
}

impl Queue {
    fn d(&self) -> &Arc<DeviceInner> {
        &self.guard.inner
    }

    pub fn submit<I: IntoIterator<Item = CommandBuffer>>(&self, buffers: I) -> SubmissionIndex {
        let lists = buffers.into_iter().filter_map(|b| b.cmds).collect();
        self.d().submit(lists)
    }

    pub fn write_buffer(&self, buffer: &Buffer, offset: u64, data: &[u8]) {
        let d = self.d();
        let b = &buffer.inner;
        let size = data.len() as u64;
        let bad = if !b.usage.contains(BufferUsages::COPY_DST) {
            Some("the buffer needs COPY_DST")
        } else if !offset.is_multiple_of(4) || !size.is_multiple_of(4) {
            Some("offset and size must be multiples of 4")
        } else if offset + size > b.size {
            Some("the write goes past the end of the buffer")
        } else {
            None
        };
        if let Some(msg) = bad {
            return d.report(Error::validation(format!("write_buffer: {msg}")));
        }
        if size == 0 || b.raw.is_none() {
            return;
        }
        match d.hal.new_buffer(size, true, false) {
            Ok(staging) => {
                unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), staging.map(), data.len()) };
                staging.unmap();
                d.queue_upload(staging, b.clone(), offset, size);
            }
            Err(e) => d.report(e),
        }
    }

    pub fn on_submitted_work_done(&self, callback: impl FnOnce() + Send + 'static) {
        let mut sub = lock(&self.d().sub);
        let after = sub.last;
        sub.done.push((after, Box::new(callback)));
    }

    pub fn get_timestamp_period(&self) -> f32 {
        1.0
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Buffers
/// A host address that may travel between threads: the memory it points to is owned by a buffer.
#[derive(Clone, Copy)]
struct Ptr(*mut u8);

unsafe impl Send for Ptr {}
unsafe impl Sync for Ptr {}

enum MapState {
    Unmapped,
    Pending,
    /// `staging` is the host copy of a buffer that is not host visible and was mapped at creation.
    Mapped {
        offset: u64,
        size: u64,
        staging: Option<Box<dyn HalBuffer>>,
        ptr: Ptr,
    },
}

struct BufferInner {
    dev: Arc<DeviceInner>,
    raw: Option<Box<dyn HalBuffer>>,
    size: u64,
    usage: BufferUsages,
    #[allow(dead_code)]
    label: Option<String>,
    map: Mutex<MapState>,
}

#[derive(Clone)]
pub struct Buffer {
    inner: Arc<BufferInner>,
}

impl std::fmt::Debug for Buffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Buffer({} bytes)", self.inner.size)
    }
}

fn range(bounds: impl RangeBounds<u64>, len: u64) -> (u64, u64) {
    let start = match bounds.start_bound() {
        Bound::Included(&s) => s,
        Bound::Excluded(&s) => s + 1,
        Bound::Unbounded => 0,
    };
    let end = match bounds.end_bound() {
        Bound::Included(&e) => e + 1,
        Bound::Excluded(&e) => e,
        Bound::Unbounded => len,
    };
    (start, end.saturating_sub(start))
}

impl Buffer {
    pub fn size(&self) -> u64 {
        self.inner.size
    }
    pub fn usage(&self) -> BufferUsages {
        self.inner.usage
    }
    pub fn slice<S: RangeBounds<u64>>(&self, bounds: S) -> BufferSlice<'_> {
        let (offset, size) = range(bounds, self.inner.size);
        BufferSlice { buffer: self, offset, size }
    }
    pub fn as_entire_binding(&self) -> BindingResource<'_> {
        BindingResource::Buffer(self.as_entire_buffer_binding())
    }
    pub fn as_entire_buffer_binding(&self) -> BufferBinding<'_> {
        BufferBinding { buffer: self, offset: 0, size: None }
    }
    pub fn map_async<S: RangeBounds<u64>>(
        &self,
        mode: MapMode,
        bounds: S,
        callback: impl FnOnce(Result<(), BufferAsyncError>) + Send + 'static,
    ) {
        self.slice(bounds).map_async(mode, callback)
    }
    pub fn get_mapped_range<S: RangeBounds<u64>>(&self, bounds: S) -> BufferView {
        self.slice(bounds).get_mapped_range().expect("get_mapped_range on a buffer that is not mapped")
    }
    pub fn get_mapped_range_mut<S: RangeBounds<u64>>(&self, bounds: S) -> BufferViewMut {
        self.slice(bounds).get_mapped_range_mut().expect("get_mapped_range_mut on a buffer that is not mapped")
    }
    pub fn destroy(&self) {}

    pub fn unmap(&self) {
        let b = &self.inner;
        let old = std::mem::replace(&mut *lock(&b.map), MapState::Unmapped);
        match old {
            MapState::Mapped { staging: Some(staging), size, .. } => {
                staging.unmap();
                if b.raw.is_some() {
                    b.dev.queue_upload(staging, b.clone(), 0, round4(size).min(b.size));
                }
            }
            MapState::Mapped { staging: None, .. } => {
                if let Some(raw) = &b.raw {
                    raw.unmap();
                }
            }
            MapState::Unmapped => b.dev.report(Error::validation("unmap of a buffer that is not mapped")),
            _ => {}
        }
    }
}

#[derive(Clone, Copy)]
pub struct BufferSlice<'a> {
    buffer: &'a Buffer,
    offset: u64,
    size: u64,
}

impl<'a> BufferSlice<'a> {
    pub fn slice<S: RangeBounds<u64>>(&self, bounds: S) -> BufferSlice<'a> {
        let (o, s) = range(bounds, self.size);
        BufferSlice { buffer: self.buffer, offset: self.offset + o, size: s }
    }
    pub fn buffer(&self) -> &'a Buffer {
        self.buffer
    }
    pub fn offset(&self) -> u64 {
        self.offset
    }
    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn map_async(&self, mode: MapMode, callback: impl FnOnce(Result<(), BufferAsyncError>) + Send + 'static) {
        let b = &self.buffer.inner;
        let need = if mode == MapMode::Read { BufferUsages::MAP_READ } else { BufferUsages::MAP_WRITE };
        let bad = if !b.usage.contains(need) {
            Some("the buffer was not created with the matching MAP usage")
        } else if !self.offset.is_multiple_of(8) || !self.size.is_multiple_of(4) {
            Some("the map offset must be a multiple of 8 and the size a multiple of 4")
        } else if self.offset + self.size > b.size {
            Some("the range goes past the end of the buffer")
        } else if !matches!(*lock(&b.map), MapState::Unmapped) {
            Some("the buffer is already mapped")
        } else if b.raw.is_none() {
            Some("the buffer is invalid")
        } else {
            None
        };
        if let Some(msg) = bad {
            b.dev.report(Error::validation(format!("map_async: {msg}")));
            return callback(Err(BufferAsyncError));
        }
        *lock(&b.map) = MapState::Pending;
        let mut sub = lock(&b.dev.sub);
        let after = sub.last;
        sub.maps.push(PendingMap {
            buffer: b.clone(),
            offset: self.offset,
            size: self.size,
            after,
            callback: Box::new(callback),
        });
    }

    fn view(&self) -> Result<(*mut u8, usize), MapRangeError> {
        let b = &self.buffer.inner;
        let state = lock(&b.map);
        let MapState::Mapped { offset, size, ptr, .. } = &*state else {
            return Err(MapRangeError("the buffer is not mapped".into()));
        };
        if self.offset < *offset || self.offset + self.size > offset + size {
            return Err(MapRangeError("the range is outside the mapped part of the buffer".into()));
        }
        let base = ptr.0;
        if base.is_null() {
            return Err(MapRangeError("the buffer memory cannot be reached from the CPU".into()));
        }
        Ok((unsafe { base.add(self.offset as usize) }, self.size as usize))
    }

    pub fn get_mapped_range(&self) -> Result<BufferView, MapRangeError> {
        self.view().map(|(ptr, len)| BufferView { ptr, len, _keep: self.buffer.inner.clone() })
    }

    pub fn get_mapped_range_mut(&self) -> Result<BufferViewMut, MapRangeError> {
        self.view().map(|(ptr, len)| BufferViewMut { ptr, len, _keep: self.buffer.inner.clone() })
    }
}

#[allow(clippy::infallible_try_from)]
impl<'a> TryFrom<BufferSlice<'a>> for BufferBinding<'a> {
    type Error = std::convert::Infallible;
    fn try_from(s: BufferSlice<'a>) -> Result<Self, Self::Error> {
        Ok(BufferBinding { buffer: s.buffer, offset: s.offset, size: std::num::NonZeroU64::new(s.size) })
    }
}

/// A read-only view of mapped memory; it keeps the buffer alive.
pub struct BufferView {
    ptr: *mut u8,
    len: usize,
    _keep: Arc<BufferInner>,
}

unsafe impl Send for BufferView {}
unsafe impl Sync for BufferView {}

impl Deref for BufferView {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl AsRef<[u8]> for BufferView {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

pub struct BufferViewMut {
    ptr: *mut u8,
    len: usize,
    _keep: Arc<BufferInner>,
}

unsafe impl Send for BufferViewMut {}
unsafe impl Sync for BufferViewMut {}

impl Deref for BufferViewMut {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl DerefMut for BufferViewMut {
    fn deref_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Shaders, pipelines, bind groups
struct ShaderInner {
    module: Result<wgsl::ir::Module, String>,
}

pub struct ShaderModule {
    inner: Arc<ShaderInner>,
}

/// Explicit pipeline layouts are not implemented; pass `layout: None` and use `get_bind_group_layout`.
pub struct PipelineLayout(());

/// Pipeline caches are accepted and ignored.
pub struct PipelineCache(());

pub struct ComputePipelineDescriptor<'a> {
    pub label: Label<'a>,
    pub layout: Option<&'a PipelineLayout>,
    pub module: &'a ShaderModule,
    pub entry_point: Option<&'a str>,
    pub compilation_options: PipelineCompilationOptions<'a>,
    pub cache: Option<&'a PipelineCache>,
}

struct LayoutInner {
    dev: Arc<DeviceInner>,
    raw: Box<dyn HalLayout>,
    entries: Vec<LayoutEntry>,
}

#[derive(Clone)]
pub struct BindGroupLayout {
    inner: Arc<LayoutInner>,
}

struct PipelineInner {
    /// None for a pipeline that failed to build (the error was already reported).
    raw: Option<Box<dyn HalPipeline>>,
    sets: Vec<Arc<LayoutInner>>,
    dev: Arc<DeviceInner>,
}

#[derive(Clone)]
pub struct ComputePipeline {
    inner: Arc<PipelineInner>,
}

fn make_set_layout(d: &Arc<DeviceInner>, entries: Vec<LayoutEntry>) -> Result<Arc<LayoutInner>, Error> {
    let raw = d.hal.new_layout(&entries)?;
    Ok(Arc::new(LayoutInner { dev: d.clone(), raw, entries }))
}

fn build_pipeline(d: &Arc<DeviceInner>, desc: &ComputePipelineDescriptor<'_>) -> Result<PipelineInner, Error> {
    if desc.layout.is_some() {
        return Err(Error::validation("explicit pipeline layouts are not supported by this backend; use layout: None"));
    }
    let module = desc
        .module
        .inner
        .module
        .as_ref()
        .map_err(|e| Error::validation(format!("the shader module is invalid: {e}")))?;
    let entry = match desc.entry_point {
        Some(name) => module
            .entry_point(name)
            .ok_or_else(|| Error::validation(format!("there is no compute entry point named '{name}'")))?,
        None => {
            let all: Vec<usize> =
                (0..module.functions.len()).filter(|&i| module.functions[i].entry.is_some()).collect();
            if all.len() != 1 {
                return Err(Error::validation("the module has no single compute entry point; name one"));
            }
            all[0]
        }
    };
    if module.functions[entry].entry.as_ref().is_some_and(|e| e.stage != wgsl::ir::Stage::Compute) {
        return Err(Error::validation("that entry point is not a compute shader"));
    }
    // The SPIR-V pass doubles as the check of the shader and tells which bindings it uses.
    let out = wgsl::spirv::emit(module, entry).map_err(|e| Error::validation(format!("shader error: {e}")))?;
    let lim = &d.limits;
    let [x, y, z] = out.workgroup_size;
    if x > lim.max_compute_workgroup_size_x
        || y > lim.max_compute_workgroup_size_y
        || z > lim.max_compute_workgroup_size_z
        || u64::from(x) * u64::from(y) * u64::from(z) > u64::from(lim.max_compute_invocations_per_workgroup)
    {
        return Err(Error::validation(format!("workgroup size {x}x{y}x{z} is over the device limits")));
    }
    let groups = out.bindings.iter().map(|b| b.group + 1).max().unwrap_or(0);
    if groups > lim.max_bind_groups {
        return Err(Error::validation(format!(
            "the shader uses {groups} bind groups, the device allows {}",
            lim.max_bind_groups
        )));
    }
    let storage = out.bindings.iter().filter(|b| b.kind != BindingKind::Uniform).count() as u32;
    let uniform = out.bindings.len() as u32 - storage;
    if storage > lim.max_storage_buffers_per_shader_stage || uniform > lim.max_uniform_buffers_per_shader_stage {
        return Err(Error::validation("the shader uses more buffers than the device limits allow"));
    }
    let mut sets = Vec::new();
    for g in 0..groups {
        let mut entries: Vec<LayoutEntry> =
            out.bindings.iter().filter(|b| b.group == g).map(|b| (b.binding, b.kind, b.min_size)).collect();
        entries.sort_by_key(|e| e.0);
        sets.push(make_set_layout(d, entries)?);
    }
    let layouts: Vec<&dyn HalLayout> = sets.iter().map(|s| &*s.raw).collect();
    let raw = d.hal.new_pipeline(&ShaderInfo { module, entry, spirv: &out }, &layouts)?;
    Ok(PipelineInner { raw: Some(raw), sets, dev: d.clone() })
}

impl ComputePipeline {
    pub fn get_bind_group_layout(&self, index: u32) -> BindGroupLayout {
        let p = &self.inner;
        if let Some(l) = p.sets.get(index as usize) {
            return BindGroupLayout { inner: l.clone() };
        }
        // The shader never uses this group: an empty layout.
        match make_set_layout(&p.dev, Vec::new()) {
            Ok(l) => BindGroupLayout { inner: l },
            Err(e) => {
                panic!("could not create an empty bind group layout: {e}")
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct BufferBinding<'a> {
    pub buffer: &'a Buffer,
    pub offset: u64,
    pub size: Option<std::num::NonZeroU64>,
}

#[derive(Clone, Debug)]
pub enum BindingResource<'a> {
    Buffer(BufferBinding<'a>),
}

#[derive(Clone, Debug)]
pub struct BindGroupEntry<'a> {
    pub binding: u32,
    pub resource: BindingResource<'a>,
}

#[derive(Clone, Debug)]
pub struct BindGroupDescriptor<'a> {
    pub label: Label<'a>,
    pub layout: &'a BindGroupLayout,
    pub entries: &'a [BindGroupEntry<'a>],
}

impl std::fmt::Debug for BindGroupLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BindGroupLayout({} bindings)", self.inner.entries.len())
    }
}

struct BindGroupInner {
    layout: Option<Arc<LayoutInner>>,
    raw: Option<Box<dyn HalBindGroup>>,
    // keeps the bound buffers alive
    #[allow(dead_code)]
    buffers: Vec<Arc<BufferInner>>,
}

#[derive(Clone)]
pub struct BindGroup {
    inner: Arc<BindGroupInner>,
}

fn build_bind_group(d: &Arc<DeviceInner>, desc: &BindGroupDescriptor<'_>) -> Result<BindGroupInner, Error> {
    let layout = &desc.layout.inner;
    if !Arc::ptr_eq(&layout.dev, d) {
        return Err(Error::validation("the layout belongs to another device"));
    }
    if desc.entries.len() != layout.entries.len() {
        return Err(Error::validation(format!(
            "the bind group has {} entries, the layout expects {}",
            desc.entries.len(),
            layout.entries.len()
        )));
    }
    let mut infos: Vec<(u32, BindingKind, &dyn HalBuffer, u64, u64)> = Vec::new();
    let mut buffers = Vec::new();
    for e in desc.entries {
        let Some(&(_, kind, min_size)) = layout.entries.iter().find(|l| l.0 == e.binding) else {
            return Err(Error::validation(format!("the layout has no binding {}", e.binding)));
        };
        if infos.iter().any(|i| i.0 == e.binding) {
            return Err(Error::validation(format!("binding {} is given twice", e.binding)));
        }
        let BindingResource::Buffer(bb) = &e.resource;
        let b = &bb.buffer.inner;
        if !Arc::ptr_eq(&b.dev, d) {
            return Err(Error::validation("a buffer belongs to another device"));
        }
        let Some(raw) = b.raw.as_deref() else {
            return Err(Error::validation(format!("the buffer at binding {} is invalid", e.binding)));
        };
        let (need, align, max) = if kind == BindingKind::Uniform {
            (
                BufferUsages::UNIFORM,
                d.limits.min_uniform_buffer_offset_alignment,
                d.limits.max_uniform_buffer_binding_size,
            )
        } else {
            (
                BufferUsages::STORAGE,
                d.limits.min_storage_buffer_offset_alignment,
                d.limits.max_storage_buffer_binding_size,
            )
        };
        if !b.usage.contains(need) {
            return Err(Error::validation(format!(
                "the buffer at binding {} lacks the usage the shader needs ({need:?})",
                e.binding
            )));
        }
        if bb.offset % u64::from(align) != 0 {
            return Err(Error::validation(format!(
                "the offset at binding {} must be a multiple of {align}",
                e.binding
            )));
        }
        if bb.offset > b.size {
            return Err(Error::validation(format!(
                "the offset at binding {} is past the end of the buffer",
                e.binding
            )));
        }
        let size = bb.size.map_or(b.size - bb.offset, |s| s.get());
        if bb.offset + size > b.size {
            return Err(Error::validation(format!(
                "the range at binding {} goes past the end of the buffer",
                e.binding
            )));
        }
        if size < min_size {
            return Err(Error::validation(format!(
                "binding {} needs at least {min_size} bytes, got {size}",
                e.binding
            )));
        }
        if size > max || size == 0 {
            return Err(Error::validation(format!(
                "the range at binding {} is empty or over the binding size limit ({max})",
                e.binding
            )));
        }
        infos.push((e.binding, kind, raw, bb.offset, size));
        buffers.push(b.clone());
    }
    let entries: Vec<BindEntry<'_>> = infos
        .iter()
        .map(|&(binding, kind, buffer, offset, size)| BindEntry { binding, kind, buffer, offset, size })
        .collect();
    let raw = d.hal.new_bind_group(&*layout.raw, &entries)?;
    Ok(BindGroupInner { layout: Some(layout.clone()), raw: Some(raw), buffers })
}

/// ---------------------------------------------------------------------------------------------------------------
/// Command recording
enum Cmd {
    Copy { src: Arc<BufferInner>, dst: Arc<BufferInner>, src_offset: u64, dst_offset: u64, size: u64 },
    Clear { buffer: Arc<BufferInner>, offset: u64, size: u64 },
    Dispatch { pipeline: Arc<PipelineInner>, sets: Vec<Arc<BindGroupInner>>, groups: [u32; 3] },
    Render { texture: Arc<render::TextureInner>, clear: Option<[f32; 4]>, draws: Vec<render::DrawCmd> },
    CopyTexture { texture: Arc<render::TextureInner>, buffer: Arc<BufferInner>, offset: u64, bytes_per_row: u32 },
}

fn hal_draw(d: &render::DrawCmd) -> Option<Draw<'_>> {
    let index = match &d.index {
        Some((b, offset, format)) => Some((b.raw.as_deref()?, *offset, *format)),
        None => None,
    };
    Some(Draw {
        pipeline: d.pipeline.raw.as_deref()?,
        sets: d.sets.iter().filter_map(|s| s.raw.as_deref()).collect(),
        vertex: d.vertex.iter().filter_map(|(slot, b, offset)| Some((*slot, b.raw.as_deref()?, *offset))).collect(),
        index,
        count: d.count,
        instances: d.instances,
        first: d.first,
        base_vertex: d.base_vertex,
        first_instance: d.first_instance,
    })
}

pub struct CommandEncoder {
    dev: Arc<DeviceInner>,
    cmds: Vec<Cmd>,
    /// The first recording mistake; WebGPU reports it when the encoder finishes.
    error: Option<String>,
    #[allow(dead_code)]
    label: Option<String>,
}

pub struct CommandBuffer {
    cmds: Option<Vec<Cmd>>,
}

impl CommandEncoder {
    fn fail(&mut self, msg: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(msg.into());
        }
    }

    pub fn begin_compute_pass<'a>(&'a mut self, _desc: &ComputePassDescriptor<'_>) -> ComputePass<'a> {
        ComputePass { enc: self, pipeline: None, sets: Vec::new() }
    }

    pub fn copy_buffer_to_buffer(&mut self, src: &Buffer, src_offset: u64, dst: &Buffer, dst_offset: u64, size: u64) {
        let (s, t) = (&src.inner, &dst.inner);
        let bad = if !s.usage.contains(BufferUsages::COPY_SRC) {
            Some("the source needs COPY_SRC")
        } else if !t.usage.contains(BufferUsages::COPY_DST) {
            Some("the destination needs COPY_DST")
        } else if !src_offset.is_multiple_of(4) || !dst_offset.is_multiple_of(4) || !size.is_multiple_of(4) {
            Some("offsets and size must be multiples of 4")
        } else if src_offset + size > s.size || dst_offset + size > t.size {
            Some("the copy goes past the end of a buffer")
        } else if Arc::ptr_eq(s, t) && src_offset < dst_offset + size && dst_offset < src_offset + size {
            Some("source and destination overlap")
        } else if !Arc::ptr_eq(&s.dev, &self.dev) || !Arc::ptr_eq(&t.dev, &self.dev) {
            Some("a buffer belongs to another device")
        } else {
            None
        };
        if let Some(m) = bad {
            return self.fail(format!("copy_buffer_to_buffer: {m}"));
        }
        if size > 0 {
            self.cmds.push(Cmd::Copy { src: s.clone(), dst: t.clone(), src_offset, dst_offset, size });
        }
    }

    pub fn clear_buffer(&mut self, buffer: &Buffer, offset: u64, size: Option<u64>) {
        let b = &buffer.inner;
        let size = size.unwrap_or(b.size.saturating_sub(offset));
        if !b.usage.contains(BufferUsages::COPY_DST)
            || !offset.is_multiple_of(4)
            || !size.is_multiple_of(4)
            || offset + size > b.size
        {
            return self.fail("clear_buffer: needs COPY_DST, 4-byte alignment and a range inside the buffer");
        }
        if size > 0 {
            self.cmds.push(Cmd::Clear { buffer: b.clone(), offset, size });
        }
    }

    pub fn finish(self) -> CommandBuffer {
        if let Some(e) = &self.error {
            self.dev.report(Error::validation(format!("command encoder is invalid: {e}")));
            return CommandBuffer { cmds: None };
        }
        CommandBuffer { cmds: Some(self.cmds) }
    }
}

pub struct ComputePass<'a> {
    enc: &'a mut CommandEncoder,
    pipeline: Option<Arc<PipelineInner>>,
    sets: Vec<Option<Arc<BindGroupInner>>>,
}

impl ComputePass<'_> {
    pub fn set_pipeline(&mut self, pipeline: &ComputePipeline) {
        if pipeline.inner.raw.is_none() {
            return self.enc.fail("set_pipeline: the pipeline is invalid");
        }
        self.pipeline = Some(pipeline.inner.clone());
    }

    pub fn set_bind_group(&mut self, index: u32, group: &BindGroup, offsets: &[u32]) {
        if !offsets.is_empty() {
            return self.enc.fail("set_bind_group: dynamic offsets are not supported by this backend");
        }
        if group.inner.raw.is_none() {
            return self.enc.fail("set_bind_group: the bind group is invalid");
        }
        let i = index as usize;
        if i >= self.enc.dev.limits.max_bind_groups as usize {
            return self.enc.fail("set_bind_group: the index is over max_bind_groups");
        }
        if self.sets.len() <= i {
            self.sets.resize(i + 1, None);
        }
        self.sets[i] = Some(group.inner.clone());
    }

    pub fn dispatch_workgroups(&mut self, x: u32, y: u32, z: u32) {
        let Some(pipeline) = self.pipeline.clone() else {
            return self.enc.fail("dispatch_workgroups: no pipeline is set");
        };
        let max = self.enc.dev.limits.max_compute_workgroups_per_dimension;
        if x > max || y > max || z > max {
            return self.enc.fail(format!("dispatch_workgroups: {x}x{y}x{z} is over the limit of {max} per dimension"));
        }
        let mut sets = Vec::new();
        for (i, layout) in pipeline.sets.iter().enumerate() {
            match self.sets.get(i).and_then(Option::as_ref) {
                Some(g) if g.layout.as_ref().is_some_and(|l| l.entries == layout.entries) => sets.push(g.clone()),
                _ => return self.enc.fail(format!("dispatch_workgroups: bind group {i} is not set")),
            }
        }
        if x == 0 || y == 0 || z == 0 {
            return;
        }
        self.enc.cmds.push(Cmd::Dispatch { pipeline, sets, groups: [x, y, z] });
    }
}

impl Device {
    /// A buffer mapped at creation whose memory is not zeroed first, for callers that overwrite all of it.
    pub(crate) fn create_buffer_unzeroed(&self, label: Label<'_>, size: u64, usage: BufferUsages) -> Buffer {
        self.d().make_buffer(label, size, usage, true, false)
    }
}
