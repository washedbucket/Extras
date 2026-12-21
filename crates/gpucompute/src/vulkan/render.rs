//! Offscreen rendering: color textures, graphics pipelines, render passes and texture readback.

use std::any::Any;
use std::ptr::{null, null_mut};
use std::sync::Arc;

use super::{BindGroup, Buf, Dev, Layout, Pipeline, lock};
use crate::hal::*;
use crate::mem::Alloc;
use crate::types::*;
use crate::vk::{self, Handle, Nd};

/// Optimal-tiling images and buffers must not share a granularity page inside one memory block.
const IMAGE_ALIGN: u64 = 1 << 16;

struct Texture {
    dev: Arc<Dev>,
    image: Nd,
    alloc: Alloc,
    view: Nd,
    /// One render pass keeps the old contents, one clears them.
    load: Nd,
    clear: Nd,
    framebuffer: Nd,
    width: u32,
    height: u32,
}

impl Drop for Texture {
    fn drop(&mut self) {
        let f = &self.dev.vk.fns;
        unsafe {
            (f.destroy_framebuffer)(self.dev.dev, self.framebuffer, null());
            (f.destroy_render_pass)(self.dev.dev, self.load, null());
            (f.destroy_render_pass)(self.dev.dev, self.clear, null());
            (f.destroy_image_view)(self.dev.dev, self.view, null());
            (f.destroy_image)(self.dev.dev, self.image, null());
        }
        lock(&self.dev.alloc).free(self.alloc);
    }
}

impl HalTexture for Texture {
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn format_of(format: TextureFormat) -> u32 {
    match format {
        TextureFormat::Rgba8Unorm => vk::FORMAT_RGBA8,
        TextureFormat::Bgra8Unorm => vk::FORMAT_BGRA8,
    }
}

impl Dev {
    fn render_pass(&self, format: u32, load_op: u32) -> Result<Nd, Error> {
        let attachment = vk::AttachmentDescription {
            flags: 0,
            format,
            samples: 1,
            load_op,
            store_op: 0,
            stencil_load_op: 2,
            stencil_store_op: 1,
            initial_layout: vk::LAYOUT_GENERAL,
            final_layout: vk::LAYOUT_GENERAL,
        };
        let reference = vk::AttachmentReference { attachment: 0, layout: vk::LAYOUT_GENERAL };
        let subpass = vk::SubpassDescription {
            flags: 0,
            bind_point: 0,
            input_count: 0,
            p_input: null(),
            color_count: 1,
            p_color: &reference,
            p_resolve: null(),
            p_depth: null(),
            preserve_count: 0,
            p_preserve: null(),
        };
        let info = vk::RenderPassCreateInfo {
            s_type: vk::ST_RENDER_PASS_CREATE_INFO,
            p_next: null(),
            flags: 0,
            attachment_count: 1,
            p_attachments: &attachment,
            subpass_count: 1,
            p_subpasses: &subpass,
            dependency_count: 0,
            p_dependencies: null(),
        };
        let mut pass = 0;
        let r = unsafe { (self.vk.fns.create_render_pass)(self.dev, &info, null(), &mut pass) };
        if r != vk::SUCCESS {
            return Err(self.check("vkCreateRenderPass", r));
        }
        Ok(pass)
    }

