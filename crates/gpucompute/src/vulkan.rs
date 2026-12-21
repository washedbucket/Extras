//! The Vulkan 1.1 backend: adapters from the loader, a device with one queue, buffers from a sub-allocator, bind groups
//! as descriptor sets, compute pipelines from SPIR-V and submissions with fences.
//!
//! A full memory barrier sits between any two operations, which is what WebGPU promises (a dispatch sees the writes of
//! the one before it).

use std::any::Any;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::hal::*;
use crate::mem::{Alloc, Allocator};
use crate::types::*;
use crate::vk::{self, Handle, Nd};
use crate::wgsl::spirv::BindingKind;

mod render;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn round4(n: u64) -> u64 {
    n.div_ceil(4) * 4
}

/// All buffers carry every usage Vulkan needs, so bind groups and copies never have to re-check the memory.
const VK_BUFFER_USAGE: u32 =
    vk::BUF_TRANSFER_SRC | vk::BUF_TRANSFER_DST | vk::BUF_STORAGE | vk::BUF_UNIFORM | vk::BUF_INDEX | vk::BUF_VERTEX;

fn failed(what: &str, code: i32) -> Error {
    if code == vk::ERROR_OUT_OF_DEVICE_MEMORY || code == vk::ERROR_OUT_OF_HOST_MEMORY {
        Error::out_of_memory(format!("{what} ran out of memory"))
    } else {
        Error::internal(format!("{what} failed with Vulkan result {code}"))
    }
}

