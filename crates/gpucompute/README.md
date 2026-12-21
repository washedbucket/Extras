# gpucompute (Cascade's own wgpu)

A WebGPU API (compute, plus offscreen rendering on Vulkan) in pure Rust with no outside crates, shaped like `wgpu` 30 so `inference-engine` compiles
against it unchanged. It has these parts:

- `src/wgsl/`: a WGSL compiler (lexer, parser, type checker, constant folder) and a SPIR-V 1.3 emitter.
- `src/vk.rs`, `src/mem.rs`: Vulkan 1.1 loaded at run time (dlopen / LoadLibrary, nothing linked), with a
  sub-allocator for device memory.
- `src/hal.rs` is the small trait every backend implements: `src/vulkan.rs` (all platforms), `src/d3d12.rs` and
  `src/d3d11.rs` (Windows, through `src/com.rs`: COM vtables, DXGI and `D3DCompile` loaded at run time) and
  `src/metal.rs` (Apple, Objective-C runtime calls). The D3D and Metal backends run the shaders that
  `src/wgsl/cgen.rs` translates from WGSL to HLSL (cs_5_0) and MSL; Vulkan uses the SPIR-V emitter.
- `src/cuda.rs` (NVIDIA CUDA and AMD HIP/ROCm, kernels compiled by NVRTC / hipRTC from the generated C++) and
  `src/gl.rs` (OpenGL 4.4 through WGL or EGL, generated GLSL). Both load their libraries at run time.
  `WGPU_BACKEND` picks one (`vulkan`, `metal`, `dx12`, `dx11`, `gl`, `cuda`, `hip`).
- `src/gpu.rs`, `src/types.rs`: the wgpu-shaped API on top: adapters, devices, buffers, bind groups, compute
  pipelines, command encoders, submission, mapping, polling and error scopes.

The browser's WebGPU is `web/www/gpu.js`, which is my own code already; this crate is the native path.

## Using it instead of wgpu

The library is named `wgpu`, version 30.0.1, and accepts wgpu's feature names (and ignores them), so the workspace
dependency `wgpu = { package = "gpucompute", ... }` swaps it in without touching the engine. Cascade Studio's engine
draws with render pipelines and textures, which this crate does not have, so it still uses wgpu from crates.io.

## Mirrored API

`Instance::new(InstanceDescriptor::new_without_display_handle_from_env())`, `enumerate_adapters`, `request_adapter`
(power preference, fallback adapter), `Adapter::{get_info, limits, features, get_downlevel_capabilities,
request_device}`, `Device::{limits, features, adapter_info, poll, create_buffer, create_shader_module,
create_compute_pipeline, create_bind_group, create_command_encoder, push_error_scope, on_uncaptured_error}`,
`util::DeviceExt::create_buffer_init`, `Queue::{submit, write_buffer, on_submitted_work_done}`,
`Buffer::{slice, map_async, get_mapped_range(_mut), unmap, as_entire_binding}`, `CommandEncoder::{begin_compute_pass,
copy_buffer_to_buffer, clear_buffer, finish}`, `ComputePass::{set_pipeline, set_bind_group, dispatch_workgroups}`,
`ComputePipeline::get_bind_group_layout`, `PollType`, `Limits`, `BufferUsages`, `Backends`, `DownlevelFlags` and the
error types with wgpu's field names.

Behaviour that follows WebGPU: new buffers read as zero, a dispatch sees the writes of the one before it, errors go to
the innermost matching error scope and otherwise to the uncaptured handler (or panic when there is none), buffers
cannot be mapped without a MAP usage, out-of-range buffer reads return zero where the driver has `robustBufferAccess`.

## WGSL supported

Everything the engine's 84 shaders use and more: `array`, `vec2/3/4`, structs, `atomic`, `const`, `let`, `var`, `if`,
`switch`, `for`, `while`, `loop`/`continuing`, `break if`, the arithmetic, bit, comparison, math, `select`, `all`,
`any`, `pack2x16float`/`unpack2x16float`, `bitcast`, barriers and atomics, `arrayLength`, the `@builtin` compute
inputs, `@workgroup_size`, and storage, uniform, workgroup and private address spaces. Integer division by zero and
shifts follow WGSL (no trap, shift counts modulo 32), float to integer conversion saturates, fixed array indexing is
clamped.

## Known gaps

- Metal has never run: there was no Mac. It compiles for aarch64-apple-darwin, and the 84 generated MSL files
  type-check against a clang shim that mimics the Metal headers. Runtime behaviour is untested.
- D3D12 and D3D11 were run under wine (adapter listing, buffers, copies, mapping: `tests/buffers.rs` passes on both).
  Wine's HLSL compiler is too old to compile compute shaders and a real `d3dcompiler_47.dll` was not available, so
  HLSL compile by fxc and dispatch were not run. The HLSL semantics were checked by compiling the same text with
  glslang to SPIR-V and running that on lavapipe: all 84 shaders match real wgpu word by word. COM vtable positions
  are checked against the mingw headers.
- Atomics on the Metal and D3D backends: buffers go through bounds-checked helpers (`Interlocked*` or CAS loop for
  signed min/max in HLSL, `atomic_fetch_*_explicit` in MSL); workgroup atomics use the language's own. In HLSL a
  workgroup atomic is hoisted into a statement before its line, so one on the right of `&&` / `||` is rejected with
  an error. `atomicLoad` / `atomicStore` on buffers are plain aligned 32-bit accesses. The helper semantics were
  checked through glslang on lavapipe (`ATOMICS_BUFFER`, `ATOMICS_WORKGROUP` match the SPIR-V path); fxc's own
  rules (e.g. `[allow_uav_condition]`, which glslang ignores) and Metal's were not run.
- D3D12 gives every buffer its own committed resource (no sub-allocation); D3D11 allows 8 storage buffers per shader.
- Workgroup memory is zeroed at the start of every generated HLSL / MSL kernel, as WGSL requires.
- HIP has not run: there was no AMD card. CUDA ran on an RTX 4050, OpenGL on Intel UHD, D3D12, D3D11 and Vulkan on
  both. `pack2x16float` / `unpack2x16float` are not supported on CUDA and HIP.
- Rendering is Vulkan only and offscreen: one `Rgba8Unorm` / `Bgra8Unorm` color attachment, vertex and index
  buffers, buffer bindings, alpha blending and `copy_texture_to_buffer`. No depth, MSAA or window surfaces.
- No texture bindings in shaders, samplers, surfaces, timestamp queries, push constants, dynamic offsets, indirect
  dispatch, explicit bind group or pipeline layouts, pipeline caches, `Buffer::destroy` freeing early, optional
  features (f16, subgroups, atomics on f32) and pipeline-overridable constants.
- WGSL not supported: `f16`, `i64`, matrices, textures and samplers, `workgroupUniformLoad`, subgroup builtins, `override`
  and `enable` directives.
- A shader that loops forever hangs the GPU like on any other API; there is no watchdog.
- Linux x86-64 and aarch64 are tested; the dlopen / LoadLibrary and `link(name = "dl")` code for macOS and Windows
  compiles by inspection only.