    pub(super) fn create_texture(
        &self,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> Result<Box<dyn HalTexture>, Error> {
        let f = &self.vk.fns;
        let format = format_of(format);
        let info = vk::ImageCreateInfo {
            s_type: vk::ST_IMAGE_CREATE_INFO,
            p_next: null(),
            flags: 0,
            image_type: 1,
            format,
            extent: [width, height, 1],
            mip_levels: 1,
            array_layers: 1,
            samples: 1,
            tiling: 0,
            usage: vk::IMAGE_TRANSFER_SRC | vk::IMAGE_TRANSFER_DST | vk::IMAGE_COLOR_ATTACHMENT,
            sharing_mode: 0,
            queue_family_index_count: 0,
            p_queue_family_indices: null(),
            initial_layout: vk::LAYOUT_UNDEFINED,
        };
        let mut image = 0;
        let r = unsafe { (f.create_image)(self.dev, &info, null(), &mut image) };
        if r != vk::SUCCESS {
            return Err(self.check("vkCreateImage", r));
        }
        let mut req = vk::MemoryRequirements::default();
        unsafe { (f.get_image_memory_requirements)(self.dev, image, &mut req) };
        let fail = |what: &str, r: i32| {
            unsafe { (f.destroy_image)(self.dev, image, null()) };
            self.check(what, r)
        };
        let Some(ty) = self.memory_type(req.memory_type_bits, false, false) else {
            return Err(fail("finding image memory", -2));
        };
        let size = req.size.div_ceil(IMAGE_ALIGN) * IMAGE_ALIGN;
        let alloc = match lock(&self.alloc).alloc(ty, size, req.alignment.max(IMAGE_ALIGN)) {
            Ok(a) => a,
            Err(code) => return Err(fail("vkAllocateMemory", code)),
        };
        let r = unsafe { (f.bind_image_memory)(self.dev, image, alloc.memory, alloc.offset) };
        if r != vk::SUCCESS {
            lock(&self.alloc).free(alloc);
            return Err(fail("vkBindImageMemory", r));
        }
        // From here on `Drop` releases everything; zero handles are ignored by the destroy calls.
        let mut texture =
            Texture { dev: self.arc(), image, alloc, view: 0, load: 0, clear: 0, framebuffer: 0, width, height };
        let view_info = vk::ImageViewCreateInfo {
            s_type: vk::ST_IMAGE_VIEW_CREATE_INFO,
            p_next: null(),
            flags: 0,
            image,
            view_type: 1,
            format,
            components: [0; 4],
            range: vk::COLOR_RANGE,
        };
        let r = unsafe { (f.create_image_view)(self.dev, &view_info, null(), &mut texture.view) };
        if r != vk::SUCCESS {
            return Err(self.check("vkCreateImageView", r));
        }
        texture.load = self.render_pass(format, 0)?;
        texture.clear = self.render_pass(format, 1)?;
        let framebuffer_info = vk::FramebufferCreateInfo {
            s_type: vk::ST_FRAMEBUFFER_CREATE_INFO,
            p_next: null(),
            flags: 0,
            render_pass: texture.load,
            attachment_count: 1,
            p_attachments: &texture.view,
            width,
            height,
            layers: 1,
        };
        let r = unsafe { (f.create_framebuffer)(self.dev, &framebuffer_info, null(), &mut texture.framebuffer) };
        if r != vk::SUCCESS {
            return Err(self.check("vkCreateFramebuffer", r));
        }
        Ok(Box::new(texture))
    }

    pub(super) fn create_render_pipeline(
        &self,
        info: &RenderInfo<'_>,
        layouts: &[&dyn HalLayout],
    ) -> Result<Box<dyn HalPipeline>, Error> {
        let f = &self.vk.fns;
        let raws: Vec<Nd> = layouts.iter().map(|l| down::<Layout>(l.as_any()).raw).collect();
        let layout_info = vk::PipelineLayoutCreateInfo {
            s_type: vk::ST_PIPELINE_LAYOUT_CREATE_INFO,
            p_next: null(),
            flags: 0,
            set_layout_count: raws.len() as u32,
            p_set_layouts: raws.as_ptr(),
            push_constant_range_count: 0,
            p_push_constant_ranges: null(),
        };
        let mut layout = 0;
        let r = unsafe { (f.create_pipeline_layout)(self.dev, &layout_info, null(), &mut layout) };
        if r != vk::SUCCESS {
            return Err(self.check("vkCreatePipelineLayout", r));
        }
        let mut modules = [0; 2];
        let mut failure = None;
        for (i, words) in [&info.vertex.words, &info.fragment.words].into_iter().enumerate() {
            let module_info = vk::ShaderModuleCreateInfo {
                s_type: vk::ST_SHADER_MODULE_CREATE_INFO,
                p_next: null(),
                flags: 0,
                code_size: words.len() * 4,
                p_code: words.as_ptr(),
            };
            let r = unsafe { (f.create_shader_module)(self.dev, &module_info, null(), &mut modules[i]) };
            if r != vk::SUCCESS {
                failure = Some(self.check("vkCreateShaderModule", r));
            }
        }
        let stages = [vk::STAGE_VERTEX, vk::STAGE_FRAGMENT].map(|stage| vk::PipelineShaderStageCreateInfo {
            s_type: vk::ST_PIPELINE_SHADER_STAGE_CREATE_INFO,
            p_next: null(),
            flags: 0,
            stage,
            module: modules[usize::from(stage == vk::STAGE_FRAGMENT)],
            p_name: c"main".as_ptr(),
            p_specialization_info: null(),
        });
        let bindings: Vec<vk::VertexBinding> = info
            .buffers
            .iter()
            .enumerate()
            .map(|(i, b)| vk::VertexBinding { binding: i as u32, stride: b.stride, input_rate: u32::from(b.instance) })
            .collect();
        let attributes: Vec<vk::VertexAttributeDescription> = info
            .buffers
            .iter()
            .enumerate()
            .flat_map(|(i, b)| {
                b.attributes.iter().map(move |a| vk::VertexAttributeDescription {
                    location: a.shader_location,
                    binding: i as u32,
                    format: match a.format {
                        VertexFormat::Float32 => vk::FORMAT_R32,
                        VertexFormat::Float32x2 => vk::FORMAT_RG32,
                        VertexFormat::Float32x3 => vk::FORMAT_RGB32,
                        VertexFormat::Float32x4 => vk::FORMAT_RGBA32,
                    },
                    offset: a.offset as u32,
                })
            })
            .collect();
        let vertex_input = vk::VertexInputState {
            s_type: vk::ST_VERTEX_INPUT_STATE,
            p_next: null(),
            flags: 0,
            binding_count: bindings.len() as u32,
            p_bindings: bindings.as_ptr(),
            attribute_count: attributes.len() as u32,
            p_attributes: attributes.as_ptr(),
        };
        let assembly = vk::InputAssemblyState {
            s_type: vk::ST_INPUT_ASSEMBLY_STATE,
            p_next: null(),
            flags: 0,
            topology: match info.topology {
                PrimitiveTopology::PointList => 0,
                PrimitiveTopology::LineList => 1,
                PrimitiveTopology::LineStrip => 2,
                PrimitiveTopology::TriangleList => 3,
                PrimitiveTopology::TriangleStrip => 4,
            },
            primitive_restart: 0,
        };
        let viewport = vk::ViewportState {
            s_type: vk::ST_VIEWPORT_STATE,
            p_next: null(),
            flags: 0,
            viewport_count: 1,
            p_viewports: null(),
            scissor_count: 1,
            p_scissors: null(),
        };
        let raster = vk::RasterizationState {
            s_type: vk::ST_RASTERIZATION_STATE,
            p_next: null(),
            flags: 0,
            depth_clamp: 0,
            discard: 0,
            polygon_mode: 0,
            cull_mode: 0,
            front_face: 0,
            depth_bias: 0,
            depth_bias_constant: 0.0,
            depth_bias_clamp: 0.0,
            depth_bias_slope: 0.0,
            line_width: 1.0,
        };
        let multisample = vk::MultisampleState {
            s_type: vk::ST_MULTISAMPLE_STATE,
            p_next: null(),
            flags: 0,
            samples: 1,
            sample_shading: 0,
            min_sample_shading: 0.0,
            p_sample_mask: null(),
            alpha_to_coverage: 0,
            alpha_to_one: 0,
        };
        // Straight alpha "over": SRC_ALPHA, ONE_MINUS_SRC_ALPHA for color; ONE, ONE_MINUS_SRC_ALPHA for alpha.
        let blend = vk::BlendAttachment {
            enable: u32::from(info.blend),
            src_color: 6,
            dst_color: 7,
            color_op: 0,
            src_alpha: 1,
            dst_alpha: 7,
            alpha_op: 0,
            write_mask: 0xF,
        };
        let color_blend = vk::ColorBlendState {
            s_type: vk::ST_COLOR_BLEND_STATE,
            p_next: null(),
            flags: 0,
            logic_op_enable: 0,
            logic_op: 0,
            attachment_count: 1,
            p_attachments: &blend,
            blend_constants: [0.0; 4],
        };
        let states = [0u32, 1];
        let dynamic = vk::DynamicState {
            s_type: vk::ST_DYNAMIC_STATE,
            p_next: null(),
            flags: 0,
            count: 2,
            p_states: states.as_ptr(),
        };
        // Compatible with both of a texture's passes: load and store operations do not matter for compatibility.
        let pass = self.render_pass(format_of(info.format), 0);
        let mut pipeline = 0;
        if let (None, Ok(render_pass)) = (&failure, &pass) {
            let create = vk::GraphicsPipelineCreateInfo {
                s_type: vk::ST_GRAPHICS_PIPELINE_CREATE_INFO,
                p_next: null(),
                flags: 0,
                stage_count: 2,
                p_stages: stages.as_ptr(),
                p_vertex_input: &vertex_input,
                p_input_assembly: &assembly,
                p_tessellation: null(),
                p_viewport: &viewport,
                p_rasterization: &raster,
                p_multisample: &multisample,
                p_depth_stencil: null(),
                p_color_blend: &color_blend,
                p_dynamic: &dynamic,
                layout,
                render_pass: *render_pass,
                subpass: 0,
                base_pipeline_handle: 0,
                base_pipeline_index: -1,
            };
            let r = unsafe { (f.create_graphics_pipelines)(self.dev, 0, 1, &create, null(), &mut pipeline) };
            if r != vk::SUCCESS {
                failure = Some(self.check("vkCreateGraphicsPipelines", r));
            }
        }
        unsafe {
            for module in modules {
                (f.destroy_shader_module)(self.dev, module, null());
            }
        }
        match pass {
            Ok(render_pass) => unsafe { (f.destroy_render_pass)(self.dev, render_pass, null()) },
            Err(e) => failure = Some(e),
        }
        if let Some(e) = failure {
            unsafe { (f.destroy_pipeline_layout)(self.dev, layout, null()) };
            return Err(e);
        }
        Ok(Box::new(Pipeline { dev: self.arc(), pipeline, layout }))
    }

    /// # Safety
    /// `cmd` is recording.
    pub(super) unsafe fn init_texture(&self, cmd: Handle, texture: &dyn HalTexture) {
        let f = &self.vk.fns;
        let t = down::<Texture>(texture.as_any());
        let barrier = vk::ImageMemoryBarrier {
            s_type: vk::ST_IMAGE_MEMORY_BARRIER,
            p_next: null(),
            src_access_mask: 0,
            dst_access_mask: vk::ACCESS_MEMORY_WRITE,
            old_layout: vk::LAYOUT_UNDEFINED,
            new_layout: vk::LAYOUT_GENERAL,
            src_queue_family: u32::MAX,
            dst_queue_family: u32::MAX,
            image: t.image,
            range: vk::COLOR_RANGE,
        };
        let all = vk::PIPE_STAGE_ALL_COMMANDS;
        let zero = [0.0f32; 4];
        unsafe {
            (f.cmd_pipeline_barrier)(cmd, all, all, 0, 0, null(), 0, null(), 1, (&raw const barrier).cast());
            (f.cmd_clear_color_image)(cmd, t.image, vk::LAYOUT_GENERAL, &zero, 1, &vk::COLOR_RANGE);
        }
    }

    /// # Safety
    /// `cmd` is recording and every handle belongs to this device.
    pub(super) unsafe fn render(
        &self,
        cmd: Handle,
        texture: &dyn HalTexture,
        clear: Option<[f32; 4]>,
        draws: &[Draw<'_>],
    ) {
        let f = &self.vk.fns;
        let t = down::<Texture>(texture.as_any());
        let area = vk::Rect { offset: [0, 0], extent: [t.width, t.height] };
        let value = clear.unwrap_or_default();
        let begin = vk::RenderPassBeginInfo {
            s_type: vk::ST_RENDER_PASS_BEGIN_INFO,
            p_next: null(),
            render_pass: if clear.is_some() { t.clear } else { t.load },
            framebuffer: t.framebuffer,
            render_area: area,
            clear_value_count: 1,
            p_clear_values: &value,
        };
        // A negative height (core in Vulkan 1.1) gives WebGPU's y-up clip space.
        let (w, h) = (t.width as f32, t.height as f32);
        let viewport = [0.0, h, w, -h, 0.0, 1.0];
        unsafe {
            (f.cmd_begin_render_pass)(cmd, &begin, 0);
            (f.cmd_set_viewport)(cmd, 0, 1, &viewport);
            (f.cmd_set_scissor)(cmd, 0, 1, &area);
            for draw in draws {
                let p = down::<Pipeline>(draw.pipeline.as_any());
                (f.cmd_bind_pipeline)(cmd, 0, p.pipeline);
                for (i, set) in draw.sets.iter().enumerate() {
                    let s = down::<BindGroup>(set.as_any());
                    (f.cmd_bind_descriptor_sets)(cmd, 0, p.layout, i as u32, 1, &s.set, 0, null_mut());
                }
                for &(slot, buffer, offset) in &draw.vertex {
                    let raw = down::<Buf>(buffer.as_any()).buf;
                    (f.cmd_bind_vertex_buffers)(cmd, slot, 1, &raw, &offset);
                }
                match draw.index {
                    Some((buffer, offset, format)) => {
                        let kind = u32::from(format == IndexFormat::Uint32);
                        (f.cmd_bind_index_buffer)(cmd, down::<Buf>(buffer.as_any()).buf, offset, kind);
                        (f.cmd_draw_indexed)(
                            cmd,
                            draw.count,
                            draw.instances,
                            draw.first,
                            draw.base_vertex,
                            draw.first_instance,
                        );
                    }
                    None => (f.cmd_draw)(cmd, draw.count, draw.instances, draw.first, draw.first_instance),
                }
            }
            (f.cmd_end_render_pass)(cmd);
        }
    }

    /// # Safety
    /// `cmd` is recording and the copy was checked to fit the buffer.
    pub(super) unsafe fn copy_texture(
        &self,
        cmd: Handle,
        texture: &dyn HalTexture,
        buffer: &dyn HalBuffer,
        offset: u64,
        bytes_per_row: u32,
    ) {
        let t = down::<Texture>(texture.as_any());
        let region = vk::BufferImageCopy {
            buffer_offset: offset,
            buffer_row_length: bytes_per_row / 4,
            buffer_image_height: 0,
            aspect_mask: 1,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
            image_offset: [0; 3],
            image_extent: [t.width, t.height, 1],
        };
        let raw = down::<Buf>(buffer.as_any()).buf;
        unsafe { (self.vk.fns.cmd_copy_image_to_buffer)(cmd, t.image, vk::LAYOUT_GENERAL, raw, 1, &region) };
    }
}
