//! The plain data types of the API: flag sets, limits, descriptors and error enums, with the names and field names
//! of wgpu 30 so code written against that crate compiles unchanged.

use std::fmt;
use std::ops::{BitAnd, BitOr, BitOrAssign, Sub};
use std::time::Duration;

// A bit-flag set with `contains`, `|`, `&` and `-`, standing in for the `bitflags` crate.
macro_rules! flags {
    ($(#[$m:meta])* pub struct $name:ident: $t:ty { $(const $f:ident = $v:expr;)* }) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
        pub struct $name($t);
        impl $name {
            $(pub const $f: $name = $name($v);)*
            pub const fn empty() -> Self { $name(0) }
            pub const fn all() -> Self { $name(0 $(| $v)*) }
            pub const fn bits(&self) -> $t { self.0 }
            pub const fn from_bits_retain(bits: $t) -> Self { $name(bits) }
            pub const fn is_empty(&self) -> bool { self.0 == 0 }
            pub const fn contains(&self, other: Self) -> bool { self.0 & other.0 == other.0 }
            pub const fn intersects(&self, other: Self) -> bool { self.0 & other.0 != 0 }
        }
        impl BitOr for $name { type Output = Self; fn bitor(self, o: Self) -> Self { $name(self.0 | o.0) } }
        impl BitOrAssign for $name { fn bitor_assign(&mut self, o: Self) { self.0 |= o.0 } }
        impl BitAnd for $name { type Output = Self; fn bitand(self, o: Self) -> Self { $name(self.0 & o.0) } }
        impl Sub for $name { type Output = Self; fn sub(self, o: Self) -> Self { $name(self.0 & !o.0) } }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                #[allow(unused_mut)]
                let mut first = true;
                write!(f, "{}(", stringify!($name))?;
                $(if self.contains($name($v)) && $v != 0 { if !first { f.write_str(" | ")?; } first = false; f.write_str(stringify!($f))?; })*
                if first { f.write_str("empty")?; }
                f.write_str(")")
            }
        }
    };
}

flags! {
    /// How a buffer may be used. Names and values follow WebGPU.
    pub struct BufferUsages: u32 {
        const MAP_READ = 1;
        const MAP_WRITE = 2;
        const COPY_SRC = 4;
        const COPY_DST = 8;
        const INDEX = 16;
        const VERTEX = 32;
        const UNIFORM = 64;
        const STORAGE = 128;
        const INDIRECT = 256;
        const QUERY_RESOLVE = 512;
    }
}

flags! {
    /// Which graphics APIs an instance may use. `VULKAN` everywhere, `METAL` on Apple systems, `DX12` and `DX11` on Windows.
    pub struct Backends: u32 {
        const VULKAN = 1;
        const GL = 2;
        const METAL = 4;
        const DX12 = 8;
        const BROWSER_WEBGPU = 16;
        const NOOP = 32;
        // Direct3D 11, not in wgpu: added for Windows machines that stop at feature level 11
        const DX11 = 64;
        // NVIDIA CUDA and AMD HIP, not in wgpu
        const CUDA = 128;
        const HIP = 256;
    }
}

impl Backends {
    pub const PRIMARY: Backends = Backends(1 | 4 | 8 | 16);
    pub const SECONDARY: Backends = Backends(2);
}

flags! {
    /// Capabilities below the WebGPU baseline an adapter may lack.
    pub struct DownlevelFlags: u32 {
        const COMPUTE_SHADERS = 1;
        const FRAGMENT_WRITABLE_STORAGE = 2;
        const INDIRECT_EXECUTION = 4;
        const BASE_VERTEX = 8;
        const READ_ONLY_DEPTH_STENCIL = 16;
        const NON_POWER_OF_TWO_MIPMAPPED_TEXTURES = 32;
        const FULL_DRAW_INDEX_UINT32 = 64;
        const BUFFER_BINDINGS_NOT_16_BYTE_ALIGNED = 128;
    }
}

flags! {
    /// Optional device features. None are offered by this backend.
    pub struct Features: u64 {
    }
}

