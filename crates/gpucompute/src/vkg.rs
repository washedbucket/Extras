//! The graphics half of the Vulkan C API the render path needs: structs as `repr(C)`.

use std::ffi::c_void;

use crate::vk::Nd;

pub const ST_IMAGE_CREATE_INFO: u32 = 14;
pub const ST_IMAGE_VIEW_CREATE_INFO: u32 = 15;
pub const ST_VERTEX_INPUT_STATE: u32 = 19;
pub const ST_INPUT_ASSEMBLY_STATE: u32 = 20;
pub const ST_VIEWPORT_STATE: u32 = 22;
pub const ST_RASTERIZATION_STATE: u32 = 23;
pub const ST_MULTISAMPLE_STATE: u32 = 24;
pub const ST_COLOR_BLEND_STATE: u32 = 26;
pub const ST_DYNAMIC_STATE: u32 = 27;
pub const ST_GRAPHICS_PIPELINE_CREATE_INFO: u32 = 28;
pub const ST_FRAMEBUFFER_CREATE_INFO: u32 = 37;
pub const ST_RENDER_PASS_CREATE_INFO: u32 = 38;
pub const ST_RENDER_PASS_BEGIN_INFO: u32 = 43;
pub const ST_IMAGE_MEMORY_BARRIER: u32 = 45;

pub const LAYOUT_UNDEFINED: u32 = 0;
pub const LAYOUT_GENERAL: u32 = 1;
pub const FORMAT_RGBA8: u32 = 37;
pub const FORMAT_BGRA8: u32 = 44;
pub const FORMAT_R32: u32 = 100;
pub const FORMAT_RG32: u32 = 103;
pub const FORMAT_RGB32: u32 = 106;
pub const FORMAT_RGBA32: u32 = 109;
pub const IMAGE_TRANSFER_SRC: u32 = 0x1;
pub const IMAGE_TRANSFER_DST: u32 = 0x2;
pub const IMAGE_COLOR_ATTACHMENT: u32 = 0x10;

#[repr(C)]
pub struct ImageCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub image_type: u32,
    pub format: u32,
    pub extent: [u32; 3],
    pub mip_levels: u32,
    pub array_layers: u32,
    pub samples: u32,
    pub tiling: u32,
    pub usage: u32,
    pub sharing_mode: u32,
    pub queue_family_index_count: u32,
    pub p_queue_family_indices: *const u32,
    pub initial_layout: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SubresourceRange {
    pub aspect_mask: u32,
    pub base_mip_level: u32,
    pub level_count: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
}

/// The whole of a one-level, one-layer color image.
pub const COLOR_RANGE: SubresourceRange =
    SubresourceRange { aspect_mask: 1, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };

#[repr(C)]
pub struct ImageViewCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub image: Nd,
    pub view_type: u32,
    pub format: u32,
    pub components: [u32; 4],
    pub range: SubresourceRange,
}

#[repr(C)]
pub struct AttachmentDescription {
    pub flags: u32,
    pub format: u32,
    pub samples: u32,
    pub load_op: u32,
    pub store_op: u32,
    pub stencil_load_op: u32,
    pub stencil_store_op: u32,
    pub initial_layout: u32,
    pub final_layout: u32,
}

#[repr(C)]
pub struct AttachmentReference {
    pub attachment: u32,
    pub layout: u32,
}

#[repr(C)]
pub struct SubpassDescription {
    pub flags: u32,
    pub bind_point: u32,
    pub input_count: u32,
    pub p_input: *const AttachmentReference,
    pub color_count: u32,
    pub p_color: *const AttachmentReference,
    pub p_resolve: *const AttachmentReference,
    pub p_depth: *const AttachmentReference,
    pub preserve_count: u32,
    pub p_preserve: *const u32,
}

#[repr(C)]
pub struct RenderPassCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub attachment_count: u32,
    pub p_attachments: *const AttachmentDescription,
    pub subpass_count: u32,
    pub p_subpasses: *const SubpassDescription,
    pub dependency_count: u32,
    pub p_dependencies: *const c_void,
}

#[repr(C)]
pub struct FramebufferCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub render_pass: Nd,
    pub attachment_count: u32,
    pub p_attachments: *const Nd,
    pub width: u32,
    pub height: u32,
    pub layers: u32,
}

