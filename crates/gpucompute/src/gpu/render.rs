//! The render half of the API: textures, render pipelines, render passes and texture readback.
//!
//! What is here follows wgpu's shape: one color attachment (`Rgba8Unorm` or `Bgra8Unorm`), vertex and index buffers,
//! buffer bindings in both stages, and alpha blending. Only the Vulkan backend draws.

use std::sync::Arc;

use super::{
    BindGroup, BindGroupInner, BindGroupLayout, Buffer, BufferInner, Cmd, CommandEncoder, Device, DeviceInner,
    LayoutInner, PipelineCompilationOptions, PipelineLayout, ShaderModule, make_set_layout,
};
use crate::hal::{HalLayout, HalPipeline, HalTexture, RenderInfo, VertexLayout};
use crate::types::*;
use crate::wgsl::{self, ir::Stage, spirv};

pub(super) struct TextureInner {
    pub(super) dev: Arc<DeviceInner>,
    pub(super) raw: Option<Box<dyn HalTexture>>,
    size: Extent3d,
    format: TextureFormat,
    usage: TextureUsages,
}

pub struct Texture {
    inner: Arc<TextureInner>,
}

pub struct TextureView {
    inner: Arc<TextureInner>,
}

impl Texture {
    pub fn create_view(&self, _desc: &TextureViewDescriptor<'_>) -> TextureView {
        TextureView { inner: self.inner.clone() }
    }
    pub fn size(&self) -> Extent3d {
        self.inner.size
    }
    pub fn format(&self) -> TextureFormat {
        self.inner.format
    }
    pub fn usage(&self) -> TextureUsages {
        self.inner.usage
    }
    pub fn destroy(&self) {}
}

pub(super) struct RenderInner {
    pub(super) raw: Option<Box<dyn HalPipeline>>,
    sets: Vec<Arc<LayoutInner>>,
    dev: Arc<DeviceInner>,
    format: TextureFormat,
    vertex_buffers: usize,
}

#[derive(Clone)]
pub struct RenderPipeline {
    inner: Arc<RenderInner>,
}

impl RenderPipeline {
    pub fn get_bind_group_layout(&self, index: u32) -> BindGroupLayout {
        let p = &self.inner;
        if let Some(l) = p.sets.get(index as usize) {
            return BindGroupLayout { inner: l.clone() };
        }
        match make_set_layout(&p.dev, Vec::new()) {
            Ok(l) => BindGroupLayout { inner: l },
            Err(e) => panic!("could not create an empty bind group layout: {e}"),
        }
    }
}

#[derive(Clone)]
pub struct VertexState<'a> {
    pub module: &'a ShaderModule,
    pub entry_point: Option<&'a str>,
    pub compilation_options: PipelineCompilationOptions<'a>,
    pub buffers: &'a [VertexBufferLayout<'a>],
}

#[derive(Clone)]
pub struct FragmentState<'a> {
    pub module: &'a ShaderModule,
    pub entry_point: Option<&'a str>,
    pub compilation_options: PipelineCompilationOptions<'a>,
    pub targets: &'a [Option<ColorTargetState>],
}

pub struct RenderPipelineDescriptor<'a> {
    pub label: Label<'a>,
    pub layout: Option<&'a PipelineLayout>,
    pub vertex: VertexState<'a>,
    pub primitive: PrimitiveState,
    pub fragment: Option<FragmentState<'a>>,
}

pub struct RenderPassColorAttachment<'a> {
    pub view: &'a TextureView,
    pub ops: Operations<Color>,
}

pub struct RenderPassDescriptor<'a> {
    pub label: Label<'a>,
    pub color_attachments: &'a [Option<RenderPassColorAttachment<'a>>],
}

pub struct TexelCopyTextureInfo<'a> {
    pub texture: &'a Texture,
    pub mip_level: u32,
}

pub struct TexelCopyBufferInfo<'a> {
    pub buffer: &'a Buffer,
    pub layout: TexelCopyBufferLayout,
}

/// One recorded draw call.
pub(super) struct DrawCmd {
    pub(super) pipeline: Arc<RenderInner>,
    pub(super) sets: Vec<Arc<BindGroupInner>>,
    pub(super) vertex: Vec<(u32, Arc<BufferInner>, u64)>,
    pub(super) index: Option<(Arc<BufferInner>, u64, IndexFormat)>,
    pub(super) count: u32,
    pub(super) instances: u32,
    pub(super) first: u32,
    pub(super) base_vertex: i32,
    pub(super) first_instance: u32,
}

