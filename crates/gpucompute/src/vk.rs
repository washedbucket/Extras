//! The slice of the Vulkan 1.1 C API the compute backend needs: library loading (dlopen / LoadLibrary), the structs
//! as `repr(C)` with their sizes checked at compile time, and a table of the ~50 functions we call. Handles that
//! the spec calls dispatchable are `usize`, the others `u64`; `usize` follows the pointer width, so the size checks below hold on 64-bit only.

#![allow(clippy::too_many_arguments)]

#[cfg(not(windows))]
use std::ffi::c_int;
use std::ffi::{CString, c_char, c_void};

pub use crate::vkg::*;

pub type Handle = usize;
pub type Nd = u64;

pub const SUCCESS: i32 = 0;
pub const TIMEOUT: i32 = 2;
pub const ERROR_OUT_OF_HOST_MEMORY: i32 = -1;
pub const ERROR_OUT_OF_DEVICE_MEMORY: i32 = -2;

pub const fn version(major: u32, minor: u32) -> u32 {
    (major << 22) | (minor << 12)
}

/// VkStructureType values
pub const ST_APPLICATION_INFO: u32 = 0;
pub const ST_INSTANCE_CREATE_INFO: u32 = 1;
pub const ST_DEVICE_QUEUE_CREATE_INFO: u32 = 2;
pub const ST_DEVICE_CREATE_INFO: u32 = 3;
pub const ST_SUBMIT_INFO: u32 = 4;
pub const ST_MEMORY_ALLOCATE_INFO: u32 = 5;
pub const ST_FENCE_CREATE_INFO: u32 = 8;
pub const ST_BUFFER_CREATE_INFO: u32 = 12;
pub const ST_SHADER_MODULE_CREATE_INFO: u32 = 16;
pub const ST_PIPELINE_SHADER_STAGE_CREATE_INFO: u32 = 18;
pub const ST_COMPUTE_PIPELINE_CREATE_INFO: u32 = 29;
pub const ST_PIPELINE_LAYOUT_CREATE_INFO: u32 = 30;
pub const ST_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: u32 = 32;
pub const ST_DESCRIPTOR_POOL_CREATE_INFO: u32 = 33;
pub const ST_DESCRIPTOR_SET_ALLOCATE_INFO: u32 = 34;
pub const ST_WRITE_DESCRIPTOR_SET: u32 = 35;
pub const ST_COMMAND_POOL_CREATE_INFO: u32 = 39;
pub const ST_COMMAND_BUFFER_ALLOCATE_INFO: u32 = 40;
pub const ST_COMMAND_BUFFER_BEGIN_INFO: u32 = 42;
pub const ST_MEMORY_BARRIER: u32 = 46;
pub const ST_PHYSICAL_DEVICE_PROPERTIES_2: u32 = 1_000_059_001;
pub const ST_PHYSICAL_DEVICE_MAINTENANCE_3_PROPERTIES: u32 = 1_000_168_000;
pub const ST_PHYSICAL_DEVICE_DRIVER_PROPERTIES: u32 = 1_000_196_000;

pub const QUEUE_COMPUTE: u32 = 0x2;
pub const QUEUE_GRAPHICS: u32 = 0x1;

pub const MEM_DEVICE_LOCAL: u32 = 0x1;
pub const MEM_HOST_VISIBLE: u32 = 0x2;
pub const MEM_HOST_COHERENT: u32 = 0x4;
pub const MEM_HOST_CACHED: u32 = 0x8;

pub const BUF_TRANSFER_SRC: u32 = 0x1;
pub const BUF_TRANSFER_DST: u32 = 0x2;
pub const BUF_UNIFORM: u32 = 0x10;
pub const BUF_STORAGE: u32 = 0x20;

