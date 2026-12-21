//! The line between the wgpu-shaped API (`gpu.rs`: validation, error scopes, mapping, submission order) and a graphics
//! API. A backend (Vulkan, Metal, Direct3D 12, Direct3D 11) implements `Hal`; everything above it is shared.
//!
//! The contract is small on purpose: buffers, bind groups, compute pipelines and one `submit` that runs a list of
//! operations in order, where every operation sees the writes of the one before it.

use std::any::Any;

use crate::types::*;
use crate::wgsl::{self, ir::Module, spirv::BindingKind};

/// One binding of a bind group layout: (binding number, kind, smallest buffer the shader accepts).
pub type LayoutEntry = (u32, BindingKind, u64);

/// A device buffer. Dropping it frees the memory (the buffer keeps its device alive).
pub trait HalBuffer: Send + Sync + Any {
    /// True when the CPU can map this buffer (`MAP_READ` / `MAP_WRITE` buffers and staging buffers).
    fn host(&self) -> bool;
    /// Makes the memory visible to the CPU and returns its address. Only called on buffers where `host` is true and
    /// only when no submitted work still uses the buffer.
    fn map(&self) -> *mut u8;
    fn unmap(&self);
    /// True when a fresh buffer already reads as zero, so no clearing is needed.
    fn zeroed(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn Any;
}

pub trait HalLayout: Send + Sync + Any {
    fn as_any(&self) -> &dyn Any;
}
pub trait HalPipeline: Send + Sync + Any {
    fn as_any(&self) -> &dyn Any;
}
pub trait HalBindGroup: Send + Sync + Any {
    fn as_any(&self) -> &dyn Any;
}

pub enum Wait {
    Done,
    Timeout,
    /// The device is gone; the work will never finish.
    Lost,
}

/// Signals when a submission has finished. Dropping it after that returns the submission's resources.
pub trait HalFence: Send + Sync {
    fn done(&self) -> bool;
    fn wait(&self, timeout_ns: u64) -> Wait;
}

pub struct BindEntry<'a> {
    pub binding: u32,
    pub kind: BindingKind,
    pub buffer: &'a dyn HalBuffer,
    pub offset: u64,
    pub size: u64,
}

pub enum Op<'a> {
    /// Sets a range to zero.
    Clear {
        buffer: &'a dyn HalBuffer,
        offset: u64,
        size: u64,
    },
    Copy {
        src: &'a dyn HalBuffer,
        dst: &'a dyn HalBuffer,
        src_offset: u64,
        dst_offset: u64,
        size: u64,
    },
    Dispatch {
        pipeline: &'a dyn HalPipeline,
        sets: &'a [&'a dyn HalBindGroup],
        groups: [u32; 3],
    },
    /// Zeroes a new texture and puts it in the layout every other operation expects.
    InitTexture {
        texture: &'a dyn HalTexture,
    },
    Render {
        texture: &'a dyn HalTexture,
        clear: Option<[f32; 4]>,
        draws: &'a [Draw<'a>],
    },
    CopyTexture {
        texture: &'a dyn HalTexture,
        buffer: &'a dyn HalBuffer,
        offset: u64,
        bytes_per_row: u32,
    },
}

pub trait HalTexture: Send + Sync {
    fn as_any(&self) -> &dyn Any;
}

pub struct Draw<'a> {
    pub pipeline: &'a dyn HalPipeline,
    pub sets: Vec<&'a dyn HalBindGroup>,
    /// (slot, buffer, offset)
    pub vertex: Vec<(u32, &'a dyn HalBuffer, u64)>,
    pub index: Option<(&'a dyn HalBuffer, u64, IndexFormat)>,
    pub count: u32,
    pub instances: u32,
    pub first: u32,
    pub base_vertex: i32,
    pub first_instance: u32,
}

pub struct VertexLayout<'a> {
    pub stride: u32,
    pub instance: bool,
    pub attributes: &'a [VertexAttribute],
}

pub struct RenderInfo<'a> {
    pub vertex: &'a wgsl::spirv::Output,
    pub fragment: &'a wgsl::spirv::Output,
    pub buffers: &'a [VertexLayout<'a>],
    pub format: TextureFormat,
    pub topology: PrimitiveTopology,
    pub blend: bool,
}

/// What a backend gets to build a compute pipeline from.
// the Vulkan backend only needs the SPIR-V
#[allow(dead_code)]
pub struct ShaderInfo<'a> {
    pub module: &'a Module,
    pub entry: usize,
    /// The SPIR-V form, already built (it is also how the bindings were found).
    pub spirv: &'a wgsl::spirv::Output,
}

pub trait Hal: Send + Sync {
    fn new_texture(&self, _width: u32, _height: u32, _format: TextureFormat) -> Result<Box<dyn HalTexture>, Error> {
        Err(Error::validation("rendering needs the Vulkan backend"))
    }
    fn new_render_pipeline(
        &self,
        _info: &RenderInfo<'_>,
        _layouts: &[&dyn HalLayout],
    ) -> Result<Box<dyn HalPipeline>, Error> {
        Err(Error::validation("rendering needs the Vulkan backend"))
    }
    fn new_buffer(&self, size: u64, host: bool, read_back: bool) -> Result<Box<dyn HalBuffer>, Error>;
    fn new_layout(&self, entries: &[LayoutEntry]) -> Result<Box<dyn HalLayout>, Error>;
    fn new_pipeline(&self, shader: &ShaderInfo<'_>, layouts: &[&dyn HalLayout]) -> Result<Box<dyn HalPipeline>, Error>;
    fn new_bind_group(&self, layout: &dyn HalLayout, entries: &[BindEntry<'_>])
    -> Result<Box<dyn HalBindGroup>, Error>;
    /// Starts the operations on the GPU. Each one must see the memory effects of the one before it.
    fn submit(&self, ops: &[Op<'_>]) -> Result<Box<dyn HalFence>, Error>;
    /// Blocks until the GPU has nothing left to do.
    fn wait_idle(&self);
}

/// Helper for the downcasts every backend does on its own handle types.
pub fn down<T: 'static>(a: &dyn Any) -> &T {
    a.downcast_ref::<T>().expect("a handle from another backend was passed in")
}

/// An adapter a backend found. `open` creates the device when somebody asks for one.
pub struct Seed {
    pub info: AdapterInfo,
    pub limits: Limits,
    pub open: Box<dyn Fn() -> Result<std::sync::Arc<dyn Hal>, String> + Send + Sync>,
}