fn shader_entry<'a>(
    module: &'a ShaderModule,
    name: Option<&str>,
    stage: Stage,
) -> Result<(&'a wgsl::ir::Module, spirv::Output), Error> {
    let module =
        module.inner.module.as_ref().map_err(|e| Error::validation(format!("the shader module is invalid: {e}")))?;
    let matches = |i: usize| module.functions[i].entry.as_ref().is_some_and(|e| e.stage == stage);
    let entry = match name {
        Some(name) => module.entry_point(name).filter(|&i| matches(i)),
        None => {
            let mut all = (0..module.functions.len()).filter(|&i| matches(i));
            all.next().filter(|_| all.next().is_none())
        }
    };
    let entry = entry.ok_or_else(|| Error::validation(format!("there is no single {stage:?} entry point to use")))?;
    let out = spirv::emit(module, entry).map_err(|e| Error::validation(format!("shader error: {e}")))?;
    Ok((module, out))
}

fn build_render_pipeline(d: &Arc<DeviceInner>, desc: &RenderPipelineDescriptor<'_>) -> Result<RenderInner, Error> {
    if desc.layout.is_some() {
        return Err(Error::validation("explicit pipeline layouts are not supported by this backend; use layout: None"));
    }
    let Some(fragment) = &desc.fragment else {
        return Err(Error::validation("a render pipeline needs a fragment stage"));
    };
    let [Some(target)] = fragment.targets else {
        return Err(Error::validation("exactly one color target is supported"));
    };
    let (_, vertex) = shader_entry(desc.vertex.module, desc.vertex.entry_point, Stage::Vertex)?;
    let (_, pixel) = shader_entry(fragment.module, fragment.entry_point, Stage::Fragment)?;
    let all: Vec<_> = vertex.bindings.iter().chain(&pixel.bindings).collect();
    let groups = all.iter().map(|b| b.group + 1).max().unwrap_or(0);
    if groups > d.limits.max_bind_groups {
        return Err(Error::validation("the shaders use more bind groups than the device allows"));
    }
    let mut sets = Vec::new();
    for g in 0..groups {
        let mut entries: Vec<(u32, spirv::BindingKind, u64)> = Vec::new();
        for b in all.iter().filter(|b| b.group == g) {
            match entries.iter_mut().find(|e| e.0 == b.binding) {
                Some(e) if e.1 != b.kind => {
                    return Err(Error::validation("the two stages disagree about a binding"));
                }
                Some(e) => e.2 = e.2.max(b.min_size),
                None => entries.push((b.binding, b.kind, b.min_size)),
            }
        }
        entries.sort_by_key(|e| e.0);
        sets.push(make_set_layout(d, entries)?);
    }
    let buffers: Vec<VertexLayout<'_>> = desc
        .vertex
        .buffers
        .iter()
        .map(|b| VertexLayout {
            stride: b.array_stride as u32,
            instance: b.step_mode == VertexStepMode::Instance,
            attributes: b.attributes,
        })
        .collect();
    let layouts: Vec<&dyn HalLayout> = sets.iter().map(|s| &*s.raw).collect();
    let raw = d.hal.new_render_pipeline(
        &RenderInfo {
            vertex: &vertex,
            fragment: &pixel,
            buffers: &buffers,
            format: target.format,
            topology: desc.primitive.topology,
            blend: target.blend.is_some(),
        },
        &layouts,
    )?;
    Ok(RenderInner { raw: Some(raw), sets, dev: d.clone(), format: target.format, vertex_buffers: buffers.len() })
}

impl Device {
    pub fn create_texture(&self, desc: &TextureDescriptor<'_>) -> Texture {
        let d = self.d();
        let size = desc.size;
        let raw = if size.width == 0 || size.height == 0 || size.depth_or_array_layers != 1 {
            Err(Error::validation("only non-empty 2D textures with one layer are supported"))
        } else {
            d.hal.new_texture(size.width, size.height, desc.format)
        };
        let raw = raw.map_err(|e| d.report(e)).ok();
        let inner = Arc::new(TextureInner { dev: d.clone(), raw, size, format: desc.format, usage: desc.usage });
        if inner.raw.is_some() {
            // Zeroed before first use, as WebGPU promises.
            super::lock(&d.sub).textures.push(inner.clone());
        }
        Texture { inner }
    }