pub const DESC_UNIFORM_BUFFER: u32 = 6;
pub const DESC_STORAGE_BUFFER: u32 = 7;
pub const STAGE_COMPUTE: u32 = 0x20;
pub const STAGE_VERTEX: u32 = 0x1;
pub const STAGE_FRAGMENT: u32 = 0x10;
pub const BUF_INDEX: u32 = 0x40;
pub const BUF_VERTEX: u32 = 0x80;
pub const ACCESS_MEMORY_READ: u32 = 0x8000;
pub const ACCESS_MEMORY_WRITE: u32 = 0x1_0000;
pub const PIPE_STAGE_ALL_COMMANDS: u32 = 0x1_0000;

pub const PIPE_STAGE_COMPUTE: u32 = 0x800;
pub const PIPE_STAGE_TRANSFER: u32 = 0x1000;
pub const PIPE_STAGE_HOST: u32 = 0x4000;
pub const ACCESS_SHADER_READ: u32 = 0x20;
pub const ACCESS_SHADER_WRITE: u32 = 0x40;
pub const ACCESS_TRANSFER_READ: u32 = 0x800;
pub const ACCESS_TRANSFER_WRITE: u32 = 0x1000;
pub const ACCESS_HOST_READ: u32 = 0x2000;
pub const ACCESS_HOST_WRITE: u32 = 0x4000;

pub const POOL_FREE_DESCRIPTOR_SET: u32 = 0x1;
pub const CMD_POOL_TRANSIENT: u32 = 0x1;
pub const CMD_BEGIN_ONE_TIME: u32 = 0x1;
pub const BIND_POINT_COMPUTE: u32 = 1;

pub const DEVICE_TYPE_INTEGRATED: u32 = 1;
pub const DEVICE_TYPE_DISCRETE: u32 = 2;
pub const DEVICE_TYPE_VIRTUAL: u32 = 3;
pub const DEVICE_TYPE_CPU: u32 = 4;

#[repr(C)]
pub struct ApplicationInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub p_application_name: *const c_char,
    pub application_version: u32,
    pub p_engine_name: *const c_char,
    pub engine_version: u32,
    pub api_version: u32,
}

#[repr(C)]
pub struct InstanceCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub p_application_info: *const ApplicationInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
}

#[repr(C)]
pub struct DeviceQueueCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub queue_family_index: u32,
    pub queue_count: u32,
    pub p_queue_priorities: *const f32,
}

#[repr(C)]
pub struct DeviceCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub queue_create_info_count: u32,
    pub p_queue_create_infos: *const DeviceQueueCreateInfo,
    pub enabled_layer_count: u32,
    pub pp_enabled_layer_names: *const *const c_char,
    pub enabled_extension_count: u32,
    pub pp_enabled_extension_names: *const *const c_char,
    pub p_enabled_features: *const Features,
}

/// The 55 `VkBool32` feature switches; only `robust_buffer_access` is ever set.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Features {
    pub robust_buffer_access: u32,
    pub rest: [u32; 54],
}

#[repr(C)]
pub struct BufferCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub size: u64,
    pub usage: u32,
    pub sharing_mode: u32,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
}

#[repr(C)]
pub struct MemoryAllocateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub allocation_size: u64,
    pub memory_type_index: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct MemoryRequirements {
    pub size: u64,
    pub alignment: u64,
    pub memory_type_bits: u32,
}

#[repr(C)]
pub struct SubmitInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub wait_semaphore_count: u32,
    pub p_wait_semaphores: *const Nd,
    pub p_wait_dst_stage_mask: *const u32,
    pub command_buffer_count: u32,
    pub p_command_buffers: *const Handle,
    pub signal_semaphore_count: u32,
    pub p_signal_semaphores: *const Nd,
}

#[repr(C)]
pub struct FenceCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
}

#[repr(C)]
pub struct ShaderModuleCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub code_size: usize,
    pub p_code: *const u32,
}

#[repr(C)]
pub struct PipelineShaderStageCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub stage: u32,
    pub module: Nd,
    pub p_name: *const c_char,
    pub p_specialization_info: *const c_void,
}