flags! {
    /// Instance behaviour switches; accepted and ignored.
    pub struct InstanceFlags: u32 {
        const DEBUG = 1;
        const VALIDATION = 2;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Backend {
    Noop,
    Vulkan,
    Metal,
    Dx12,
    /// Not in wgpu; see `Backends::DX11`.
    Dx11,
    /// Not in wgpu; see `Backends::CUDA`.
    Cuda,
    Hip,
    Gl,
    BrowserWebGpu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeviceType {
    Other,
    IntegratedGpu,
    DiscreteGpu,
    VirtualGpu,
    Cpu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum PowerPreference {
    #[default]
    None,
    LowPower,
    HighPerformance,
}

#[derive(Clone, Debug)]
pub struct AdapterInfo {
    pub name: String,
    pub vendor: u32,
    pub device: u32,
    pub device_type: DeviceType,
    pub device_pci_bus_id: String,
    pub driver: String,
    pub driver_info: String,
    pub backend: Backend,
}

/// The WebGPU limits that matter for compute, with the WebGPU defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_bind_groups: u32,
    pub max_bindings_per_bind_group: u32,
    pub max_storage_buffers_per_shader_stage: u32,
    pub max_uniform_buffers_per_shader_stage: u32,
    pub max_uniform_buffer_binding_size: u64,
    pub max_storage_buffer_binding_size: u64,
    pub min_uniform_buffer_offset_alignment: u32,
    pub min_storage_buffer_offset_alignment: u32,
    pub max_buffer_size: u64,
    pub max_compute_workgroup_storage_size: u32,
    pub max_compute_invocations_per_workgroup: u32,
    pub max_compute_workgroup_size_x: u32,
    pub max_compute_workgroup_size_y: u32,
    pub max_compute_workgroup_size_z: u32,
    pub max_compute_workgroups_per_dimension: u32,
    pub max_push_constant_size: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_bind_groups: 4,
            max_bindings_per_bind_group: 1000,
            max_storage_buffers_per_shader_stage: 8,
            max_uniform_buffers_per_shader_stage: 12,
            max_uniform_buffer_binding_size: 65536,
            max_storage_buffer_binding_size: 128 << 20,
            min_uniform_buffer_offset_alignment: 256,
            min_storage_buffer_offset_alignment: 256,
            max_buffer_size: 256 << 20,
            max_compute_workgroup_storage_size: 16384,
            max_compute_invocations_per_workgroup: 256,
            max_compute_workgroup_size_x: 256,
            max_compute_workgroup_size_y: 256,
            max_compute_workgroup_size_z: 64,
            max_compute_workgroups_per_dimension: 65535,
            max_push_constant_size: 0,
        }
    }
}

impl Limits {
    pub fn downlevel_defaults() -> Self {
        Limits {
            max_storage_buffers_per_shader_stage: 4,
            max_storage_buffer_binding_size: 128 << 20,
            max_compute_workgroup_storage_size: 16352,
            max_compute_invocations_per_workgroup: 256,
            max_compute_workgroup_size_x: 256,
            max_compute_workgroup_size_y: 256,
            max_compute_workgroup_size_z: 64,
            max_compute_workgroups_per_dimension: 65535,
            ..Limits::default()
        }
    }
    pub fn downlevel_webgl2_defaults() -> Self {
        Limits {
            max_storage_buffers_per_shader_stage: 0,
            max_uniform_buffers_per_shader_stage: 11,
            max_compute_workgroup_storage_size: 0,
            max_compute_invocations_per_workgroup: 0,
            max_compute_workgroup_size_x: 0,
            max_compute_workgroup_size_y: 0,
            max_compute_workgroup_size_z: 0,
            max_compute_workgroups_per_dimension: 0,
            ..Limits::default()
        }
    }
    /// Every limit as high as the adapter allows; here the same as the values the adapter reports.
    pub fn using_resolution(self, _other: Limits) -> Self {
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownlevelCapabilities {
    pub flags: DownlevelFlags,
    pub limits: DownlevelLimits,
    pub shader_model: ShaderModel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownlevelLimits {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShaderModel {
    Sm2,
    Sm4,
    Sm5,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MemoryHints {
    #[default]
    Performance,
    MemoryUsage,
    Manual {
        suballocated_device_memory_block_size: std::ops::Range<u64>,
    },
}

#[derive(Clone, Debug, Default)]
pub enum Trace {
    #[default]
    Off,
}

pub type Label<'a> = Option<&'a str>;

flags! {
    /// How a texture may be used. Names and values follow WebGPU.
    pub struct TextureUsages: u32 {
        const COPY_SRC = 1;
        const COPY_DST = 2;
        const RENDER_ATTACHMENT = 16;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureFormat {
    Rgba8Unorm,
    Bgra8Unorm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extent3d {
    pub width: u32,
    pub height: u32,
    pub depth_or_array_layers: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct TextureDescriptor<'a> {
    pub label: Label<'a>,
    pub size: Extent3d,
    pub format: TextureFormat,
    pub usage: TextureUsages,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TextureViewDescriptor<'a> {
    pub label: Label<'a>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

#[derive(Clone, Copy, Debug)]
pub enum LoadOp<V> {
    Clear(V),
    Load,
}

#[derive(Clone, Copy, Debug)]
pub struct Operations<V> {
    pub load: LoadOp<V>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VertexFormat {
    Float32,
    Float32x2,
    Float32x3,
    Float32x4,
}

#[derive(Clone, Copy, Debug)]
pub struct VertexAttribute {
    pub format: VertexFormat,
    pub offset: u64,
    pub shader_location: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VertexStepMode {
    #[default]
    Vertex,
    Instance,
}

#[derive(Clone, Copy, Debug)]
pub struct VertexBufferLayout<'a> {
    pub array_stride: u64,
    pub step_mode: VertexStepMode,
    pub attributes: &'a [VertexAttribute],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrimitiveTopology {
    PointList,
    LineList,
    LineStrip,
    #[default]
    TriangleList,
    TriangleStrip,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PrimitiveState {
    pub topology: PrimitiveTopology,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexFormat {
    Uint16,
    Uint32,
}

/// Only straight alpha blending; `None` on a target replaces the color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlendState;

impl BlendState {
    pub const ALPHA_BLENDING: BlendState = BlendState;
}

#[derive(Clone, Copy, Debug)]
pub struct ColorTargetState {
    pub format: TextureFormat,
    pub blend: Option<BlendState>,
}

#[derive(Clone, Copy, Debug)]
pub struct TexelCopyBufferLayout {
    pub offset: u64,
    pub bytes_per_row: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct DeviceDescriptor<'a> {
    pub label: Label<'a>,
    pub required_features: Features,
    pub required_limits: Limits,
    pub memory_hints: MemoryHints,
    pub trace: Trace,
}

impl Default for DeviceDescriptor<'_> {
    fn default() -> Self {
        DeviceDescriptor {
            label: None,
            required_features: Features::empty(),
            required_limits: Limits::default(),
            memory_hints: MemoryHints::default(),
            trace: Trace::Off,
        }
    }
}

#[derive(Debug)]
pub struct InstanceDescriptor {
    pub backends: Backends,
    pub flags: InstanceFlags,
}

impl InstanceDescriptor {
    pub fn new_without_display_handle() -> Self {
        InstanceDescriptor { backends: Backends::all(), flags: InstanceFlags::empty() }
    }
    /// Honours `WGPU_BACKEND` (a comma separated list such as `vulkan`) like wgpu does.
    pub fn new_without_display_handle_from_env() -> Self {
        Self::new_without_display_handle().with_env()
    }
    pub fn with_env(mut self) -> Self {
        if let Ok(list) = std::env::var("WGPU_BACKEND") {
            let mut set = Backends::empty();
            for name in list.split(',') {
                set |= match name.trim().to_ascii_lowercase().as_str() {
                    "vulkan" | "vk" => Backends::VULKAN,
                    "metal" | "mtl" => Backends::METAL,
                    "dx12" | "d3d12" => Backends::DX12,
                    "dx11" | "d3d11" => Backends::DX11,
                    "gl" | "gles" | "opengl" => Backends::GL,
                    "webgpu" => Backends::BROWSER_WEBGPU,
                    "cuda" => Backends::CUDA,
                    "hip" | "rocm" => Backends::HIP,
                    "primary" => Backends::PRIMARY,
                    "all" => Backends::all(),
                    _ => Backends::empty(),
                };
            }
            self.backends = set;
        }
        self
    }
}

impl Default for InstanceDescriptor {
    fn default() -> Self {
        Self::new_without_display_handle()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestAdapterOptions<'a, 'b> {
    pub power_preference: PowerPreference,
    pub force_fallback_adapter: bool,
    /// Surfaces do not exist in this crate; the field is here so struct literals keep compiling.
    pub compatible_surface: Option<&'a Surface<'b>>,
    pub apply_limit_buckets: bool,
}

/// There are no surfaces: this crate is compute only.
#[derive(Debug, PartialEq, Eq)]
pub struct Surface<'w>(std::marker::PhantomData<&'w ()>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapMode {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorFilter {
    OutOfMemory,
    Validation,
    Internal,
}

#[derive(Debug)]
pub enum Error {
    OutOfMemory { source: Box<dyn std::error::Error + Send + Sync> },
    Validation { source: Box<dyn std::error::Error + Send + Sync>, description: String },
    Internal { source: Box<dyn std::error::Error + Send + Sync>, description: String },
}

impl Error {
    pub(crate) fn filter(&self) -> ErrorFilter {
        match self {
            Error::OutOfMemory { .. } => ErrorFilter::OutOfMemory,
            Error::Validation { .. } => ErrorFilter::Validation,
            Error::Internal { .. } => ErrorFilter::Internal,
        }
    }
    pub(crate) fn validation(msg: impl Into<String>) -> Error {
        let description: String = msg.into();
        Error::Validation { source: description.clone().into(), description }
    }
    pub(crate) fn internal(msg: impl Into<String>) -> Error {
        let description: String = msg.into();
        Error::Internal { source: description.clone().into(), description }
    }
    pub(crate) fn out_of_memory(msg: impl Into<String>) -> Error {
        Error::OutOfMemory { source: msg.into().into() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::OutOfMemory { .. } => f.write_str("Out of Memory"),
            Error::Validation { description, .. } => write!(f, "Validation Error\n\nCaused by:\n{description}"),
            Error::Internal { description, .. } => write!(f, "Internal Error: {description}"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestDeviceError(pub(crate) String);

impl fmt::Display for RequestDeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Requesting a device failed: {}", self.0)
    }
}
impl std::error::Error for RequestDeviceError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestAdapterError(pub(crate) String);

impl fmt::Display for RequestAdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "No suitable graphics adapter found: {}", self.0)
    }
}
impl std::error::Error for RequestAdapterError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferAsyncError;

impl fmt::Display for BufferAsyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Error occurred when trying to async map a buffer")
    }
}
impl std::error::Error for BufferAsyncError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapRangeError(pub(crate) String);

impl fmt::Display for MapRangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for MapRangeError {}

/// Identifies one `Queue::submit` so a poll can wait for exactly that one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SubmissionIndex(pub(crate) u64);

#[derive(Clone, Debug)]
pub enum PollType {
    Wait { submission_index: Option<SubmissionIndex>, timeout: Option<Duration> },
    Poll,
}

impl PollType {
    pub fn wait_indefinitely() -> Self {
        PollType::Wait { submission_index: None, timeout: None }
    }
    pub fn wait_for(index: SubmissionIndex) -> Self {
        PollType::Wait { submission_index: Some(index), timeout: None }
    }
    pub fn is_wait(&self) -> bool {
        matches!(self, PollType::Wait { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PollStatus {
    QueueEmpty,
    WaitSucceeded,
    Poll,
}

impl PollStatus {
    pub fn is_queue_empty(&self) -> bool {
        matches!(self, PollStatus::QueueEmpty)
    }
    pub fn wait_finished(&self) -> bool {
        matches!(self, PollStatus::QueueEmpty | PollStatus::WaitSucceeded)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PollError {
    Timeout,
    WrongSubmissionIndex(u64, u64),
}

impl fmt::Display for PollError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PollError::Timeout => f.write_str("The requested Wait timed out before the submission was completed."),
            PollError::WrongSubmissionIndex(a, b) => write!(
                f,
                "Tried to wait using a submission index ({a}) that has not been returned by a successful submission (last successful submission: {b})"
            ),
        }
    }
}
impl std::error::Error for PollError {}

#[derive(Debug)]
pub enum ShaderSource<'a> {
    Wgsl(std::borrow::Cow<'a, str>),
}

#[derive(Debug)]
pub struct ShaderModuleDescriptor<'a> {
    pub label: Label<'a>,
    pub source: ShaderSource<'a>,
}

#[derive(Clone, Debug, Default)]
pub struct PipelineCompilationOptions<'a> {
    pub constants: &'a [(&'a str, f64)],
    pub zero_initialize_workgroup_memory: bool,
}

#[derive(Clone, Debug, Default)]
pub struct BufferDescriptor<'a> {
    pub label: Label<'a>,
    pub size: u64,
    pub usage: BufferUsages,
    pub mapped_at_creation: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CommandEncoderDescriptor<'a> {
    pub label: Label<'a>,
}

#[derive(Clone, Debug, Default)]
pub struct ComputePassDescriptor<'a> {
    pub label: Label<'a>,
    pub timestamp_writes: Option<ComputePassTimestampWrites<'a>>,
}

/// Timestamp queries are not offered; the type exists so `timestamp_writes: None` compiles.
#[derive(Clone, Debug)]
pub struct ComputePassTimestampWrites<'a>(std::marker::PhantomData<&'a ()>);

#[derive(Clone, Debug, Default)]
pub struct CommandBufferDescriptor<'a> {
    pub label: Label<'a>,
}