pub fn seeds(v: &Arc<vk::Instance>) -> Vec<Seed> {
    let f = &v.fns;
    let mut n = 0u32;
    unsafe { (f.enumerate_physical_devices)(v.handle, &mut n, std::ptr::null_mut()) };
    let mut devs = vec![0usize; n as usize];
    if n == 0 || unsafe { (f.enumerate_physical_devices)(v.handle, &mut n, devs.as_mut_ptr()) } < 0 {
        return Vec::new();
    }
    devs.truncate(n as usize);
    let mut out = Vec::new();
    for phys in devs {
        let mut props: vk::Properties2 = unsafe { std::mem::zeroed() };
        let mut driver: vk::DriverProperties = unsafe { std::mem::zeroed() };
        let mut m3: vk::Maintenance3Properties = unsafe { std::mem::zeroed() };
        driver.s_type = vk::ST_PHYSICAL_DEVICE_DRIVER_PROPERTIES;
        m3.s_type = vk::ST_PHYSICAL_DEVICE_MAINTENANCE_3_PROPERTIES;
        m3.p_next = &mut driver as *mut _ as *mut _;
        props.s_type = vk::ST_PHYSICAL_DEVICE_PROPERTIES_2;
        props.p_next = &mut m3 as *mut _ as *mut _;
        unsafe { (f.get_physical_device_properties)(phys, &mut props.properties) };
        if props.properties.api_version < vk::version(1, 1) {
            continue;
        }
        unsafe { (f.get_physical_device_properties2)(phys, &mut props) };
        let p = props.properties;
        let mut qn = 0u32;
        unsafe { (f.get_physical_device_queue_family_properties)(phys, &mut qn, std::ptr::null_mut()) };
        let mut fams: Vec<vk::QueueFamilyProperties> = (0..qn).map(|_| unsafe { std::mem::zeroed() }).collect();
        unsafe { (f.get_physical_device_queue_family_properties)(phys, &mut qn, fams.as_mut_ptr()) };
        let both = vk::QUEUE_COMPUTE | vk::QUEUE_GRAPHICS;
        let Some(family) = fams
            .iter()
            .position(|q| q.queue_flags & both == both && q.queue_count > 0)
            .or_else(|| fams.iter().position(|q| q.queue_flags & both != 0 && q.queue_count > 0))
        else {
            continue;
        };
        let mut mem: vk::MemoryProperties = unsafe { std::mem::zeroed() };
        unsafe { (f.get_physical_device_memory_properties)(phys, &mut mem) };
        let mut feat: vk::Features = unsafe { std::mem::zeroed() };
        unsafe { (f.get_physical_device_features)(phys, &mut feat) };
        let l = &p.limits;
        let device_type = match p.device_type {
            vk::DEVICE_TYPE_INTEGRATED => DeviceType::IntegratedGpu,
            vk::DEVICE_TYPE_DISCRETE => DeviceType::DiscreteGpu,
            vk::DEVICE_TYPE_VIRTUAL => DeviceType::VirtualGpu,
            vk::DEVICE_TYPE_CPU => DeviceType::Cpu,
            _ => DeviceType::Other,
        };
        let max_alloc = if m3.max_memory_allocation_size > 0 { m3.max_memory_allocation_size } else { 1 << 30 };
        let limits = Limits {
            max_bind_groups: l.max_bound_descriptor_sets.min(8),
            max_bindings_per_bind_group: 1000.min(l.max_per_stage_resources),
            max_storage_buffers_per_shader_stage: l.max_per_stage_descriptor_storage_buffers,
            max_uniform_buffers_per_shader_stage: l.max_per_stage_descriptor_uniform_buffers,
            max_uniform_buffer_binding_size: u64::from(l.max_uniform_buffer_range),
            max_storage_buffer_binding_size: u64::from(l.max_storage_buffer_range),
            min_uniform_buffer_offset_alignment: l.min_uniform_buffer_offset_alignment as u32,
            min_storage_buffer_offset_alignment: l.min_storage_buffer_offset_alignment as u32,
            max_buffer_size: max_alloc,
            max_compute_workgroup_storage_size: l.max_compute_shared_memory_size,
            max_compute_invocations_per_workgroup: l.max_compute_work_group_invocations,
            max_compute_workgroup_size_x: l.max_compute_work_group_size[0],
            max_compute_workgroup_size_y: l.max_compute_work_group_size[1],
            max_compute_workgroup_size_z: l.max_compute_work_group_size[2],
            max_compute_workgroups_per_dimension: l.max_compute_work_group_count.into_iter().min().unwrap_or(0),
            max_push_constant_size: 0,
        };
        let info = AdapterInfo {
            name: vk::cstr(&p.device_name),
            vendor: p.vendor_id,
            device: p.device_id,
            device_type,
            device_pci_bus_id: String::new(),
            driver: vk::cstr(&driver.driver_name),
            driver_info: vk::cstr(&driver.driver_info),
            backend: Backend::Vulkan,
        };
        let inst = v.clone();
        let robust = feat.robust_buffer_access != 0;
        let family = family as u32;
        out.push(Seed {
            info,
            limits,
            open: Box::new(move || open(&inst, phys, mem, family, robust).map(|d| d as Arc<dyn Hal>)),
        });
    }
    out
}

struct Slot {
    pool: Nd,
    cmd: Handle,
    fence: Nd,
}

struct Dev {
    vk: Arc<vk::Instance>,
    mem: vk::MemoryProperties,
    family: u32,
    dev: Handle,
    queue: Handle,
    alloc: Mutex<Allocator>,
    pools: Mutex<Vec<Nd>>,
    free: Mutex<Vec<Slot>>,
    /// Vulkan lets one thread at a time use a queue.
    submit_lock: Mutex<()>,
}

unsafe impl Send for Dev {}
unsafe impl Sync for Dev {}