#[repr(C)]
pub struct ComputePipelineCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub stage: PipelineShaderStageCreateInfo,
    pub layout: Nd,
    pub base_pipeline_handle: Nd,
    pub base_pipeline_index: i32,
}

#[repr(C)]
pub struct PipelineLayoutCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub set_layout_count: u32,
    pub p_set_layouts: *const Nd,
    pub push_constant_range_count: u32,
    pub p_push_constant_ranges: *const c_void,
}

#[repr(C)]
pub struct DescriptorSetLayoutBinding {
    pub binding: u32,
    pub descriptor_type: u32,
    pub descriptor_count: u32,
    pub stage_flags: u32,
    pub p_immutable_samplers: *const Nd,
}

#[repr(C)]
pub struct DescriptorSetLayoutCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub binding_count: u32,
    pub p_bindings: *const DescriptorSetLayoutBinding,
}

#[repr(C)]
pub struct DescriptorPoolSize {
    pub ty: u32,
    pub descriptor_count: u32,
}

#[repr(C)]
pub struct DescriptorPoolCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub max_sets: u32,
    pub pool_size_count: u32,
    pub p_pool_sizes: *const DescriptorPoolSize,
}

#[repr(C)]
pub struct DescriptorSetAllocateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub descriptor_pool: Nd,
    pub descriptor_set_count: u32,
    pub p_set_layouts: *const Nd,
}

#[repr(C)]
pub struct DescriptorBufferInfo {
    pub buffer: Nd,
    pub offset: u64,
    pub range: u64,
}

#[repr(C)]
pub struct WriteDescriptorSet {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub dst_set: Nd,
    pub dst_binding: u32,
    pub dst_array_element: u32,
    pub descriptor_count: u32,
    pub descriptor_type: u32,
    pub p_image_info: *const c_void,
    pub p_buffer_info: *const DescriptorBufferInfo,
    pub p_texel_buffer_view: *const c_void,
}

#[repr(C)]
pub struct CommandPoolCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub queue_family_index: u32,
}

#[repr(C)]
pub struct CommandBufferAllocateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub command_pool: Nd,
    pub level: u32,
    pub command_buffer_count: u32,
}

#[repr(C)]
pub struct CommandBufferBeginInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub p_inheritance_info: *const c_void,
}

#[repr(C)]
pub struct MemoryBarrier {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub src_access_mask: u32,
    pub dst_access_mask: u32,
}

#[repr(C)]
pub struct BufferCopy {
    pub src_offset: u64,
    pub dst_offset: u64,
    pub size: u64,
}