#[repr(C)]
pub struct VertexBinding {
    pub binding: u32,
    pub stride: u32,
    pub input_rate: u32,
}

#[repr(C)]
pub struct VertexAttributeDescription {
    pub location: u32,
    pub binding: u32,
    pub format: u32,
    pub offset: u32,
}

#[repr(C)]
pub struct VertexInputState {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub binding_count: u32,
    pub p_bindings: *const VertexBinding,
    pub attribute_count: u32,
    pub p_attributes: *const VertexAttributeDescription,
}

#[repr(C)]
pub struct InputAssemblyState {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub topology: u32,
    pub primitive_restart: u32,
}

#[repr(C)]
pub struct ViewportState {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub viewport_count: u32,
    pub p_viewports: *const c_void,
    pub scissor_count: u32,
    pub p_scissors: *const c_void,
}

#[repr(C)]
pub struct RasterizationState {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub depth_clamp: u32,
    pub discard: u32,
    pub polygon_mode: u32,
    pub cull_mode: u32,
    pub front_face: u32,
    pub depth_bias: u32,
    pub depth_bias_constant: f32,
    pub depth_bias_clamp: f32,
    pub depth_bias_slope: f32,
    pub line_width: f32,
}

#[repr(C)]
pub struct MultisampleState {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub samples: u32,
    pub sample_shading: u32,
    pub min_sample_shading: f32,
    pub p_sample_mask: *const u32,
    pub alpha_to_coverage: u32,
    pub alpha_to_one: u32,
}

#[repr(C)]
pub struct BlendAttachment {
    pub enable: u32,
    pub src_color: u32,
    pub dst_color: u32,
    pub color_op: u32,
    pub src_alpha: u32,
    pub dst_alpha: u32,
    pub alpha_op: u32,
    pub write_mask: u32,
}

#[repr(C)]
pub struct ColorBlendState {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub logic_op_enable: u32,
    pub logic_op: u32,
    pub attachment_count: u32,
    pub p_attachments: *const BlendAttachment,
    pub blend_constants: [f32; 4],
}

#[repr(C)]
pub struct DynamicState {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub count: u32,
    pub p_states: *const u32,
}

#[repr(C)]
pub struct GraphicsPipelineCreateInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub flags: u32,
    pub stage_count: u32,
    pub p_stages: *const crate::vk::PipelineShaderStageCreateInfo,
    pub p_vertex_input: *const VertexInputState,
    pub p_input_assembly: *const InputAssemblyState,
    pub p_tessellation: *const c_void,
    pub p_viewport: *const ViewportState,
    pub p_rasterization: *const RasterizationState,
    pub p_multisample: *const MultisampleState,
    pub p_depth_stencil: *const c_void,
    pub p_color_blend: *const ColorBlendState,
    pub p_dynamic: *const DynamicState,
    pub layout: Nd,
    pub render_pass: Nd,
    pub subpass: u32,
    pub base_pipeline_handle: Nd,
    pub base_pipeline_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Rect {
    pub offset: [i32; 2],
    pub extent: [u32; 2],
}

#[repr(C)]
pub struct RenderPassBeginInfo {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub render_pass: Nd,
    pub framebuffer: Nd,
    pub render_area: Rect,
    pub clear_value_count: u32,
    pub p_clear_values: *const [f32; 4],
}

#[repr(C)]
pub struct ImageMemoryBarrier {
    pub s_type: u32,
    pub p_next: *const c_void,
    pub src_access_mask: u32,
    pub dst_access_mask: u32,
    pub old_layout: u32,
    pub new_layout: u32,
    pub src_queue_family: u32,
    pub dst_queue_family: u32,
    pub image: Nd,
    pub range: SubresourceRange,
}

#[repr(C)]
pub struct BufferImageCopy {
    pub buffer_offset: u64,
    pub buffer_row_length: u32,
    pub buffer_image_height: u32,
    pub aspect_mask: u32,
    pub mip_level: u32,
    pub base_array_layer: u32,
    pub layer_count: u32,
    pub image_offset: [i32; 3],
    pub image_extent: [u32; 3],
}