fn open(
    inst: &Arc<vk::Instance>,
    phys: Handle,
    mem: vk::MemoryProperties,
    family: u32,
    robust: bool,
) -> Result<Arc<Dev>, String> {
    let f = &inst.fns;
    let prio = 1.0f32;
    let queue_info = vk::DeviceQueueCreateInfo {
        s_type: vk::ST_DEVICE_QUEUE_CREATE_INFO,
        p_next: std::ptr::null(),
        flags: 0,
        queue_family_index: family,
        queue_count: 1,
        p_queue_priorities: &prio,
    };
    let mut features: vk::Features = unsafe { std::mem::zeroed() };
    // Out-of-range buffer reads return zero instead of faulting, which is what WebGPU promises.
    features.robust_buffer_access = u32::from(robust);
    let info = vk::DeviceCreateInfo {
        s_type: vk::ST_DEVICE_CREATE_INFO,
        p_next: std::ptr::null(),
        flags: 0,
        queue_create_info_count: 1,
        p_queue_create_infos: &queue_info,
        enabled_layer_count: 0,
        pp_enabled_layer_names: std::ptr::null(),
        enabled_extension_count: 0,
        pp_enabled_extension_names: std::ptr::null(),
        p_enabled_features: &features,
    };
    let mut dev = 0;
    let r = unsafe { (f.create_device)(phys, &info, std::ptr::null(), &mut dev) };
    if r != vk::SUCCESS {
        return Err(format!("vkCreateDevice failed ({r})"));
    }
    let mut queue = 0;
    unsafe { (f.get_device_queue)(dev, family, 0, &mut queue) };
    let types = mem.memory_types[..mem.memory_type_count as usize].to_vec();
    Ok(Arc::new(Dev {
        vk: inst.clone(),
        mem,
        family,
        dev,
        queue,
        alloc: Mutex::new(Allocator::new(inst.clone(), dev, &types)),
        pools: Mutex::new(Vec::new()),
        free: Mutex::new(Vec::new()),
        submit_lock: Mutex::new(()),
    }))
}

impl Drop for Dev {
    fn drop(&mut self) {
        let f = &self.vk.fns;
        unsafe {
            (f.device_wait_idle)(self.dev);
            for slot in self.free.get_mut().unwrap_or_else(|p| p.into_inner()).drain(..) {
                (f.destroy_fence)(self.dev, slot.fence, std::ptr::null());
                (f.destroy_command_pool)(self.dev, slot.pool, std::ptr::null());
            }
            for pool in self.pools.get_mut().unwrap_or_else(|p| p.into_inner()).drain(..) {
                (f.destroy_descriptor_pool)(self.dev, pool, std::ptr::null());
            }
            self.alloc.get_mut().unwrap_or_else(|p| p.into_inner()).release_all();
            (f.destroy_device)(self.dev, std::ptr::null());
        }
    }
}

impl Dev {
    fn check(&self, what: &str, code: i32) -> Error {
        failed(what, code)
    }