#[repr(C)]
pub struct QueueFamilyProperties {
    pub queue_flags: u32,
    pub queue_count: u32,
    pub timestamp_valid_bits: u32,
    pub min_image_transfer_granularity: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryType {
    pub property_flags: u32,
    pub heap_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryHeap {
    pub size: u64,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MemoryProperties {
    pub memory_type_count: u32,
    pub memory_types: [MemoryType; 32],
    pub memory_heap_count: u32,
    pub memory_heaps: [MemoryHeap; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Properties {
    pub api_version: u32,
    pub driver_version: u32,
    pub vendor_id: u32,
    pub device_id: u32,
    pub device_type: u32,
    pub device_name: [u8; 256],
    pub pipeline_cache_uuid: [u8; 16],
    pub limits: PhysLimits,
    pub sparse_properties: [u32; 5],
}

#[repr(C)]
pub struct Properties2 {
    pub s_type: u32,
    pub p_next: *mut c_void,
    pub properties: Properties,
}

#[repr(C)]
pub struct DriverProperties {
    pub s_type: u32,
    pub p_next: *mut c_void,
    pub driver_id: u32,
    pub driver_name: [u8; 256],
    pub driver_info: [u8; 256],
    pub conformance_version: [u8; 4],
}

#[repr(C)]
pub struct Maintenance3Properties {
    pub s_type: u32,
    pub p_next: *mut c_void,
    pub max_per_set_descriptors: u32,
    pub max_memory_allocation_size: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PhysLimits {
    pub max_image_dimension1d: u32,
    pub max_image_dimension2d: u32,
    pub max_image_dimension3d: u32,
    pub max_image_dimension_cube: u32,
    pub max_image_array_layers: u32,
    pub max_texel_buffer_elements: u32,
    pub max_uniform_buffer_range: u32,
    pub max_storage_buffer_range: u32,
    pub max_push_constants_size: u32,
    pub max_memory_allocation_count: u32,
    pub max_sampler_allocation_count: u32,
    pub buffer_image_granularity: u64,
    pub sparse_address_space_size: u64,
    pub max_bound_descriptor_sets: u32,
    pub max_per_stage_descriptor_samplers: u32,
    pub max_per_stage_descriptor_uniform_buffers: u32,
    pub max_per_stage_descriptor_storage_buffers: u32,
    pub max_per_stage_descriptor_sampled_images: u32,
    pub max_per_stage_descriptor_storage_images: u32,
    pub max_per_stage_descriptor_input_attachments: u32,
    pub max_per_stage_resources: u32,
    pub max_descriptor_set_samplers: u32,
    pub max_descriptor_set_uniform_buffers: u32,
    pub max_descriptor_set_uniform_buffers_dynamic: u32,
    pub max_descriptor_set_storage_buffers: u32,
    pub max_descriptor_set_storage_buffers_dynamic: u32,
    pub max_descriptor_set_sampled_images: u32,
    pub max_descriptor_set_storage_images: u32,
    pub max_descriptor_set_input_attachments: u32,
    pub max_vertex_input_attributes: u32,
    pub max_vertex_input_bindings: u32,
    pub max_vertex_input_attribute_offset: u32,
    pub max_vertex_input_binding_stride: u32,
    pub max_vertex_output_components: u32,
    pub max_tessellation_generation_level: u32,
    pub max_tessellation_patch_size: u32,
    pub max_tessellation_control_per_vertex_input_components: u32,
    pub max_tessellation_control_per_vertex_output_components: u32,
    pub max_tessellation_control_per_patch_output_components: u32,
    pub max_tessellation_control_total_output_components: u32,
    pub max_tessellation_evaluation_input_components: u32,
    pub max_tessellation_evaluation_output_components: u32,
    pub max_geometry_shader_invocations: u32,
    pub max_geometry_input_components: u32,
    pub max_geometry_output_components: u32,
    pub max_geometry_output_vertices: u32,
    pub max_geometry_total_output_components: u32,
    pub max_fragment_input_components: u32,
    pub max_fragment_output_attachments: u32,
    pub max_fragment_dual_src_attachments: u32,
    pub max_fragment_combined_output_resources: u32,
    pub max_compute_shared_memory_size: u32,
    pub max_compute_work_group_count: [u32; 3],
    pub max_compute_work_group_invocations: u32,
    pub max_compute_work_group_size: [u32; 3],
    pub sub_pixel_precision_bits: u32,
    pub sub_texel_precision_bits: u32,
    pub mipmap_precision_bits: u32,
    pub max_draw_indexed_index_value: u32,
    pub max_draw_indirect_count: u32,
    pub max_sampler_lod_bias: f32,
    pub max_sampler_anisotropy: f32,
    pub max_viewports: u32,
    pub max_viewport_dimensions: [u32; 2],
    pub viewport_bounds_range: [f32; 2],
    pub viewport_sub_pixel_bits: u32,
    pub min_memory_map_alignment: usize,
    pub min_texel_buffer_offset_alignment: u64,
    pub min_uniform_buffer_offset_alignment: u64,
    pub min_storage_buffer_offset_alignment: u64,
    pub min_texel_offset: i32,
    pub max_texel_offset: u32,
    pub min_texel_gather_offset: i32,
    pub max_texel_gather_offset: u32,
    pub min_interpolation_offset: f32,
    pub max_interpolation_offset: f32,
    pub sub_pixel_interpolation_offset_bits: u32,
    pub max_framebuffer_width: u32,
    pub max_framebuffer_height: u32,
    pub max_framebuffer_layers: u32,
    pub framebuffer_color_sample_counts: u32,
    pub framebuffer_depth_sample_counts: u32,
    pub framebuffer_stencil_sample_counts: u32,
    pub framebuffer_no_attachments_sample_counts: u32,
    pub max_color_attachments: u32,
    pub sampled_image_color_sample_counts: u32,
    pub sampled_image_integer_sample_counts: u32,
    pub sampled_image_depth_sample_counts: u32,
    pub sampled_image_stencil_sample_counts: u32,
    pub storage_image_sample_counts: u32,
    pub max_sample_mask_words: u32,
    pub timestamp_compute_and_graphics: u32,
    pub timestamp_period: f32,
    pub max_clip_distances: u32,
    pub max_cull_distances: u32,
    pub max_combined_clip_and_cull_distances: u32,
    pub discrete_queue_priorities: u32,
    pub point_size_range: [f32; 2],
    pub line_width_range: [f32; 2],
    pub point_size_granularity: f32,
    pub line_width_granularity: f32,
    pub strict_lines: u32,
    pub standard_sample_locations: u32,
    pub optimal_buffer_copy_offset_alignment: u64,
    pub optimal_buffer_copy_row_pitch_alignment: u64,
    pub non_coherent_atom_size: u64,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<PhysLimits>() == 504);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Properties>() == 824);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<MemoryProperties>() == 520);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Features>() == 220);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ComputePipelineCreateInfo>() == 96);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<WriteDescriptorSet>() == 64);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<SubmitInfo>() == 72);

