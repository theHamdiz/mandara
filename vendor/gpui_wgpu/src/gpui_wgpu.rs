// Mandara patch 18: one capability policy for device limits and instance data.
mod compatibility;
mod cosmic_text_system;
#[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
mod damage;
mod lens;
mod pane;
mod memory_tuning;
mod transition;
mod wgpu_atlas;
mod wgpu_context;
mod wgpu_renderer;

pub use cosmic_text_system::*;
pub use memory_tuning::{
    DEFAULT_MAX_FRAME_LATENCY, DEFAULT_PATH_SAMPLE_COUNT, MAX_FRAME_LATENCY_ENV,
    PATH_SAMPLE_COUNT_ENV, PRESENT_MODE_ENV, set_max_frame_latency, set_path_sample_count,
    set_present_mode,
};
pub use wgpu;
pub use wgpu_atlas::*;
pub use wgpu_context::*;
#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
pub use wgpu_renderer::WgpuHeadlessRenderer;
pub use wgpu_renderer::{GpuContext, Recovery, WgpuRenderer, WgpuSurfaceConfig};
