//! Cascade's own compute-only WebGPU API, shaped like wgpu 30 for the part the workspace uses. A WGSL compiler
//! turns shaders into SPIR-V (Vulkan), MSL (Metal), HLSL (Direct3D 11 and 12), C++ (CUDA and HIP) or GLSL (OpenGL); the backends load their API at run
//! time, so nothing is linked. See
//! README.md for the mirrored API and the known gaps.
//! `wgpu::util`: buffer creation with initial contents.
#![allow(clippy::type_complexity)]

#[cfg(windows)]
mod com;
mod cuda;
#[cfg(windows)]
mod d3d11;
#[cfg(windows)]
mod d3d12;
mod gl;
mod gpu;
mod hal;
mod mem;
#[cfg(target_vendor = "apple")]
mod metal;
mod types;
mod vk;
mod vkg;
mod vulkan;
pub mod wgsl;

pub use gpu::*;
pub use types::*;

pub mod util {
    use super::{Buffer, BufferUsages, Device, Label};

    #[derive(Clone, Debug)]
    pub struct BufferInitDescriptor<'a> {
        pub label: Label<'a>,
        pub contents: &'a [u8],
        pub usage: BufferUsages,
    }

    pub trait DeviceExt {
        fn create_buffer_init(&self, desc: &BufferInitDescriptor<'_>) -> Buffer;
    }

    impl DeviceExt for Device {
        fn create_buffer_init(&self, desc: &BufferInitDescriptor<'_>) -> Buffer {
            // The size is padded to 4 bytes like wgpu does; the padding stays zero.
            let size = (desc.contents.len() as u64).div_ceil(4) * 4;
            let buffer = self.create_buffer_unzeroed(desc.label, size, desc.usage);
            if size > 0 {
                buffer
                    .get_mapped_range_mut(..)
                    .get_mut(..desc.contents.len())
                    .expect("mapped range covers the contents")
                    .copy_from_slice(desc.contents);
            }
            buffer.unmap();
            buffer
        }
    }
}