    /// Picks the memory type for a buffer. Mappable buffers need coherent host memory; the rest prefer VRAM
    /// that the host cannot see, so a discrete card keeps its small host-visible window free.
    fn memory_type(&self, bits: u32, host: bool, read_back: bool) -> Option<u32> {
        let m = &self.mem;
        let mut best: Option<(u32, u32)> = None;
        for i in 0..m.memory_type_count {
            if bits & (1 << i) == 0 {
                continue;
            }
            let fl = m.memory_types[i as usize].property_flags;
            let visible = fl & vk::MEM_HOST_VISIBLE != 0;
            let score = if host {
                if !visible || fl & vk::MEM_HOST_COHERENT == 0 {
                    continue;
                }
                1 + u32::from(read_back && fl & vk::MEM_HOST_CACHED != 0) * 4
                    + u32::from(fl & vk::MEM_DEVICE_LOCAL == 0)
            } else {
                1 + u32::from(fl & vk::MEM_DEVICE_LOCAL != 0) * 4 + u32::from(!visible)
            };
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, i));
            }
        }
        best.map(|(_, i)| i)
    }

    fn slot(&self) -> Result<Slot, Error> {
        let f = &self.vk.fns;
        if let Some(s) = lock(&self.free).pop() {
            unsafe {
                (f.reset_command_pool)(self.dev, s.pool, 0);
                (f.reset_fences)(self.dev, 1, &s.fence);
            }
            return Ok(s);
        }
        unsafe {
            let pool_info = vk::CommandPoolCreateInfo {
                s_type: vk::ST_COMMAND_POOL_CREATE_INFO,
                p_next: std::ptr::null(),
                flags: vk::CMD_POOL_TRANSIENT,
                queue_family_index: self.family,
            };
            let mut pool = 0;
            let r = (f.create_command_pool)(self.dev, &pool_info, std::ptr::null(), &mut pool);
            if r != vk::SUCCESS {
                return Err(self.check("vkCreateCommandPool", r));
            }
            let alloc = vk::CommandBufferAllocateInfo {
                s_type: vk::ST_COMMAND_BUFFER_ALLOCATE_INFO,
                p_next: std::ptr::null(),
                command_pool: pool,
                level: 0,
                command_buffer_count: 1,
            };
            let mut cmd = 0;
            let r = (f.allocate_command_buffers)(self.dev, &alloc, &mut cmd);
            if r != vk::SUCCESS {
                (f.destroy_command_pool)(self.dev, pool, std::ptr::null());
                return Err(self.check("vkAllocateCommandBuffers", r));
            }
            let fence_info =
                vk::FenceCreateInfo { s_type: vk::ST_FENCE_CREATE_INFO, p_next: std::ptr::null(), flags: 0 };
            let mut fence = 0;
            let r = (f.create_fence)(self.dev, &fence_info, std::ptr::null(), &mut fence);
            if r != vk::SUCCESS {
                (f.destroy_command_pool)(self.dev, pool, std::ptr::null());
                return Err(self.check("vkCreateFence", r));
            }
            Ok(Slot { pool, cmd, fence })
        }
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Buffers
struct Buf {
    dev: Arc<Dev>,
    buf: Nd,
    alloc: Alloc,
}

impl Drop for Buf {
    fn drop(&mut self) {
        unsafe { (self.dev.vk.fns.destroy_buffer)(self.dev.dev, self.buf, std::ptr::null()) };
        lock(&self.dev.alloc).free(self.alloc);
    }
}

impl HalBuffer for Buf {
    fn host(&self) -> bool {
        !self.alloc.ptr.is_null()
    }
    fn map(&self) -> *mut u8 {
        self.alloc.ptr
    }
    fn unmap(&self) {}
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Layouts, pipelines, bind groups
struct Layout {
    dev: Arc<Dev>,
    raw: Nd,
}

impl Drop for Layout {
    fn drop(&mut self) {
        unsafe { (self.dev.vk.fns.destroy_descriptor_set_layout)(self.dev.dev, self.raw, std::ptr::null()) };
    }
}

impl HalLayout for Layout {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Pipeline {
    dev: Arc<Dev>,
    pipeline: Nd,
    layout: Nd,
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        let f = &self.dev.vk.fns;
        unsafe {
            (f.destroy_pipeline)(self.dev.dev, self.pipeline, std::ptr::null());
            (f.destroy_pipeline_layout)(self.dev.dev, self.layout, std::ptr::null());
        }
    }
}

impl HalPipeline for Pipeline {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct BindGroup {
    dev: Arc<Dev>,
    set: Nd,
    pool: Nd,
}

impl Drop for BindGroup {
    fn drop(&mut self) {
        let _pools = lock(&self.dev.pools);
        unsafe { (self.dev.vk.fns.free_descriptor_sets)(self.dev.dev, self.pool, 1, &self.set) };
    }
}

impl HalBindGroup for BindGroup {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Fence {
    dev: Arc<Dev>,
    slot: Option<Slot>,
}

impl HalFence for Fence {
    fn done(&self) -> bool {
        let slot = self.slot.as_ref().expect("slot is present until drop");
        unsafe { (self.dev.vk.fns.get_fence_status)(self.dev.dev, slot.fence) == vk::SUCCESS }
    }
    fn wait(&self, timeout_ns: u64) -> Wait {
        let slot = self.slot.as_ref().expect("slot is present until drop");
        let r = unsafe { (self.dev.vk.fns.wait_for_fences)(self.dev.dev, 1, &slot.fence, 1, timeout_ns) };
        if r == vk::TIMEOUT {
            Wait::Timeout
        } else if r != vk::SUCCESS {
            // A lost device never signals; callers give up on everything so they do not hang.
            Wait::Lost
        } else {
            Wait::Done
        }
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            // The command pool may only be reset once the GPU has finished with it.
            unsafe { (self.dev.vk.fns.wait_for_fences)(self.dev.dev, 1, &slot.fence, 1, u64::MAX) };
            lock(&self.dev.free).push(slot);
        }
    }
}

fn descriptor_type(kind: BindingKind) -> u32 {
    if kind == BindingKind::Uniform { vk::DESC_UNIFORM_BUFFER } else { vk::DESC_STORAGE_BUFFER }
}

/// Takes a descriptor set from the newest pool that has room, or from a fresh pool.
fn allocate_set(d: &Arc<Dev>, layout: Nd) -> Result<(Nd, Nd), Error> {
    let f = &d.vk.fns;
    let mut pools = lock(&d.pools);
    let try_in = |pool: Nd| -> Result<Nd, i32> {
        let info = vk::DescriptorSetAllocateInfo {
            s_type: vk::ST_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: std::ptr::null(),
            descriptor_pool: pool,
            descriptor_set_count: 1,
            p_set_layouts: &layout,
        };
        let mut set = 0;
        let r = unsafe { (f.allocate_descriptor_sets)(d.dev, &info, &mut set) };
        if r == vk::SUCCESS { Ok(set) } else { Err(r) }
    };
    for &pool in pools.iter().rev() {
        if let Ok(set) = try_in(pool) {
            return Ok((set, pool));
        }
    }
    let sizes = [
        vk::DescriptorPoolSize { ty: vk::DESC_STORAGE_BUFFER, descriptor_count: 8192 },
        vk::DescriptorPoolSize { ty: vk::DESC_UNIFORM_BUFFER, descriptor_count: 4096 },
    ];
    let info = vk::DescriptorPoolCreateInfo {
        s_type: vk::ST_DESCRIPTOR_POOL_CREATE_INFO,
        p_next: std::ptr::null(),
        flags: vk::POOL_FREE_DESCRIPTOR_SET,
        max_sets: 1024,
        pool_size_count: 2,
        p_pool_sizes: sizes.as_ptr(),
    };
    let mut pool = 0;
    let r = unsafe { (f.create_descriptor_pool)(d.dev, &info, std::ptr::null(), &mut pool) };
    if r != vk::SUCCESS {
        return Err(d.check("vkCreateDescriptorPool", r));
    }
    pools.push(pool);
    match try_in(pool) {
        Ok(set) => Ok((set, pool)),
        Err(r) => Err(Error::internal(format!("vkAllocateDescriptorSets failed ({r})"))),
    }
}

impl Hal for Dev {
    fn new_texture(&self, width: u32, height: u32, format: TextureFormat) -> Result<Box<dyn HalTexture>, Error> {
        self.create_texture(width, height, format)
    }

    fn new_render_pipeline(
        &self,
        info: &RenderInfo<'_>,
        layouts: &[&dyn HalLayout],
    ) -> Result<Box<dyn HalPipeline>, Error> {
        self.create_render_pipeline(info, layouts)
    }

    fn new_buffer(&self, size: u64, host: bool, read_back: bool) -> Result<Box<dyn HalBuffer>, Error> {
        // `self` is always inside an Arc (see `open`); the buffer keeps it alive.
        let this = self.arc();
        let f = &self.vk.fns;
        let alloc_size = round4(size).max(4);
        let info = vk::BufferCreateInfo {
            s_type: vk::ST_BUFFER_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            size: alloc_size,
            usage: VK_BUFFER_USAGE,
            sharing_mode: 0,
            queue_family_index_count: 0,
            p_queue_family_indices: std::ptr::null(),
        };
        let mut buf = 0;
        let r = unsafe { (f.create_buffer)(self.dev, &info, std::ptr::null(), &mut buf) };
        if r != vk::SUCCESS {
            return Err(self.check("vkCreateBuffer", r));
        }
        let mut req = vk::MemoryRequirements::default();
        unsafe { (f.get_buffer_memory_requirements)(self.dev, buf, &mut req) };
        let Some(ty) = self.memory_type(req.memory_type_bits, host, read_back) else {
            unsafe { (f.destroy_buffer)(self.dev, buf, std::ptr::null()) };
            return Err(Error::internal("no suitable memory type"));
        };
        let alloc = lock(&self.alloc).alloc(ty, req.size, req.alignment);
        let alloc = match alloc {
            Ok(a) => a,
            Err(code) => {
                unsafe { (f.destroy_buffer)(self.dev, buf, std::ptr::null()) };
                return Err(if code == vk::ERROR_OUT_OF_DEVICE_MEMORY || code == vk::ERROR_OUT_OF_HOST_MEMORY {
                    Error::out_of_memory(format!("a buffer of {size} bytes does not fit in device memory"))
                } else {
                    Error::internal(format!("vkAllocateMemory failed ({code})"))
                });
            }
        };
        let r = unsafe { (f.bind_buffer_memory)(self.dev, buf, alloc.memory, alloc.offset) };
        if r != vk::SUCCESS {
            lock(&self.alloc).free(alloc);
            unsafe { (f.destroy_buffer)(self.dev, buf, std::ptr::null()) };
            return Err(Error::internal(format!("vkBindBufferMemory failed ({r})")));
        }
        Ok(Box::new(Buf { dev: this, buf, alloc }))
    }

    fn new_layout(&self, entries: &[LayoutEntry]) -> Result<Box<dyn HalLayout>, Error> {
        let bindings: Vec<vk::DescriptorSetLayoutBinding> = entries
            .iter()
            .map(|&(binding, kind, _)| vk::DescriptorSetLayoutBinding {
                binding,
                descriptor_type: descriptor_type(kind),
                descriptor_count: 1,
                stage_flags: vk::STAGE_COMPUTE | vk::STAGE_VERTEX | vk::STAGE_FRAGMENT,
                p_immutable_samplers: std::ptr::null(),
            })
            .collect();
        let info = vk::DescriptorSetLayoutCreateInfo {
            s_type: vk::ST_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            binding_count: bindings.len() as u32,
            p_bindings: bindings.as_ptr(),
        };
        let mut raw = 0;
        let r = unsafe { (self.vk.fns.create_descriptor_set_layout)(self.dev, &info, std::ptr::null(), &mut raw) };
        if r != vk::SUCCESS {
            return Err(self.check("vkCreateDescriptorSetLayout", r));
        }
        Ok(Box::new(Layout { dev: self.arc(), raw }))
    }

    fn new_pipeline(&self, shader: &ShaderInfo<'_>, layouts: &[&dyn HalLayout]) -> Result<Box<dyn HalPipeline>, Error> {
        let out = shader.spirv;
        let f = &self.vk.fns;
        let raws: Vec<Nd> = layouts.iter().map(|l| down::<Layout>(l.as_any()).raw).collect();
        let layout_info = vk::PipelineLayoutCreateInfo {
            s_type: vk::ST_PIPELINE_LAYOUT_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            set_layout_count: raws.len() as u32,
            p_set_layouts: raws.as_ptr(),
            push_constant_range_count: 0,
            p_push_constant_ranges: std::ptr::null(),
        };
        let mut layout = 0;
        let r = unsafe { (f.create_pipeline_layout)(self.dev, &layout_info, std::ptr::null(), &mut layout) };
        if r != vk::SUCCESS {
            return Err(self.check("vkCreatePipelineLayout", r));
        }
        let module_info = vk::ShaderModuleCreateInfo {
            s_type: vk::ST_SHADER_MODULE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            code_size: out.words.len() * 4,
            p_code: out.words.as_ptr(),
        };
        let mut module = 0;
        let r = unsafe { (f.create_shader_module)(self.dev, &module_info, std::ptr::null(), &mut module) };
        if r != vk::SUCCESS {
            unsafe { (f.destroy_pipeline_layout)(self.dev, layout, std::ptr::null()) };
            return Err(self.check("vkCreateShaderModule", r));
        }
        let stage = vk::PipelineShaderStageCreateInfo {
            s_type: vk::ST_PIPELINE_SHADER_STAGE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            stage: vk::STAGE_COMPUTE,
            module,
            p_name: c"main".as_ptr(),
            p_specialization_info: std::ptr::null(),
        };
        let info = vk::ComputePipelineCreateInfo {
            s_type: vk::ST_COMPUTE_PIPELINE_CREATE_INFO,
            p_next: std::ptr::null(),
            flags: 0,
            stage,
            layout,
            base_pipeline_handle: 0,
            base_pipeline_index: -1,
        };
        let mut pipeline = 0;
        let r = unsafe { (f.create_compute_pipelines)(self.dev, 0, 1, &info, std::ptr::null(), &mut pipeline) };
        unsafe { (f.destroy_shader_module)(self.dev, module, std::ptr::null()) };
        if r != vk::SUCCESS {
            unsafe { (f.destroy_pipeline_layout)(self.dev, layout, std::ptr::null()) };
            return Err(self.check("vkCreateComputePipelines", r));
        }
        Ok(Box::new(Pipeline { dev: self.arc(), pipeline, layout }))
    }

    fn new_bind_group(
        &self,
        layout: &dyn HalLayout,
        entries: &[BindEntry<'_>],
    ) -> Result<Box<dyn HalBindGroup>, Error> {
        let l = down::<Layout>(layout.as_any());
        let this = self.arc();
        let (set, pool) = allocate_set(&this, l.raw)?;
        let infos: Vec<vk::DescriptorBufferInfo> = entries
            .iter()
            .map(|e| vk::DescriptorBufferInfo {
                buffer: down::<Buf>(e.buffer.as_any()).buf,
                offset: e.offset,
                range: e.size,
            })
            .collect();
        let writes: Vec<vk::WriteDescriptorSet> = entries
            .iter()
            .zip(&infos)
            .map(|(e, info)| vk::WriteDescriptorSet {
                s_type: vk::ST_WRITE_DESCRIPTOR_SET,
                p_next: std::ptr::null(),
                dst_set: set,
                dst_binding: e.binding,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: descriptor_type(e.kind),
                p_image_info: std::ptr::null(),
                p_buffer_info: info,
                p_texel_buffer_view: std::ptr::null(),
            })
            .collect();
        unsafe {
            (self.vk.fns.update_descriptor_sets)(self.dev, writes.len() as u32, writes.as_ptr(), 0, std::ptr::null())
        };
        Ok(Box::new(BindGroup { dev: this, set, pool }))
    }

    fn submit(&self, ops: &[Op<'_>]) -> Result<Box<dyn HalFence>, Error> {
        let f = &self.vk.fns;
        let slot = self.slot()?;
        let barrier = vk::MemoryBarrier {
            s_type: vk::ST_MEMORY_BARRIER,
            p_next: std::ptr::null(),
            src_access_mask: vk::ACCESS_MEMORY_READ | vk::ACCESS_MEMORY_WRITE,
            dst_access_mask: vk::ACCESS_MEMORY_READ | vk::ACCESS_MEMORY_WRITE,
        };
        let host_barrier = vk::MemoryBarrier {
            s_type: vk::ST_MEMORY_BARRIER,
            p_next: std::ptr::null(),
            src_access_mask: vk::ACCESS_MEMORY_WRITE,
            dst_access_mask: vk::ACCESS_HOST_READ | vk::ACCESS_HOST_WRITE,
        };
        let stages = vk::PIPE_STAGE_ALL_COMMANDS;
        unsafe {
            let begin = vk::CommandBufferBeginInfo {
                s_type: vk::ST_COMMAND_BUFFER_BEGIN_INFO,
                p_next: std::ptr::null(),
                flags: vk::CMD_BEGIN_ONE_TIME,
                p_inheritance_info: std::ptr::null(),
            };
            (f.begin_command_buffer)(slot.cmd, &begin);
            let mut first = true;
            let mut bound: (usize, [usize; 8]) = (0, [0; 8]);
            for op in ops {
                if !first {
                    (f.cmd_pipeline_barrier)(
                        slot.cmd,
                        stages,
                        stages,
                        0,
                        1,
                        &barrier,
                        0,
                        std::ptr::null(),
                        0,
                        std::ptr::null(),
                    );
                }
                first = false;
                match op {
                    Op::InitTexture { texture } => self.init_texture(slot.cmd, *texture),
                    Op::Render { texture, clear, draws } => {
                        self.render(slot.cmd, *texture, *clear, draws);
                        // Graphics binds do not disturb the compute state, but stay conservative.
                        bound = (0, [0; 8]);
                    }
                    Op::CopyTexture { texture, buffer, offset, bytes_per_row } => {
                        self.copy_texture(slot.cmd, *texture, *buffer, *offset, *bytes_per_row)
                    }
                    Op::Copy { src, dst, src_offset, dst_offset, size } => {
                        let region = vk::BufferCopy { src_offset: *src_offset, dst_offset: *dst_offset, size: *size };
                        (f.cmd_copy_buffer)(
                            slot.cmd,
                            down::<Buf>(src.as_any()).buf,
                            down::<Buf>(dst.as_any()).buf,
                            1,
                            &region,
                        );
                    }
                    Op::Clear { buffer, offset, size } => {
                        (f.cmd_fill_buffer)(slot.cmd, down::<Buf>(buffer.as_any()).buf, *offset, *size, 0);
                    }
                    Op::Dispatch { pipeline, sets, groups } => {
                        let p = down::<Pipeline>(pipeline.as_any());
                        let pp = p as *const Pipeline as usize;
                        if bound.0 != pp {
                            (f.cmd_bind_pipeline)(slot.cmd, vk::BIND_POINT_COMPUTE, p.pipeline);
                            bound = (pp, [0; 8]);
                        }
                        for (i, set) in sets.iter().enumerate() {
                            let s = down::<BindGroup>(set.as_any());
                            let sp = s as *const BindGroup as usize;
                            if i < 8 && bound.1[i] != sp {
                                (f.cmd_bind_descriptor_sets)(
                                    slot.cmd,
                                    vk::BIND_POINT_COMPUTE,
                                    p.layout,
                                    i as u32,
                                    1,
                                    &s.set,
                                    0,
                                    std::ptr::null(),
                                );
                                bound.1[i] = sp;
                            }
                        }
                        (f.cmd_dispatch)(slot.cmd, groups[0], groups[1], groups[2]);
                    }
                }
            }
            (f.cmd_pipeline_barrier)(
                slot.cmd,
                stages,
                vk::PIPE_STAGE_HOST,
                0,
                1,
                &host_barrier,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
            );
            (f.end_command_buffer)(slot.cmd);
            let submit = vk::SubmitInfo {
                s_type: vk::ST_SUBMIT_INFO,
                p_next: std::ptr::null(),
                wait_semaphore_count: 0,
                p_wait_semaphores: std::ptr::null(),
                p_wait_dst_stage_mask: std::ptr::null(),
                command_buffer_count: 1,
                p_command_buffers: &slot.cmd,
                signal_semaphore_count: 0,
                p_signal_semaphores: std::ptr::null(),
            };
            let _q = lock(&self.submit_lock);
            let r = (f.queue_submit)(self.queue, 1, &submit, slot.fence);
            if r != vk::SUCCESS {
                lock(&self.free).push(slot);
                return Err(self.check("vkQueueSubmit", r));
            }
        }
        Ok(Box::new(Fence { dev: self.arc(), slot: Some(slot) }))
    }

    fn wait_idle(&self) {
        unsafe { (self.vk.fns.device_wait_idle)(self.dev) };
    }
}

impl Dev {
    /// The `Arc` this device lives in. Handles keep it alive, so they need a strong reference to it.
    fn arc(&self) -> Arc<Dev> {
        // SAFETY: every `Dev` is created by `open` inside an `Arc`, and `&self` only exists through that `Arc`.
        unsafe {
            Arc::increment_strong_count(self as *const Dev);
            Arc::from_raw(self as *const Dev)
        }
    }
}