    pub fn create_render_pipeline(&self, desc: &RenderPipelineDescriptor<'_>) -> RenderPipeline {
        let d = self.d();
        let inner = build_render_pipeline(d, desc).unwrap_or_else(|e| {
            d.report(e);
            RenderInner {
                raw: None,
                sets: Vec::new(),
                dev: d.clone(),
                format: TextureFormat::Rgba8Unorm,
                vertex_buffers: 0,
            }
        });
        RenderPipeline { inner: Arc::new(inner) }
    }
}

impl CommandEncoder {
    pub fn begin_render_pass<'a>(&'a mut self, desc: &RenderPassDescriptor<'_>) -> RenderPass<'a> {
        let attachment = match desc.color_attachments {
            [Some(a)] => Some(a),
            _ => None,
        };
        let target = attachment.map(|a| a.view.inner.clone());
        let clear = attachment.and_then(|a| match a.ops.load {
            LoadOp::Clear(c) => Some([c.r as f32, c.g as f32, c.b as f32, c.a as f32]),
            LoadOp::Load => None,
        });
        match &target {
            None => self.fail("begin_render_pass: exactly one color attachment is supported"),
            Some(t) if t.raw.is_none() || !t.usage.contains(TextureUsages::RENDER_ATTACHMENT) => {
                self.fail("begin_render_pass: the texture is invalid or lacks RENDER_ATTACHMENT");
            }
            Some(t) if !Arc::ptr_eq(&t.dev, &self.dev) => {
                self.fail("begin_render_pass: the texture belongs to another device");
            }
            Some(_) => {}
        }
        RenderPass {
            enc: self,
            target,
            clear,
            draws: Vec::new(),
            pipeline: None,
            sets: Vec::new(),
            vertex: Vec::new(),
            index: None,
        }
    }

    /// Copies a whole texture into a buffer, rows `bytes_per_row` apart.
    pub fn copy_texture_to_buffer(
        &mut self,
        source: TexelCopyTextureInfo<'_>,
        destination: TexelCopyBufferInfo<'_>,
        size: Extent3d,
    ) {
        let (t, b) = (&source.texture.inner, &destination.buffer.inner);
        let layout = destination.layout;
        let row = u64::from(size.width) * 4;
        let stride = layout.bytes_per_row.map_or(row, u64::from);
        let end = layout.offset + stride * u64::from(size.height.saturating_sub(1)) + row;
        let bad = if t.raw.is_none() || !t.usage.contains(TextureUsages::COPY_SRC) {
            Some("the texture is invalid or lacks COPY_SRC")
        } else if !b.usage.contains(BufferUsages::COPY_DST) {
            Some("the buffer needs COPY_DST")
        } else if size != t.size || source.mip_level != 0 {
            Some("only whole textures can be copied")
        } else if stride % 256 != 0 && size.height > 1 {
            Some("bytes_per_row must be a multiple of 256")
        } else if layout.offset % 4 != 0 || end > b.size {
            Some("the copy does not fit the buffer")
        } else {
            None
        };
        if let Some(m) = bad {
            return self.fail(format!("copy_texture_to_buffer: {m}"));
        }
        self.cmds.push(Cmd::CopyTexture {
            texture: t.clone(),
            buffer: b.clone(),
            offset: layout.offset,
            bytes_per_row: stride as u32,
        });
    }
}

pub struct RenderPass<'a> {
    enc: &'a mut CommandEncoder,
    target: Option<Arc<TextureInner>>,
    clear: Option<[f32; 4]>,
    draws: Vec<DrawCmd>,
    pipeline: Option<Arc<RenderInner>>,
    sets: Vec<Option<Arc<BindGroupInner>>>,
    vertex: Vec<Option<(Arc<BufferInner>, u64)>>,
    index: Option<(Arc<BufferInner>, u64, IndexFormat)>,
}