type Pfn = unsafe extern "system" fn();

macro_rules! functions {
    ($( $name:ident = $vk:literal ( $($arg:ty),* ) $(-> $ret:ty)?; )*) => {
        /// Every Vulkan function we call, resolved once through `vkGetInstanceProcAddr`.
        pub struct Fns {
            $( pub $name: unsafe extern "system" fn($($arg),*) $(-> $ret)?, )*
        }
        impl Fns {
            unsafe fn load(get: &dyn Fn(&str) -> Option<Pfn>) -> Result<Fns, String> {
                Ok(Fns { $( $name: {
                    let p = get($vk).ok_or_else(|| format!("{} is missing from the Vulkan driver", $vk))?;
                    unsafe { std::mem::transmute_copy(&p) }
                }, )* })
            }
        }
    };
}

functions! {
    create_image = "vkCreateImage"(Handle, *const ImageCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_image = "vkDestroyImage"(Handle, Nd, *const c_void);
    get_image_memory_requirements = "vkGetImageMemoryRequirements"(Handle, Nd, *mut MemoryRequirements);
    bind_image_memory = "vkBindImageMemory"(Handle, Nd, Nd, u64) -> i32;
    create_image_view = "vkCreateImageView"(Handle, *const ImageViewCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_image_view = "vkDestroyImageView"(Handle, Nd, *const c_void);
    create_render_pass = "vkCreateRenderPass"(Handle, *const RenderPassCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_render_pass = "vkDestroyRenderPass"(Handle, Nd, *const c_void);
    create_framebuffer = "vkCreateFramebuffer"(Handle, *const FramebufferCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_framebuffer = "vkDestroyFramebuffer"(Handle, Nd, *const c_void);
    create_graphics_pipelines = "vkCreateGraphicsPipelines"(Handle, Nd, u32, *const GraphicsPipelineCreateInfo, *const c_void, *mut Nd) -> i32;
    cmd_begin_render_pass = "vkCmdBeginRenderPass"(Handle, *const RenderPassBeginInfo, u32);
    cmd_end_render_pass = "vkCmdEndRenderPass"(Handle);
    cmd_bind_vertex_buffers = "vkCmdBindVertexBuffers"(Handle, u32, u32, *const Nd, *const u64);
    cmd_bind_index_buffer = "vkCmdBindIndexBuffer"(Handle, Nd, u64, u32);
    cmd_draw = "vkCmdDraw"(Handle, u32, u32, u32, u32);
    cmd_draw_indexed = "vkCmdDrawIndexed"(Handle, u32, u32, u32, i32, u32);
    cmd_set_viewport = "vkCmdSetViewport"(Handle, u32, u32, *const [f32; 6]);
    cmd_set_scissor = "vkCmdSetScissor"(Handle, u32, u32, *const Rect);
    cmd_copy_image_to_buffer = "vkCmdCopyImageToBuffer"(Handle, Nd, u32, Nd, u32, *const BufferImageCopy);
    cmd_clear_color_image = "vkCmdClearColorImage"(Handle, Nd, u32, *const [f32; 4], u32, *const SubresourceRange);
    destroy_instance = "vkDestroyInstance"(Handle, *const c_void);
    enumerate_physical_devices = "vkEnumeratePhysicalDevices"(Handle, *mut u32, *mut Handle) -> i32;
    get_physical_device_properties = "vkGetPhysicalDeviceProperties"(Handle, *mut Properties);
    get_physical_device_properties2 = "vkGetPhysicalDeviceProperties2"(Handle, *mut Properties2);
    get_physical_device_memory_properties = "vkGetPhysicalDeviceMemoryProperties"(Handle, *mut MemoryProperties);
    get_physical_device_queue_family_properties = "vkGetPhysicalDeviceQueueFamilyProperties"(Handle, *mut u32, *mut QueueFamilyProperties);
    get_physical_device_features = "vkGetPhysicalDeviceFeatures"(Handle, *mut Features);
    create_device = "vkCreateDevice"(Handle, *const DeviceCreateInfo, *const c_void, *mut Handle) -> i32;
    destroy_device = "vkDestroyDevice"(Handle, *const c_void);
    get_device_queue = "vkGetDeviceQueue"(Handle, u32, u32, *mut Handle);
    device_wait_idle = "vkDeviceWaitIdle"(Handle) -> i32;
    create_buffer = "vkCreateBuffer"(Handle, *const BufferCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_buffer = "vkDestroyBuffer"(Handle, Nd, *const c_void);
    get_buffer_memory_requirements = "vkGetBufferMemoryRequirements"(Handle, Nd, *mut MemoryRequirements);
    allocate_memory = "vkAllocateMemory"(Handle, *const MemoryAllocateInfo, *const c_void, *mut Nd) -> i32;
    free_memory = "vkFreeMemory"(Handle, Nd, *const c_void);
    bind_buffer_memory = "vkBindBufferMemory"(Handle, Nd, Nd, u64) -> i32;
    map_memory = "vkMapMemory"(Handle, Nd, u64, u64, u32, *mut *mut c_void) -> i32;
    unmap_memory = "vkUnmapMemory"(Handle, Nd);
    create_shader_module = "vkCreateShaderModule"(Handle, *const ShaderModuleCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_shader_module = "vkDestroyShaderModule"(Handle, Nd, *const c_void);
    create_descriptor_set_layout = "vkCreateDescriptorSetLayout"(Handle, *const DescriptorSetLayoutCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_descriptor_set_layout = "vkDestroyDescriptorSetLayout"(Handle, Nd, *const c_void);
    create_pipeline_layout = "vkCreatePipelineLayout"(Handle, *const PipelineLayoutCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_pipeline_layout = "vkDestroyPipelineLayout"(Handle, Nd, *const c_void);
    create_compute_pipelines = "vkCreateComputePipelines"(Handle, Nd, u32, *const ComputePipelineCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_pipeline = "vkDestroyPipeline"(Handle, Nd, *const c_void);
    create_descriptor_pool = "vkCreateDescriptorPool"(Handle, *const DescriptorPoolCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_descriptor_pool = "vkDestroyDescriptorPool"(Handle, Nd, *const c_void);
    allocate_descriptor_sets = "vkAllocateDescriptorSets"(Handle, *const DescriptorSetAllocateInfo, *mut Nd) -> i32;
    free_descriptor_sets = "vkFreeDescriptorSets"(Handle, Nd, u32, *const Nd) -> i32;
    update_descriptor_sets = "vkUpdateDescriptorSets"(Handle, u32, *const WriteDescriptorSet, u32, *const c_void);
    create_command_pool = "vkCreateCommandPool"(Handle, *const CommandPoolCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_command_pool = "vkDestroyCommandPool"(Handle, Nd, *const c_void);
    reset_command_pool = "vkResetCommandPool"(Handle, Nd, u32) -> i32;
    allocate_command_buffers = "vkAllocateCommandBuffers"(Handle, *const CommandBufferAllocateInfo, *mut Handle) -> i32;
    begin_command_buffer = "vkBeginCommandBuffer"(Handle, *const CommandBufferBeginInfo) -> i32;
    end_command_buffer = "vkEndCommandBuffer"(Handle) -> i32;
    cmd_bind_pipeline = "vkCmdBindPipeline"(Handle, u32, Nd);
    cmd_bind_descriptor_sets = "vkCmdBindDescriptorSets"(Handle, u32, Nd, u32, u32, *const Nd, u32, *const u32);
    cmd_dispatch = "vkCmdDispatch"(Handle, u32, u32, u32);
    cmd_copy_buffer = "vkCmdCopyBuffer"(Handle, Nd, Nd, u32, *const BufferCopy);
    cmd_fill_buffer = "vkCmdFillBuffer"(Handle, Nd, u64, u64, u32);
    cmd_pipeline_barrier = "vkCmdPipelineBarrier"(Handle, u32, u32, u32, u32, *const MemoryBarrier, u32, *const c_void, u32, *const c_void);
    queue_submit = "vkQueueSubmit"(Handle, u32, *const SubmitInfo, Nd) -> i32;
    create_fence = "vkCreateFence"(Handle, *const FenceCreateInfo, *const c_void, *mut Nd) -> i32;
    destroy_fence = "vkDestroyFence"(Handle, Nd, *const c_void);
    reset_fences = "vkResetFences"(Handle, u32, *const Nd) -> i32;
    wait_for_fences = "vkWaitForFences"(Handle, u32, *const Nd, u32, u64) -> i32;
    get_fence_status = "vkGetFenceStatus"(Handle, Nd) -> i32;
}

#[cfg(unix)]
pub(crate) mod dl {
    use super::*;
    #[cfg_attr(target_os = "linux", link(name = "dl"))]
    unsafe extern "C" {
        pub fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    pub unsafe fn open(path: &str) -> *mut c_void {
        let Ok(c) = CString::new(path) else { return std::ptr::null_mut() };
        // RTLD_NOW
        unsafe { dlopen(c.as_ptr(), 2) }
    }
    pub unsafe fn sym(lib: *mut c_void, name: &str) -> *mut c_void {
        let Ok(c) = CString::new(name) else { return std::ptr::null_mut() };
        unsafe { dlsym(lib, c.as_ptr()) }
    }
}

#[cfg(windows)]
pub(crate) mod dl {
    use super::*;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(name: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    pub unsafe fn open(path: &str) -> *mut c_void {
        let Ok(c) = CString::new(path) else { return std::ptr::null_mut() };
        unsafe { LoadLibraryA(c.as_ptr()) }
    }
    pub unsafe fn sym(lib: *mut c_void, name: &str) -> *mut c_void {
        let Ok(c) = CString::new(name) else { return std::ptr::null_mut() };
        unsafe { GetProcAddress(lib, c.as_ptr()) }
    }
}

/// Where the Vulkan loader lives. MoltenVK on macOS and `vulkan-1.dll` on Windows make this one backend reach
/// Metal and the Windows GPU drivers without writing MSL or HLSL.
const LIBRARIES: &[&str] = if cfg!(windows) {
    &["vulkan-1.dll"]
} else if cfg!(target_os = "macos") {
    &[
        "libvulkan.1.dylib",
        "libvulkan.dylib",
        "libMoltenVK.dylib",
        "/usr/local/lib/libvulkan.1.dylib",
        "/opt/homebrew/lib/libvulkan.1.dylib",
    ]
} else {
    &["libvulkan.so.1", "libvulkan.so"]
};

type CreateInstance = unsafe extern "system" fn(*const InstanceCreateInfo, *const c_void, *mut Handle) -> i32;
type GetInstanceProcAddr = unsafe extern "system" fn(Handle, *const c_char) -> Option<Pfn>;

/// A loaded Vulkan instance with every function resolved. Dropping it destroys the instance.
pub struct Instance {
    pub fns: Fns,
    pub handle: Handle,
}

unsafe impl Send for Instance {}
unsafe impl Sync for Instance {}

impl Instance {
    /// Loads the library and creates a Vulkan 1.1 instance, or says why that is not possible.
    pub fn new() -> Result<Instance, String> {
        unsafe {
            let mut lib = std::ptr::null_mut();
            for name in LIBRARIES {
                lib = dl::open(name);
                if !lib.is_null() {
                    break;
                }
            }
            if lib.is_null() {
                return Err("no Vulkan loader was found".into());
            }
            // The library stays loaded for the whole process: the function pointers outlive any one instance.
            let gipa = dl::sym(lib, "vkGetInstanceProcAddr");
            if gipa.is_null() {
                return Err("vkGetInstanceProcAddr is missing".into());
            }
            let gipa: GetInstanceProcAddr = std::mem::transmute(gipa);
            let create: CreateInstance = match gipa(0, c"vkCreateInstance".as_ptr()) {
                #[allow(clippy::missing_transmute_annotations)]
                Some(p) => std::mem::transmute(p),
                None => return Err("vkCreateInstance is missing".into()),
            };
            let app = ApplicationInfo {
                s_type: ST_APPLICATION_INFO,
                p_next: std::ptr::null(),
                p_application_name: c"cascade".as_ptr(),
                application_version: 1,
                p_engine_name: c"cascade-wgpu".as_ptr(),
                engine_version: 1,
                api_version: version(1, 1),
            };
            let mut extensions: Vec<*const c_char> = Vec::new();
            let mut flags = 0;
            if cfg!(target_os = "macos") {
                extensions.push(c"VK_KHR_portability_enumeration".as_ptr());
                // VK_INSTANCE_CREATE_ENUMERATE_PORTABILITY_BIT_KHR
                flags = 1;
            }
            let mut info = InstanceCreateInfo {
                s_type: ST_INSTANCE_CREATE_INFO,
                p_next: std::ptr::null(),
                flags,
                p_application_info: &app,
                enabled_layer_count: 0,
                pp_enabled_layer_names: std::ptr::null(),
                enabled_extension_count: extensions.len() as u32,
                pp_enabled_extension_names: extensions.as_ptr(),
            };
            let mut handle = 0;
            let mut r = create(&info, std::ptr::null(), &mut handle);
            if r != SUCCESS && !extensions.is_empty() {
                // An older loader that does not know the portability extension.
                info.enabled_extension_count = 0;
                info.flags = 0;
                r = create(&info, std::ptr::null(), &mut handle);
            }
            if r != SUCCESS {
                return Err(format!("vkCreateInstance failed ({r})"));
            }
            let get = |name: &str| -> Option<Pfn> {
                let c = CString::new(name).ok()?;
                gipa(handle, c.as_ptr())
            };
            match Fns::load(&get) {
                Ok(fns) => Ok(Instance { fns, handle }),
                Err(e) => Err(e),
            }
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { (self.fns.destroy_instance)(self.handle, std::ptr::null()) }
    }
}

/// A NUL-terminated byte array from the driver as a string.
pub fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}