impl RenderPass<'_> {
    pub fn set_pipeline(&mut self, pipeline: &RenderPipeline) {
        let p = &pipeline.inner;
        if p.raw.is_none() || self.target.as_ref().is_some_and(|t| t.format != p.format) {
            return self.enc.fail("set_pipeline: the pipeline is invalid or draws another format");
        }
        self.pipeline = Some(p.clone());
    }

    pub fn set_bind_group(&mut self, index: u32, group: &BindGroup, offsets: &[u32]) {
        let i = index as usize;
        if !offsets.is_empty() || group.inner.raw.is_none() || i >= self.enc.dev.limits.max_bind_groups as usize {
            return self.enc.fail("set_bind_group: invalid group, index or dynamic offsets");
        }
        if self.sets.len() <= i {
            self.sets.resize(i + 1, None);
        }
        self.sets[i] = Some(group.inner.clone());
    }

    pub fn set_vertex_buffer(&mut self, slot: u32, buffer: &Buffer, offset: u64) {
        let b = &buffer.inner;
        if b.raw.is_none() || !b.usage.contains(BufferUsages::VERTEX) || offset > b.size || slot >= 16 {
            return self.enc.fail("set_vertex_buffer: needs a VERTEX buffer, an offset inside it and a slot below 16");
        }
        let slot = slot as usize;
        if self.vertex.len() <= slot {
            self.vertex.resize(slot + 1, None);
        }
        self.vertex[slot] = Some((b.clone(), offset));
    }

    pub fn set_index_buffer(&mut self, buffer: &Buffer, offset: u64, format: IndexFormat) {
        let b = &buffer.inner;
        if b.raw.is_none() || !b.usage.contains(BufferUsages::INDEX) || offset > b.size || offset % 4 != 0 {
            return self.enc.fail("set_index_buffer: needs an INDEX buffer and an aligned offset inside it");
        }
        self.index = Some((b.clone(), offset, format));
    }

    pub fn draw(&mut self, vertices: std::ops::Range<u32>, instances: std::ops::Range<u32>) {
        self.record(vertices, instances, None);
    }

    pub fn draw_indexed(&mut self, indices: std::ops::Range<u32>, base_vertex: i32, instances: std::ops::Range<u32>) {
        self.record(indices, instances, Some(base_vertex));
    }

    fn record(&mut self, range: std::ops::Range<u32>, instances: std::ops::Range<u32>, indexed: Option<i32>) {
        let Some(pipeline) = self.pipeline.clone() else {
            return self.enc.fail("draw: no pipeline is set");
        };
        let mut sets = Vec::new();
        for (i, layout) in pipeline.sets.iter().enumerate() {
            match self.sets.get(i).and_then(Option::as_ref) {
                Some(g) if g.layout.as_ref().is_some_and(|l| l.entries == layout.entries) => sets.push(g.clone()),
                _ => return self.enc.fail(format!("draw: bind group {i} is not set")),
            }
        }
        let mut vertex = Vec::new();
        for slot in 0..pipeline.vertex_buffers {
            let Some(Some((buffer, offset))) = self.vertex.get(slot) else {
                return self.enc.fail(format!("draw: vertex buffer {slot} is not set"));
            };
            vertex.push((slot as u32, buffer.clone(), *offset));
        }
        let index = match indexed {
            None => None,
            Some(_) => {
                let Some(index) = self.index.clone() else {
                    return self.enc.fail("draw_indexed: no index buffer is set");
                };
                let width = if index.2 == IndexFormat::Uint32 { 4 } else { 2 };
                if index.1 + u64::from(range.end) * width > index.0.size {
                    return self.enc.fail("draw_indexed: the indices go past the end of the buffer");
                }
                Some(index)
            }
        };
        if range.is_empty() || instances.is_empty() {
            return;
        }
        self.draws.push(DrawCmd {
            pipeline,
            sets,
            vertex,
            index,
            count: range.end - range.start,
            instances: instances.end - instances.start,
            first: range.start,
            base_vertex: indexed.unwrap_or(0),
            first_instance: instances.start,
        });
    }
}

impl Drop for RenderPass<'_> {
    fn drop(&mut self) {
        if let Some(texture) = self.target.take() {
            let draws = std::mem::take(&mut self.draws);
            self.enc.cmds.push(Cmd::Render { texture, clear: self.clear, draws });
        }
    }
}
