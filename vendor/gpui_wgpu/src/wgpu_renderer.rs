use crate::lens::LensResources;
use crate::pane::{PaneResources, PaneUniforms};
use crate::transition::{BindKey, TransitionResources, TransitionUniforms};
use crate::{CompositorGpuHint, DeviceErrorState, WgpuAtlas, WgpuContext, memory_tuning};
use anyhow::{Context as _, Result};
use bytemuck::{Pod, Zeroable};
use collections::FxHashMap;
use gpui::{
    AtlasTextureId, Background, Bounds, ContentMask, DevicePixels, GpuSpecs, Path, Point,
    PrimitiveBatch, ScaledPixels, Scene, Size, get_gamma_correction_ratios,
};
use log::warn;
#[cfg(not(target_family = "wasm"))]
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use smallvec::SmallVec;
use std::cell::RefCell;
use std::num::NonZeroU64;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

const MAX_INSTANCE_BUFFER_SIZE: u64 = 256 * 1024 * 1024;

const INSTANCE_TEXTURE_TEXEL_SIZE: u64 = 16;

/// Initial per-window instance buffer, in bytes. It doubles on demand
/// (`grow_instance_data`); upstream starts at 2 MiB, which most shell
/// surfaces never need. (Mandara patch.)
const INITIAL_INSTANCE_DATA_SIZE: u64 = 256 * 1024;

/// The path intermediate / MSAA textures cover the bounding box of the frame's
/// paths, rounded up to this many device pixels per side so a box that grows a
/// little (an animating sparkline) reuses the allocation. (Mandara patch.)
const PATH_TEXTURE_GRANULARITY_PX: u32 = 128;

/// Frames rendered without any path before the path textures are released.
/// (Mandara patch.)
const PATH_TEXTURE_IDLE_FRAMES: u32 = 60;

/// ... or after this long, whichever comes first: an idle shell draws only
/// an occasional frame, so a frame count alone could keep a texture sized for
/// a closed panel for minutes. (Mandara patch.)
const PATH_TEXTURE_IDLE_TIME: std::time::Duration = std::time::Duration::from_millis(1500);

/// A path texture whose area exceeds the frame's need by this factor for
/// [`PATH_TEXTURE_IDLE_FRAMES`] consecutive frames is reallocated smaller.
/// (Mandara patch.)
const PATH_TEXTURE_SHRINK_FACTOR: u64 = 4;

/// Shader variant for backends with storage buffer support: the shared shader
/// logic plus the storage-buffer instance transport.
const STORAGE_BUFFER_SHADERS: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("shaders_storage.wgsl"),
);

/// Shader variant for WebGL2, which has no storage buffers: the shared shader
/// logic plus the texture-based instance transport.
const WEBGL_SHADERS: &str = concat!(
    include_str!("shaders.wgsl"),
    include_str!("shaders_webgl.wgsl"),
);

/// Subpixel text rendering requires dual-source blending, which WebGL2 lacks, so
/// this variant only ever runs with the storage-buffer transport. The `enable`
/// directive must precede all declarations.
const SUBPIXEL_SHADERS: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("shaders.wgsl"),
    include_str!("shaders_storage.wgsl"),
    include_str!("shaders_subpixel.wgsl"),
);

fn least_common_multiple(left: u64, right: u64) -> u64 {
    let mut first = left;
    let mut second = right;
    while second != 0 {
        let remainder = first % second;
        first = second;
        second = remainder;
    }
    left / first * right
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlobalParams {
    viewport_size: [f32; 2],
    premultiplied_alpha: u32,
    pad: u32,
    /// Device-pixel origin of the path intermediate texture in the frame
    /// (Mandara patch: the texture only covers the paths' bounding box).
    path_texture_origin: [f32; 2],
    /// Size of the path intermediate texture, in device pixels.
    path_texture_size: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PodBounds {
    origin: [f32; 2],
    size: [f32; 2],
}

impl From<Bounds<ScaledPixels>> for PodBounds {
    fn from(bounds: Bounds<ScaledPixels>) -> Self {
        Self {
            origin: [bounds.origin.x.0, bounds.origin.y.0],
            size: [bounds.size.width.0, bounds.size.height.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SurfaceParams {
    bounds: PodBounds,
    content_mask: PodBounds,
    /// Mandara patch: matches WGSL `ContentMask` (surfaces are not drawn on this
    /// renderer, but the uniform's layout follows the shader).
    content_mask_corner_radii: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GammaParams {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
    is_bgr: u32,
    _pad: u32,
}

#[derive(Clone, Debug)]
#[repr(C)]
struct PathSprite {
    bounds: Bounds<ScaledPixels>,
}

#[derive(Clone, Debug)]
#[repr(C)]
struct PathRasterizationVertex {
    xy_position: Point<ScaledPixels>,
    st_position: Point<f32>,
    color: Background,
    bounds: Bounds<ScaledPixels>,
    /// Mandara patch: the path's content mask, for its rounded corners.
    content_mask: ContentMask<ScaledPixels>,
}

pub struct WgpuSurfaceConfig {
    pub size: Size<DevicePixels>,
    pub transparent: bool,
    /// Preferred presentation mode. When `Some`, the renderer will use this
    /// mode if supported by the surface, falling back to `Fifo`.
    /// When `None`, defaults to `Fifo` (VSync).
    ///
    /// Mobile platforms may prefer `Mailbox` (triple-buffering) to avoid
    /// blocking in `get_current_texture()` during lifecycle transitions.
    pub preferred_present_mode: Option<wgpu::PresentMode>,
}

#[derive(Clone)]
struct WgpuPipelines {
    quads: wgpu::RenderPipeline,
    shadows: wgpu::RenderPipeline,
    path_rasterization: wgpu::RenderPipeline,
    paths: wgpu::RenderPipeline,
    underlines: wgpu::RenderPipeline,
    mono_sprites: wgpu::RenderPipeline,
    subpixel_sprites: Option<wgpu::RenderPipeline>,
    poly_sprites: wgpu::RenderPipeline,
    #[allow(dead_code)]
    surfaces: wgpu::RenderPipeline,
}

/// One frame allocation of instance data, ready to bind.
struct InstanceBinding {
    /// Mandara patch 33: the whole instance buffer (or texture), shared by
    /// every allocation of it.
    bind_group: wgpu::BindGroup,
    /// Index of the allocation's first instance within the bound data: the
    /// shaders index it absolutely, so draws offset their instance (or
    /// vertex) ranges by this value.
    first_instance: u32,
}

struct InstanceBindings {
    quads: InstanceBinding,
    shadows: InstanceBinding,
    underlines: InstanceBinding,
    monochrome_sprites: InstanceBinding,
    subpixel_sprites: InstanceBinding,
    polychrome_sprites: InstanceBinding,
}

#[derive(Clone)]
struct WgpuBindGroupLayouts {
    globals: wgpu::BindGroupLayout,
    instances: wgpu::BindGroupLayout,
    texture: wgpu::BindGroupLayout,
    surfaces: wgpu::BindGroupLayout,
}

/// What a renderer's pipelines depend on (Mandara patch 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PipelineKey {
    target_format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    path_sample_count: u32,
    dual_source_blending: bool,
    uses_webgl_instance_data: bool,
}

/// One set of pipelines and the bind group layouts they were built against,
/// shared by every renderer on a device that draws to the same kind of
/// target (Mandara patch 10). Each window used to parse the shaders and
/// build every pipeline again: memory per open window and time on every
/// first open of a surface.
#[derive(Clone)]
pub(crate) struct SharedPipelines {
    pub(crate) key: PipelineKey,
    layouts: WgpuBindGroupLayouts,
    pipelines: WgpuPipelines,
    /// Mandara patch 35.
    lens: Arc<crate::lens::LensPipelines>,
}

/// Shared GPU context reference, used to coordinate device recovery across multiple windows.
pub type GpuContext = Rc<RefCell<Option<WgpuContext>>>;

enum InstanceData {
    Storage(wgpu::Buffer),
    // WebGL2 has no storage buffers. A uint texture keeps the records available to both shader
    // stages while preserving integer and floating-point bit patterns exactly.
    Texture {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        width: u32,
        height: u32,
    },
}

/// GPU resources that must be dropped together during device recovery.
struct WgpuResources {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pipelines: WgpuPipelines,
    bind_group_layouts: WgpuBindGroupLayouts,
    atlas_sampler: wgpu::Sampler,
    atlas_texture_bind_groups: FxHashMap<AtlasTextureId, CachedTextureBindGroup>,
    globals_buffer: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    path_globals_bind_group: wgpu::BindGroup,
    instance_data: InstanceData,
    /// Mandara patch 33: binds all of `instance_data`; made on first use and
    /// again after it grew.
    instance_bind_group: Option<wgpu::BindGroup>,
    /// Mandara patch 34: what `globals_buffer` holds, edge fades aside.
    globals_written: Option<(GlobalParams, GlobalParams, GammaParams)>,
    path_intermediate_texture: Option<wgpu::Texture>,
    path_intermediate_view: Option<wgpu::TextureView>,
    path_msaa_texture: Option<wgpu::Texture>,
    path_msaa_view: Option<wgpu::TextureView>,
    /// Mandara patch 16: the transition pipeline and its buffers, only
    /// while frames draw transitions.
    transitions: Option<TransitionResources>,
    /// Mandara patch 35: the same for glass lenses.
    lenses: Option<LensResources>,
    lens_pipelines: Arc<crate::lens::LensPipelines>,
    /// Mandara patch 35: the same for glass panes.
    panes: Option<PaneResources>,
}

struct CachedTextureBindGroup {
    texture_generation: u64,
    bind_group: wgpu::BindGroup,
}

impl WgpuResources {
    fn invalidate_intermediate_textures(&mut self) {
        self.path_intermediate_texture = None;
        self.path_intermediate_view = None;
        self.path_msaa_texture = None;
        self.path_msaa_view = None;
    }

    /// Mandara patch 21: drops the transition pipeline and its buffers. They
    /// belong to the device and the surface's format, not to the path
    /// textures, so only a replaced surface or a GPU error clears them (and
    /// the idle release, after [`crate::transition::IDLE_RELEASE`]).
    fn release_transitions(&mut self) {
        self.transitions = None;
    }

    /// Mandara patch 35: lets go of what lenses no longer need.
    fn release_idle_lenses(&mut self) {
        if let Some(lenses) = self.lenses.as_mut() {
            lenses.release_copy();
            if lenses.last_used.elapsed() >= crate::lens::IDLE_RELEASE {
                self.lenses = None;
            }
        }
    }

    /// Mandara patch 35: the same for panes.
    fn release_panes(&mut self) {
        self.panes = None;
    }

    fn panes_idle(&self) -> bool {
        self.panes.as_ref().is_some_and(PaneResources::idle)
    }
}

/// Where this frame's path intermediate texture sits in the frame, in device
/// pixels (Mandara patch).
#[derive(Clone, Copy)]
struct PathTextureRect {
    origin: [f32; 2],
    size: [f32; 2],
}

impl PathTextureRect {
    /// Placeholder for frames without paths (the texture is never sampled).
    const UNUSED: Self = Self {
        origin: [0.0, 0.0],
        size: [1.0, 1.0],
    };
}

/// How soon after a frame the memory of dropped atlas textures is asked for
/// again, when the GPU was still using it (Mandara patch 29).
const ATLAS_RECLAIM_DELAY: std::time::Duration = std::time::Duration::from_millis(100);

/// Usage counters driving the release / shrink of the path textures
/// (Mandara patch).
#[derive(Default)]
struct PathTextureUsage {
    frames_without_paths: u32,
    frames_oversized: u32,
    /// When the current run of path-less / oversized frames began.
    without_paths_since: Option<std::time::Instant>,
    oversized_since: Option<std::time::Instant>,
    /// Mandara patch 20: when a frame last drew paths, for releasing the
    /// textures of a surface that then goes idle (see
    /// [`WgpuRenderer::idle_release_in`]).
    last_path_frame: Option<std::time::Instant>,
}

impl WgpuRendererCore {
    /// Mandara patch 20: how long until the path textures or the transition
    /// resources are due for release, `None` when there is nothing to free.
    fn idle_release_in(&self) -> Option<std::time::Duration> {
        let now = std::time::Instant::now();
        let paths = self
            .resources
            .path_intermediate_texture
            .as_ref()
            .and_then(|_| {
                idle_remaining(self.path_texture_usage.last_path_frame, PATH_TEXTURE_IDLE_TIME, now)
            });
        let transitions = self.resources.transitions.as_ref().and_then(|t| {
            idle_remaining(Some(t.last_used), crate::transition::IDLE_RELEASE, now)
        });
        // (Panes on screen stay: a bar that is drawn once a minute needs them
        // again.)
        let panes = self.resources.panes.as_ref().filter(|l| !l.shown).and_then(|l| {
            idle_remaining(Some(l.last_used), crate::pane::IDLE_RELEASE, now)
        });
        // Mandara patch 29: textures dropped while the GPU was drawing.
        let atlas = self.atlas.reclaim_pending().then_some(ATLAS_RECLAIM_DELAY);
        let lenses = self.resources.lenses.as_ref().and_then(|l| {
            idle_remaining(Some(l.idle_since()), crate::lens::IDLE_RELEASE, now)
        });
        [paths, transitions, lenses, panes, atlas].into_iter().flatten().min()
    }

    /// Mandara patch 20: frees whatever has been idle long enough, without
    /// drawing a frame.
    fn release_idle(&mut self) {
        self.atlas.reclaim(true);
        let now = std::time::Instant::now();
        let paths_idle = idle_remaining(
            self.path_texture_usage.last_path_frame,
            PATH_TEXTURE_IDLE_TIME,
            now,
        )
        .is_some_and(|left| left.is_zero());
        if paths_idle && self.resources.path_intermediate_texture.is_some() {
            log::debug!("path textures released after {PATH_TEXTURE_IDLE_TIME:?} without paths");
            // Dropping (not destroying) keeps in-flight submissions valid.
            self.resources.invalidate_intermediate_textures();
            self.path_texture_usage = PathTextureUsage::default();
        }
        if self
            .resources
            .transitions
            .as_ref()
            .is_some_and(|t| t.last_used.elapsed() >= crate::transition::IDLE_RELEASE)
        {
            self.resources.release_transitions();
        }
        self.resources.release_idle_lenses();
        if self.resources.panes_idle() {
            self.resources.release_panes();
        }
    }
}

impl PathTextureUsage {
    /// A run that lasted long enough, in frames or in time.
    fn expired(frames: u32, since: Option<std::time::Instant>) -> bool {
        frames >= PATH_TEXTURE_IDLE_FRAMES || since.is_some_and(|t| t.elapsed() >= PATH_TEXTURE_IDLE_TIME)
    }
}

/// Mandara patch 20: how long until `last_used` is `limit` old, `None` when
/// it never was used.
fn idle_remaining(
    last_used: Option<std::time::Instant>,
    limit: std::time::Duration,
    now: std::time::Instant,
) -> Option<std::time::Duration> {
    last_used.map(|used| limit.saturating_sub(now.saturating_duration_since(used)))
}

/// Mandara patch 19: when GPU device-loss recovery may try again. The
/// first attempt waits [`Self::SETTLE`] for the driver, every failure doubles
/// the wait up to [`Self::MAX_DELAY`]. The waits are the caller's timers, not
/// sleeps: recovery runs on the window's event loop.
#[derive(Default)]
struct RecoveryPacing {
    failures: u32,
    not_before: Option<std::time::Instant>,
}

impl RecoveryPacing {
    /// The driver gets this long to stabilise after a device loss.
    const SETTLE: std::time::Duration = std::time::Duration::from_millis(350);
    const MAX_DELAY: std::time::Duration = std::time::Duration::from_secs(10);

    /// How long to wait before the next attempt, `None` when it is due. The
    /// first call after a loss starts the settle period.
    fn wait(&mut self, now: std::time::Instant) -> Option<std::time::Duration> {
        match self.not_before {
            None => {
                self.not_before = Some(now + Self::SETTLE);
                Some(Self::SETTLE)
            }
            Some(at) if now < at => Some(at - now),
            Some(_) => None,
        }
    }

    /// Records a failed attempt; returns how long to wait for the next.
    fn failed(&mut self, now: std::time::Instant) -> std::time::Duration {
        self.failures = self.failures.saturating_add(1);
        let delay = Self::SETTLE
            .saturating_mul(1u32 << self.failures.min(8))
            .min(Self::MAX_DELAY);
        self.not_before = Some(now + delay);
        delay
    }
}

/// Mandara patch 19: what one step of [`WgpuRenderer::recover`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// The renderer works again.
    Recovered,
    /// Not recovered; call `recover` again after this long.
    RetryIn(std::time::Duration),
}

struct WgpuRendererCore {
    resources: WgpuResources,
    atlas: Arc<WgpuAtlas>,
    path_texture_usage: PathTextureUsage,
    path_globals_offset: u64,
    gamma_offset: u64,
    /// Mandara patch: offset of the 64-entry scroll edge-fade table inside `globals_buffer`.
    edge_fades_offset: u64,
    instance_data_capacity: u64,
    max_instance_data_size: u64,
    instance_data_alignment: u64,
    uses_webgl_instance_data: bool,
    rendering_params: RenderingParameters,
    is_bgr: bool,
    dual_source_blending: bool,
    adapter_info: wgpu::AdapterInfo,
    target_format: wgpu::TextureFormat,
    max_texture_size: u32,
}

/// GPU resources of a windowed renderer. A surface is only ever configured against the
/// device that owns `core`, so it cannot outlive it: there is no surface-only state.
enum RendererState {
    /// Frames can be drawn.
    Ready {
        surface: wgpu::Surface<'static>,
        core: WgpuRendererCore,
    },
    /// The native surface is gone (Android `TerminateWindow`, browser context loss) but
    /// the device, pipelines, and atlas remain so `replace_surface` can resume without
    /// re-uploading cached textures.
    Unconfigured { core: WgpuRendererCore },
    /// Released by `destroy`, or dropped for a device recovery that has not succeeded yet.
    Released,
}

pub struct WgpuRenderer {
    /// Shared GPU context for device recovery coordination (unused on WASM).
    #[allow(dead_code)]
    context: Option<GpuContext>,
    /// Compositor GPU hint for adapter selection (unused on WASM).
    #[allow(dead_code)]
    compositor_gpu: Option<CompositorGpuHint>,
    state: RendererState,
    surface_config: wgpu::SurfaceConfiguration,
    atlas: Arc<WgpuAtlas>,
    transparent_alpha_mode: wgpu::CompositeAlphaMode,
    opaque_alpha_mode: wgpu::CompositeAlphaMode,
    max_texture_size: u32,
    is_bgr: bool,
    failed_frame_count: u32,
    device_errors: Arc<DeviceErrorState>,
    observed_error_generation: u64,
    last_surface_error: Option<String>,
    needs_redraw: bool,
    /// Mandara patch 35: the surface's textures can be copied from.
    surface_copies: bool,
    /// Mandara patch 19: when device-loss recovery may try again.
    recovery: RecoveryPacing,
    /// Mandara patch 37: what can have changed since the last frame. (Last:
    /// the surface reads it, and goes before it.)
    #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
    damage: crate::damage::Damage,
}

impl WgpuRenderer {
    fn core(&self) -> Option<&WgpuRendererCore> {
        match &self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    fn core_mut(&mut self) -> Option<&mut WgpuRendererCore> {
        match &mut self.state {
            RendererState::Ready { core, .. } | RendererState::Unconfigured { core } => Some(core),
            RendererState::Released => None,
        }
    }

    /// Creates a new WgpuRenderer from raw window handles.
    ///
    /// The `gpu_context` is a shared reference that coordinates GPU context across
    /// multiple windows. The first window to create a renderer will initialize the
    /// context; subsequent windows will share it.
    ///
    /// # Safety
    /// The caller must ensure that the window handle remains valid for the lifetime
    /// of the returned renderer.
    #[cfg(not(target_family = "wasm"))]
    pub fn new<W>(
        gpu_context: GpuContext,
        window: &W,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
    ) -> anyhow::Result<Self>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            // Fall back to the display handle already provided via InstanceDescriptor::display.
            raw_display_handle: None,
            raw_window_handle: window_handle.as_raw(),
        };

        // Use the existing context's instance if available, otherwise create a new one.
        // The surface must be created with the same instance that will be used for
        // adapter selection, otherwise wgpu will panic.
        let existing = gpu_context.borrow().as_ref().map(|ctx| ctx.instance.clone());
        let surface = match existing {
            Some(instance) => {
                // Safety: The caller guarantees that the window handle is valid for the
                // lifetime of this renderer. In practice, the RawWindow struct is created
                // from the native window handles and the surface is dropped before the window.
                let surface = unsafe {
                    instance
                        .create_surface_unsafe(target)
                        .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?
                };
                let ctx_ref = gpu_context.borrow();
                ctx_ref.as_ref().expect("context exists").check_compatible_with_surface(&surface)?;
                surface
            }
            None => {
                let (context, surface) =
                    new_context_and_surface(window, window_handle.as_raw(), compositor_gpu, false)?;
                *gpu_context.borrow_mut() = Some(context);
                surface
            }
        };

        let mut ctx_ref = gpu_context.borrow_mut();
        let context = ctx_ref.as_mut().expect("context exists");

        let atlas = Arc::new(WgpuAtlas::from_context(context));

        Self::new_internal(
            Some(Rc::clone(&gpu_context)),
            context,
            surface,
            config,
            compositor_gpu,
            atlas,
        )
    }

    #[cfg(target_family = "wasm")]
    pub fn new_from_canvas(
        context: &WgpuContext,
        canvas: &web_sys::HtmlCanvasElement,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let surface = context
            .instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas.clone()))
            .map_err(|e| anyhow::anyhow!("Failed to create surface: {e}"))?;
        Self::new_from_surface(context, surface, config)
    }

    #[cfg(target_family = "wasm")]
    #[allow(clippy::arc_with_non_send_sync)]
    pub fn new_from_surface(
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let atlas = Arc::new(WgpuAtlas::from_context(context));
        Self::new_internal(None, context, surface, config, None, atlas)
    }

    fn new_internal(
        gpu_context: Option<GpuContext>,
        context: &WgpuContext,
        surface: wgpu::Surface<'static>,
        config: WgpuSurfaceConfig,
        compositor_gpu: Option<CompositorGpuHint>,
        atlas: Arc<WgpuAtlas>,
    ) -> anyhow::Result<Self> {
        let surface_caps = surface.get_capabilities(&context.adapter);
        let preferred_formats = [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ];
        let surface_format = preferred_formats
            .iter()
            .find(|f| surface_caps.formats.contains(f))
            .copied()
            .or_else(|| {
                surface_caps
                    .formats
                    .iter()
                    .find(|format| !format.has_srgb_suffix())
                    .copied()
            })
            .or_else(|| surface_caps.formats.first().copied())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Surface reports no supported texture formats for adapter {:?}",
                    context.adapter.get_info().name
                )
            })?;

        let pick_alpha_mode =
            |preferences: &[wgpu::CompositeAlphaMode]| -> anyhow::Result<wgpu::CompositeAlphaMode> {
                preferences
                    .iter()
                    .find(|p| surface_caps.alpha_modes.contains(p))
                    .copied()
                    .or_else(|| surface_caps.alpha_modes.first().copied())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Surface reports no supported alpha modes for adapter {:?}",
                            context.adapter.get_info().name
                        )
                    })
            };

        let transparent_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let opaque_alpha_mode = pick_alpha_mode(&[
            wgpu::CompositeAlphaMode::Opaque,
            wgpu::CompositeAlphaMode::Inherit,
        ])?;

        let alpha_mode = if config.transparent {
            transparent_alpha_mode
        } else {
            opaque_alpha_mode
        };

        let device = Arc::clone(&context.device);
        let max_texture_size = device.limits().max_texture_dimension_2d;

        let requested_width = config.size.width.0 as u32;
        let requested_height = config.size.height.0 as u32;
        let clamped_width = requested_width.min(max_texture_size);
        let clamped_height = requested_height.min(max_texture_size);

        if clamped_width != requested_width || clamped_height != requested_height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                requested_width, requested_height, max_texture_size, clamped_width, clamped_height
            );
        }

        // Mandara patch 35: see `surface_copies`.
        let surface_copies = surface_caps.usages.contains(wgpu::TextureUsages::COPY_SRC);
        let copied = if surface_copies && gpui::glass_controls() { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() };
        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | copied,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: clamped_width.max(1),
            height: clamped_height.max(1),
            present_mode: memory_tuning::present_mode_override()
                .or(config.preferred_present_mode)
                .filter(|mode| surface_caps.present_modes.contains(mode))
                .unwrap_or(wgpu::PresentMode::Fifo),
            desired_maximum_frame_latency: memory_tuning::max_frame_latency(),
            alpha_mode,
            view_formats: vec![],
        };
        // Configure the surface immediately. The adapter selection process already validated
        // that this adapter can successfully configure this surface.
        surface.configure(&context.device, &surface_config);

        let core = WgpuRendererCore::new(context, atlas.clone(), surface_format, alpha_mode);

        Ok(Self {
            context: gpu_context,
            compositor_gpu,
            state: RendererState::Ready { surface, core },
            surface_config,
            atlas,
            transparent_alpha_mode,
            opaque_alpha_mode,
            max_texture_size,
            is_bgr: false,
            failed_frame_count: 0,
            device_errors: Arc::clone(context.errors()),
            observed_error_generation: 0,
            last_surface_error: None,
            needs_redraw: false,
            surface_copies,
            recovery: RecoveryPacing::default(),
            #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
            damage: crate::damage::Damage::new(&context.device),
        })
    }
}

impl WgpuRendererCore {
    fn create_bind_group_layouts(
        device: &wgpu::Device,
        uses_webgl_instance_data: bool,
    ) -> WgpuBindGroupLayouts {
        let globals =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("globals_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GlobalParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                std::mem::size_of::<GammaParams>() as u64
                            ),
                        },
                        count: None,
                    },
                    // Mandara patch: per-frame parent-linked scroll edge-fade table.
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: NonZeroU64::new(
                                (gpui::MAX_EDGE_FADES * std::mem::size_of::<gpui::EdgeFadeEntry>())
                                    as u64,
                            ),
                        },
                        count: None,
                    },
                ],
            });

        let instance_data_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: if uses_webgl_instance_data {
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                }
            } else {
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                }
            },
            count: None,
        };

        let instances = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("instances_layout"),
            entries: &[instance_data_entry],
        });

        let texture = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let surfaces = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("surfaces_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(
                            std::mem::size_of::<SurfaceParams>() as u64
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        WgpuBindGroupLayouts {
            globals,
            instances,
            texture,
            surfaces,
        }
    }

    fn create_instance_texture(
        device: &wgpu::Device,
        requested_capacity: u64,
        max_texture_dimension: u32,
    ) -> (InstanceData, u64) {
        let texel_count = requested_capacity.div_ceil(INSTANCE_TEXTURE_TEXEL_SIZE);
        let width = texel_count.min(u64::from(max_texture_dimension)).max(1) as u32;
        let height = texel_count
            .div_ceil(u64::from(width))
            .min(u64::from(max_texture_dimension))
            .max(1) as u32;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("instance_texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let capacity = u64::from(width) * u64::from(height) * INSTANCE_TEXTURE_TEXEL_SIZE;
        (
            InstanceData::Texture {
                texture,
                view,
                width,
                height,
            },
            capacity,
        )
    }

    fn create_pipelines(
        device: &wgpu::Device,
        layouts: &WgpuBindGroupLayouts,
        surface_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
        path_sample_count: u32,
        dual_source_blending: bool,
        uses_webgl_instance_data: bool,
    ) -> WgpuPipelines {
        // Diagnostic guard: verify the device actually has
        // DUAL_SOURCE_BLENDING. We have a crash report (ZED-5G1) where a
        // feature mismatch caused a wgpu-hal abort, but we haven't
        // identified the code path that produces the mismatch. This
        // guard prevents the crash and logs more evidence.
        // Remove this check once:
        // a) We find and fix the root cause, or
        // b) There are no reports of this warning appearing for some time.
        let device_has_feature = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING);
        if dual_source_blending && !device_has_feature {
            log::error!(
                "BUG: dual_source_blending flag is true but device does not \
                 have DUAL_SOURCE_BLENDING enabled (device features: {:?}). \
                 Falling back to mono text rendering. Please report this at \
                 https://github.com/zed-industries/zed/issues",
                device.features(),
            );
        }
        let dual_source_blending =
            dual_source_blending && device_has_feature && !uses_webgl_instance_data;

        let shader_source = if uses_webgl_instance_data {
            WEBGL_SHADERS
        } else {
            STORAGE_BUFFER_SHADERS
        };
        let shader_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("gpui_shaders"),
            source: wgpu::ShaderSource::Wgsl(shader_source.into()),
        });

        let subpixel_shader_module = if dual_source_blending {
            Some(device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("gpui_subpixel_shaders"),
                source: wgpu::ShaderSource::Wgsl(SUBPIXEL_SHADERS.into()),
            }))
        } else {
            None
        };

        let blend_mode = match alpha_mode {
            wgpu::CompositeAlphaMode::PreMultiplied => {
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING
            }
            _ => wgpu::BlendState::ALPHA_BLENDING,
        };

        let color_target = wgpu::ColorTargetState {
            format: surface_format,
            blend: Some(blend_mode),
            write_mask: wgpu::ColorWrites::ALL,
        };

        let create_pipeline = |name: &str,
                               vs_entry: &str,
                               fs_entry: &str,
                               globals_layout: &wgpu::BindGroupLayout,
                               data_layout: &wgpu::BindGroupLayout,
                               texture_layout: Option<&wgpu::BindGroupLayout>,
                               topology: wgpu::PrimitiveTopology,
                               color_targets: &[Option<wgpu::ColorTargetState>],
                               sample_count: u32,
                               module: &wgpu::ShaderModule| {
            let mut bind_group_layouts = vec![Some(globals_layout), Some(data_layout)];
            bind_group_layouts.extend(texture_layout.map(Some));
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(&format!("{name}_layout")),
                bind_group_layouts: &bind_group_layouts,
                immediate_size: 0,
            });

            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vs_entry),
                    buffers: &[],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fs_entry),
                    targets: color_targets,
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    strip_index_format: None,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    polygon_mode: wgpu::PolygonMode::Fill,
                    unclipped_depth: false,
                    conservative: false,
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState {
                    count: sample_count,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            })
        };

        let quads = create_pipeline(
            "quads",
            "vs_quad",
            "fs_quad",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let shadows = create_pipeline(
            "shadows",
            "vs_shadow",
            "fs_shadow",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let path_rasterization = create_pipeline(
            "path_rasterization",
            "vs_path_rasterization",
            "fs_path_rasterization",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleList,
            &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            path_sample_count,
            &shader_module,
        );

        let paths = create_pipeline(
            "paths",
            "vs_path",
            "fs_path",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            1,
            &shader_module,
        );

        let underlines = create_pipeline(
            "underlines",
            "vs_underline",
            "fs_underline",
            &layouts.globals,
            &layouts.instances,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let mono_sprites = create_pipeline(
            "mono_sprites",
            "vs_mono_sprite",
            "fs_mono_sprite",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let subpixel_sprites = if let Some(subpixel_module) = &subpixel_shader_module {
            let subpixel_blend = wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Src1,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            };

            Some(create_pipeline(
                "subpixel_sprites",
                "vs_subpixel_sprite",
                "fs_subpixel_sprite",
                &layouts.globals,
                &layouts.instances,
                Some(&layouts.texture),
                wgpu::PrimitiveTopology::TriangleStrip,
                &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(subpixel_blend),
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
                1,
                subpixel_module,
            ))
        } else {
            None
        };

        let poly_sprites = create_pipeline(
            "poly_sprites",
            "vs_poly_sprite",
            "fs_poly_sprite",
            &layouts.globals,
            &layouts.instances,
            Some(&layouts.texture),
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target.clone())],
            1,
            &shader_module,
        );

        let surfaces = create_pipeline(
            "surfaces",
            "vs_surface",
            "fs_surface",
            &layouts.globals,
            &layouts.surfaces,
            None,
            wgpu::PrimitiveTopology::TriangleStrip,
            &[Some(color_target)],
            1,
            &shader_module,
        );

        WgpuPipelines {
            quads,
            shadows,
            path_rasterization,
            paths,
            underlines,
            mono_sprites,
            subpixel_sprites,
            poly_sprites,
            surfaces,
        }
    }

    fn create_path_intermediate(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("path_intermediate"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    fn create_msaa_if_needed(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        sample_count: u32,
    ) -> Option<(wgpu::Texture, wgpu::TextureView)> {
        if sample_count <= 1 {
            return None;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("path_msaa"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Some((texture, view))
    }
}

impl WgpuRenderer {
    /// Records the new drawable size and reconfigures the surface when one is present.
    /// The size is kept even without GPU resources so that recovery restores it.
    pub fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        let width = size.width.0 as u32;
        let height = size.height.0 as u32;

        if width == self.surface_config.width && height == self.surface_config.height {
            return;
        }

        let clamped_width = width.min(self.max_texture_size);
        let clamped_height = height.min(self.max_texture_size);
        if clamped_width != width || clamped_height != height {
            warn!(
                "Requested surface size ({}, {}) exceeds maximum texture dimension {}. \
                 Clamping to ({}, {}). Window content may not fill the entire window.",
                width, height, self.max_texture_size, clamped_width, clamped_height
            );
        }
        self.surface_config.width = clamped_width.max(1);
        self.surface_config.height = clamped_height.max(1);

        let Some(core) = self.core_mut() else {
            return;
        };
        let resources = &mut core.resources;

        // Wait for any in-flight GPU work to complete before destroying textures
        if let Err(e) = resources.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        }) {
            warn!("Failed to poll device during resize: {e:?}");
        }

        // Destroy old textures before allocating new ones to avoid GPU memory spikes
        if let Some(ref texture) = resources.path_intermediate_texture {
            texture.destroy();
        }
        if let Some(ref texture) = resources.path_msaa_texture {
            texture.destroy();
        }

        // Invalidate intermediate textures - they will be lazily recreated
        // in draw() after we confirm the surface is healthy. This avoids
        // panics when the device/surface is in an invalid state during resize.
        resources.invalidate_intermediate_textures();

        if let RendererState::Ready { surface, core } = &self.state {
            surface.configure(&core.resources.device, &self.surface_config);
            #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
            self.damage.forget();
        }
    }

    pub fn set_subpixel_layout(&mut self, is_bgr: bool) {
        self.is_bgr = is_bgr;
        if let Some(core) = self.core_mut() {
            core.is_bgr = is_bgr;
        }
    }

    pub fn update_transparency(&mut self, transparent: bool) {
        let new_alpha_mode = if transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };
        if new_alpha_mode == self.surface_config.alpha_mode {
            return;
        }
        self.surface_config.alpha_mode = new_alpha_mode;
        let format = self.surface_config.format;

        let Some(core) = self.core_mut() else {
            return;
        };
        let resources = &mut core.resources;
        resources.pipelines = WgpuRendererCore::create_pipelines(
            &resources.device,
            &resources.bind_group_layouts,
            format,
            new_alpha_mode,
            core.rendering_params.path_sample_count,
            core.dual_source_blending,
            core.uses_webgl_instance_data,
        );

        if let RendererState::Ready { surface, core } = &self.state {
            surface.configure(&core.resources.device, &self.surface_config);
            #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
            self.damage.forget();
        }
    }

    #[allow(dead_code)]
    pub fn viewport_size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.surface_config.width as i32),
            height: DevicePixels(self.surface_config.height as i32),
        }
    }

    pub fn sprite_atlas(&self) -> &Arc<WgpuAtlas> {
        &self.atlas
    }

    pub fn supports_dual_source_blending(&self) -> bool {
        self.core().is_some_and(|core| core.dual_source_blending)
    }

    /// Returns `None` once GPU resources have been released by `destroy` or a pending
    /// device recovery.
    pub fn gpu_specs(&self) -> Option<GpuSpecs> {
        let adapter_info = &self.core()?.adapter_info;
        Some(GpuSpecs {
            is_software_emulated: adapter_info.device_type == wgpu::DeviceType::Cpu,
            device_name: adapter_info.name.clone(),
            driver_name: adapter_info.driver.clone(),
            driver_info: adapter_info.driver_info.clone(),
        })
    }

    pub fn max_texture_size(&self) -> u32 {
        self.max_texture_size
    }

    pub fn draw(&mut self, scene: &Scene) -> bool {
        #[cfg(target_family = "wasm")]
        if self.device_lost() {
            if matches!(self.state, RendererState::Ready { .. }) {
                log::error!(
                    "Browser graphics context was lost; rendering has stopped. Reload the page to recover."
                );
                self.unconfigure_surface();
            }
            return false;
        }

        // Bail out early if the surface has been unconfigured (e.g. during
        // Android background/rotation transitions).  Attempting to acquire
        // a texture from an unconfigured surface can block indefinitely on
        // some drivers (Adreno).
        let RendererState::Ready { surface, core } = &mut self.state else {
            return false;
        };

        if let Some(error) = self.last_surface_error.take().or_else(|| {
            self.device_errors
                .observe_error(&mut self.observed_error_generation)
        }) {
            self.failed_frame_count += 1;
            log::error!(
                "GPU error during frame (failure {} of 10): {error}",
                self.failed_frame_count
            );

            // TBD. Does retrying more actually help?
            if self.failed_frame_count > 10 {
                panic!("Too many consecutive GPU errors. Last error: {error}");
            } else if self.failed_frame_count > 5 {
                core.resources.invalidate_intermediate_textures();
                core.resources.release_transitions();
                core.resources.lenses = None;
                core.resources.release_panes();
                self.atlas.clear();
                self.needs_redraw = true;
                self.failed_frame_count = 0;
                return false;
            }
        } else {
            self.failed_frame_count = 0;
        }

        // Mandara patch 35: glass copies what is under it out of the frame.
        // A surface that never shows any isn't asked to allow that.
        if self.surface_copies && !self.surface_config.usage.contains(wgpu::TextureUsages::COPY_SRC) && scene.lenses.iter().any(gpui::LensSprite::bends) {
            self.surface_config.usage |= wgpu::TextureUsages::COPY_SRC;
            surface.configure(&core.resources.device, &self.surface_config);
            #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
            self.damage.forget();
        }

        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                // Textures must be destroyed before the surface can be reconfigured.
                drop(frame);
                surface.configure(&core.resources.device, &self.surface_config);
                #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
                self.damage.forget();
                return false;
            }
            wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated => {
                surface.configure(&core.resources.device, &self.surface_config);
                #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
                self.damage.forget();
                return false;
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return false;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                self.last_surface_error = Some("Surface texture validation error".to_string());
                return false;
            }
        };

        // The acquired texture is the authority on frame dimensions; the surface
        // configuration is only a request.
        let size = Size {
            width: DevicePixels(frame.texture.width() as i32),
            height: DevicePixels(frame.texture.height() as i32),
        };
        let frame_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let premultiplied_alpha =
            self.surface_config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
        if let Err(error) = core.render_frame(
            scene,
            &frame.texture,
            &frame_view,
            size,
            premultiplied_alpha,
            wgpu::Color::TRANSPARENT,
        ) {
            log::error!("{error:#}");
            return false;
        }

        #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
        self.damage.hint(surface, || scene.drawn_areas(), size);
        core.resources.queue.present(frame);
        true
    }
}

impl WgpuRendererCore {
    fn new(
        context: &WgpuContext,
        atlas: Arc<WgpuAtlas>,
        target_format: wgpu::TextureFormat,
        alpha_mode: wgpu::CompositeAlphaMode,
    ) -> Self {
        let device = Arc::clone(&context.device);
        let queue = Arc::clone(&context.queue);
        let rendering_params =
            RenderingParameters::new(&context.adapter, &context.device, target_format);
        let uses_webgl_instance_data = context.uses_webgl_instance_data();
        let dual_source_blending =
            context.supports_dual_source_blending() && !uses_webgl_instance_data;
        // Mandara patch 10: built once per device and target, then shared.
        let key = PipelineKey {
            target_format,
            alpha_mode,
            path_sample_count: rendering_params.path_sample_count,
            dual_source_blending,
            uses_webgl_instance_data,
        };
        let SharedPipelines {
            layouts: bind_group_layouts,
            pipelines,
            lens: lens_pipelines,
            ..
        } = context.shared_pipelines(key, || {
            let layouts = Self::create_bind_group_layouts(&device, uses_webgl_instance_data);
            let pipelines = Self::create_pipelines(
                &device,
                &layouts,
                target_format,
                alpha_mode,
                rendering_params.path_sample_count,
                dual_source_blending,
                uses_webgl_instance_data,
            );
            SharedPipelines {
                key,
                layouts,
                pipelines,
                lens: Arc::default(),
            }
        });
        let atlas_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas_sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniform_alignment = device.limits().min_uniform_buffer_offset_alignment as u64;
        let globals_size = std::mem::size_of::<GlobalParams>() as u64;
        let gamma_size = std::mem::size_of::<GammaParams>() as u64;
        // Mandara patch: reserve uniform space for the 64-entry scroll edge-fade table.
        let edge_fades_size =
            (gpui::MAX_EDGE_FADES * std::mem::size_of::<gpui::EdgeFadeEntry>()) as u64;
        let path_globals_offset = globals_size.next_multiple_of(uniform_alignment);
        let gamma_offset = (path_globals_offset + globals_size).next_multiple_of(uniform_alignment);
        let edge_fades_offset =
            (gamma_offset + gamma_size).next_multiple_of(uniform_alignment);
        let globals_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals_buffer"),
            size: edge_fades_offset + edge_fades_size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let (
            instance_data,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
        ) = if uses_webgl_instance_data {
            let max_texture_dimension = device.limits().max_texture_dimension_2d;
            let max_instance_data_size = (u64::from(max_texture_dimension).pow(2)
                * INSTANCE_TEXTURE_TEXEL_SIZE)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = INITIAL_INSTANCE_DATA_SIZE.min(max_instance_data_size);
            let (instance_data, capacity) =
                Self::create_instance_texture(&device, initial_capacity, max_texture_dimension);
            (
                instance_data,
                capacity,
                max_instance_data_size,
                INSTANCE_TEXTURE_TEXEL_SIZE,
            )
        } else {
            let max_buffer_size = device
                .limits()
                .max_buffer_size
                .min(device.limits().max_storage_buffer_binding_size)
                .min(MAX_INSTANCE_BUFFER_SIZE);
            let initial_capacity = INITIAL_INSTANCE_DATA_SIZE.min(max_buffer_size);
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("instance_buffer"),
                size: initial_capacity,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            (
                InstanceData::Storage(buffer),
                initial_capacity,
                max_buffer_size,
                wgpu::COPY_BUFFER_ALIGNMENT,
            )
        };
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals_bind_group"),
            layout: &bind_group_layouts.globals,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: 0,
                        size: NonZeroU64::new(globals_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: gamma_offset,
                        size: NonZeroU64::new(gamma_size),
                    }),
                },
                // Mandara patch: bind the scroll edge-fade uniform table.
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: edge_fades_offset,
                        size: NonZeroU64::new(edge_fades_size),
                    }),
                },
            ],
        });
        let path_globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path_globals_bind_group"),
            layout: &bind_group_layouts.globals,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: path_globals_offset,
                        size: NonZeroU64::new(globals_size),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: gamma_offset,
                        size: NonZeroU64::new(gamma_size),
                    }),
                },
                // Mandara patch: bind the scroll edge-fade uniform table.
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &globals_buffer,
                        offset: edge_fades_offset,
                        size: NonZeroU64::new(edge_fades_size),
                    }),
                },
            ],
        });
        let max_texture_size = device.limits().max_texture_dimension_2d;

        Self {
            resources: WgpuResources {
                device,
                queue,
                pipelines,
                bind_group_layouts,
                atlas_sampler,
                atlas_texture_bind_groups: FxHashMap::default(),
                globals_buffer,
                globals_bind_group,
                path_globals_bind_group,
                instance_data,
                instance_bind_group: None,
                globals_written: None,
                path_intermediate_texture: None,
                path_intermediate_view: None,
                path_msaa_texture: None,
                path_msaa_view: None,
                transitions: None,
                lenses: None,
                lens_pipelines,
                panes: None,
            },
            atlas,
            path_texture_usage: PathTextureUsage::default(),
            path_globals_offset,
            gamma_offset,
            edge_fades_offset,
            instance_data_capacity,
            max_instance_data_size,
            instance_data_alignment,
            uses_webgl_instance_data,
            rendering_params,
            is_bgr: false,
            dual_source_blending,
            adapter_info: context.adapter.get_info(),
            target_format,
            max_texture_size,
        }
    }

    fn resources(&self) -> &WgpuResources {
        &self.resources
    }

    fn resources_mut(&mut self) -> &mut WgpuResources {
        &mut self.resources
    }

    /// Paths are rasterized into an intermediate texture (multisampled when
    /// `path_sample_count > 1`) and composited from it. Upstream allocates both
    /// at the full frame size on the first frame of every window, even when no
    /// path is ever drawn (~20 bytes per device pixel). Mandara patch: allocate
    /// them only for frames that contain paths, sized to the paths' bounding box
    /// (rounded up to [`PATH_TEXTURE_GRANULARITY_PX`]), and release or shrink
    /// them after [`PATH_TEXTURE_IDLE_FRAMES`] frames of not needing them.
    fn prepare_path_textures(&mut self, scene: &Scene, size: Size<DevicePixels>) -> PathTextureRect {
        let Some((origin, needed)) = paths_bounding_box(scene, size) else {
            let usage = &mut self.path_texture_usage;
            usage.frames_without_paths = usage.frames_without_paths.saturating_add(1);
            let since = *usage.without_paths_since.get_or_insert_with(std::time::Instant::now);
            if PathTextureUsage::expired(usage.frames_without_paths, Some(since))
                && self.resources.path_intermediate_texture.is_some()
            {
                log::debug!("path textures released after {PATH_TEXTURE_IDLE_FRAMES} frames without paths");
                // Dropping (not destroying) keeps in-flight submissions valid.
                self.resources.invalidate_intermediate_textures();
            }
            return PathTextureRect::UNUSED;
        };
        self.path_texture_usage.frames_without_paths = 0;
        self.path_texture_usage.without_paths_since = None;
        self.path_texture_usage.last_path_frame = Some(std::time::Instant::now());

        let round_up = |extent: u32, limit: i32| {
            extent
                .next_multiple_of(PATH_TEXTURE_GRANULARITY_PX)
                .min(limit.max(1) as u32)
                .max(extent)
        };
        let mut wanted = (round_up(needed.0, size.width.0), round_up(needed.1, size.height.0));
        let current = self
            .resources
            .path_intermediate_texture
            .as_ref()
            .map(|texture| (texture.width(), texture.height()));
        let reallocate = match current {
            Some((width, height)) if width >= needed.0 && height >= needed.1 => {
                let area = u64::from(width) * u64::from(height);
                let wanted_area = u64::from(wanted.0) * u64::from(wanted.1);
                let usage = &mut self.path_texture_usage;
                if area > wanted_area * PATH_TEXTURE_SHRINK_FACTOR {
                    usage.frames_oversized = usage.frames_oversized.saturating_add(1);
                    usage.oversized_since.get_or_insert_with(std::time::Instant::now);
                } else {
                    usage.frames_oversized = 0;
                    usage.oversized_since = None;
                }
                PathTextureUsage::expired(usage.frames_oversized, usage.oversized_since)
            }
            Some((width, height)) => {
                // Too small on some side: grow without shrinking the other
                // side, so scenes alternating between a wide and a tall path
                // box do not reallocate every frame.
                wanted = (wanted.0.max(width), wanted.1.max(height));
                true
            }
            None => true,
        };

        if reallocate {
            log::debug!(
                "path textures {current:?} -> {wanted:?} (paths' box {needed:?} at {origin:?}, {} samples)",
                self.rendering_params.path_sample_count
            );
            self.path_texture_usage.frames_oversized = 0;
            self.path_texture_usage.oversized_since = None;
            let format = self.target_format;
            let path_sample_count = self.rendering_params.path_sample_count;
            let resources = &mut self.resources;
            // Release the old pair before allocating to avoid a memory spike.
            resources.invalidate_intermediate_textures();
            let (texture, view) =
                Self::create_path_intermediate(&resources.device, format, wanted.0, wanted.1);
            resources.path_intermediate_texture = Some(texture);
            resources.path_intermediate_view = Some(view);
            let (path_msaa_texture, path_msaa_view) = Self::create_msaa_if_needed(
                &resources.device,
                format,
                wanted.0,
                wanted.1,
                path_sample_count,
            )
            .map(|(texture, view)| (Some(texture), Some(view)))
            .unwrap_or((None, None));
            resources.path_msaa_texture = path_msaa_texture;
            resources.path_msaa_view = path_msaa_view;
        }

        let (width, height) = self
            .resources
            .path_intermediate_texture
            .as_ref()
            .map_or(wanted, |texture| (texture.width(), texture.height()));
        PathTextureRect {
            origin: [origin.0 as f32, origin.1 as f32],
            size: [width as f32, height as f32],
        }
    }

    fn render_frame(
        &mut self,
        scene: &Scene,
        target: &wgpu::Texture,
        target_view: &wgpu::TextureView,
        size: Size<DevicePixels>,
        premultiplied_alpha: bool,
        clear_color: wgpu::Color,
    ) -> Result<wgpu::SubmissionIndex> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.max_texture_size
                && size.height.0 as u32 <= self.max_texture_size,
            "render target size {size:?} exceeds maximum texture dimension {}",
            self.max_texture_size
        );

        self.atlas.before_frame();
        let path_texture = self.prepare_path_textures(scene, size);

        let gamma_params = GammaParams {
            gamma_ratios: self.rendering_params.gamma_ratios,
            grayscale_enhanced_contrast: self.rendering_params.grayscale_enhanced_contrast,
            subpixel_enhanced_contrast: self.rendering_params.subpixel_enhanced_contrast,
            is_bgr: self.is_bgr as u32,
            _pad: 0,
        };
        let globals = GlobalParams {
            viewport_size: [size.width.0 as f32, size.height.0 as f32],
            premultiplied_alpha: premultiplied_alpha as u32,
            pad: 0,
            path_texture_origin: path_texture.origin,
            path_texture_size: path_texture.size,
        };
        // Path rasterization renders into the intermediate texture, so its
        // viewport is the texture (positioned at `path_texture_origin`).
        let path_globals = GlobalParams {
            viewport_size: path_texture.size,
            premultiplied_alpha: 0,
            ..globals
        };
        // Mandara patch 34: they rarely change from one frame to the next.
        let written = (globals, path_globals, gamma_params);
        if self.resources.globals_written.as_ref().is_none_or(|last| {
            bytemuck::bytes_of(&last.0) != bytemuck::bytes_of(&written.0)
                || bytemuck::bytes_of(&last.1) != bytemuck::bytes_of(&written.1)
                || bytemuck::bytes_of(&last.2) != bytemuck::bytes_of(&written.2)
        }) {
            self.resources.queue.write_buffer(
                &self.resources.globals_buffer,
                0,
                bytemuck::bytes_of(&globals),
            );
            self.resources.queue.write_buffer(
                &self.resources.globals_buffer,
                self.path_globals_offset,
                bytemuck::bytes_of(&path_globals),
            );
            self.resources.queue.write_buffer(
                &self.resources.globals_buffer,
                self.gamma_offset,
                bytemuck::bytes_of(&gamma_params),
            );
            self.resources.globals_written = Some(written);
        }
        // Mandara patch: upload the per-frame scroll edge-fade table only when fades are active.
        let edge_fades = scene.edge_fades();
        if !edge_fades.is_empty() {
            let count = edge_fades.len().min(gpui::MAX_EDGE_FADES);
            let bytes = unsafe { Self::instance_bytes(&edge_fades[..count]) };
            self.resources.queue.write_buffer(
                &self.resources.globals_buffer,
                self.edge_fades_offset,
                bytes,
            );
        }

        self.record_frame(scene, target, target_view, clear_color, [size.width.0 as f32, size.height.0 as f32])
            .inspect_err(|_| {
                // Queue writes are staged before encoding; flush them even if the frame fails.
                self.resources.queue.submit(std::iter::empty());
            })
    }

    fn record_frame(
        &mut self,
        scene: &Scene,
        frame: &wgpu::Texture,
        frame_view: &wgpu::TextureView,
        clear_color: wgpu::Color,
        viewport: [f32; 2],
    ) -> Result<wgpu::SubmissionIndex> {
        let mut instance_offset = 0;
        let instance_bindings = self
            .write_instances(scene, &mut instance_offset)
            .with_context(|| {
                format!(
                    "scene too large: {} paths, {} shadows, {} quads, {} underlines, {} monochrome sprites, {} subpixel sprites, {} polychrome sprites",
                    scene.paths.len(),
                    scene.shadows.len(),
                    scene.quads.len(),
                    scene.underlines.len(),
                    scene.monochrome_sprites.len(),
                    scene.subpixel_sprites.len(),
                    scene.polychrome_sprites.len(),
                )
            })?;
        self.prepare_texture_bind_groups(scene);
        let transition_slots = self.prepare_transitions(scene, viewport);
        self.prepare_lenses(scene, frame);
        // The next round of lenses to draw.
        let mut lens_round = 0;
        let pane_slots = self.prepare_panes(scene, viewport);

        let mut encoder =
            self.resources()
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("main_encoder"),
                });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: frame_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });

            for batch in scene.batches() {
                match batch {
                    PrimitiveBatch::Quads(range) => self.draw_instances(
                        &instance_bindings.quads,
                        &self.resources().pipelines.quads,
                        instance_range(range),
                        &mut pass,
                    ),
                    PrimitiveBatch::Shadows(range) => self.draw_instances(
                        &instance_bindings.shadows,
                        &self.resources().pipelines.shadows,
                        instance_range(range),
                        &mut pass,
                    ),
                    PrimitiveBatch::Paths(range) => {
                        let paths = &scene.paths[range];
                        if paths.is_empty() {
                            continue;
                        }

                        drop(pass);
                        let rasterized = self.draw_paths_to_intermediate(
                            &mut encoder,
                            paths,
                            &mut instance_offset,
                        )?;

                        pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("main_pass_continued"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: frame_view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                                depth_slice: None,
                            })],
                            depth_stencil_attachment: None,
                            ..Default::default()
                        });

                        if rasterized {
                            self.draw_paths_from_intermediate(
                                paths,
                                &mut instance_offset,
                                &mut pass,
                            )?;
                        }
                    }
                    PrimitiveBatch::Underlines(range) => self.draw_instances(
                        &instance_bindings.underlines,
                        &self.resources().pipelines.underlines,
                        instance_range(range),
                        &mut pass,
                    ),
                    PrimitiveBatch::MonochromeSprites { texture_id, range } => {
                        self.draw_sprites(
                            &instance_bindings.monochrome_sprites,
                            texture_id,
                            &self.resources().pipelines.mono_sprites,
                            instance_range(range),
                            &mut pass,
                        )?;
                    }
                    PrimitiveBatch::SubpixelSprites { texture_id, range } => {
                        let resources = self.resources();
                        self.draw_sprites(
                            &instance_bindings.subpixel_sprites,
                            texture_id,
                            resources
                                .pipelines
                                .subpixel_sprites
                                .as_ref()
                                .unwrap_or(&resources.pipelines.mono_sprites),
                            instance_range(range),
                            &mut pass,
                        )?;
                    }
                    PrimitiveBatch::PolychromeSprites { texture_id, range } => {
                        self.draw_sprites(
                            &instance_bindings.polychrome_sprites,
                            texture_id,
                            &self.resources().pipelines.poly_sprites,
                            instance_range(range),
                            &mut pass,
                        )?;
                    }
                    // Surfaces are macOS-only for video playback and are not
                    // implemented by the WGPU renderer.
                    PrimitiveBatch::Surfaces(_surfaces) => {}
                    PrimitiveBatch::Transitions(range) => {
                        self.draw_transitions(range, transition_slots, &mut pass);
                    }
                    PrimitiveBatch::Lenses(range) => {
                        let Some(lenses) = self.resources().lenses.as_ref() else {
                            continue;
                        };
                        while let Some(round) = lenses.plan.rounds.get(lens_round).filter(|round| round.end <= range.end) {
                            lens_round += 1;
                            if round.lenses.is_empty() && round.plain.is_empty() {
                                continue;
                            }
                            if lenses.looks_under(round) {
                                drop(pass);
                                lenses.copy(round, frame, &mut encoder);
                                pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                    label: Some("main_pass_over_glass"),
                                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                        view: frame_view,
                                        resolve_target: None,
                                        ops: wgpu::Operations {
                                            load: wgpu::LoadOp::Load,
                                            store: wgpu::StoreOp::Store,
                                        },
                                        depth_slice: None,
                                    })],
                                    depth_stencil_attachment: None,
                                    ..Default::default()
                                });
                            }
                            lenses.draw(round, &self.resources().globals_bind_group, &mut pass);
                        }
                    }
                    PrimitiveBatch::Panes(range) => {
                        self.draw_panes(range, pane_slots, &mut pass);
                    }
                }
            }
        }

        let submission = self
            .resources()
            .queue
            .submit(std::iter::once(encoder.finish()));
        Ok(submission)
    }

    /// Mandara patch 34: one upload for all of a frame's instances. Every
    /// upload makes a staging buffer of its own, freed again after the frame;
    /// this one is written straight into, without a copy in between. `None`
    /// (each kind is then written on its own) for an instance texture and
    /// for more than one buffer can hold.
    fn write_instances_at_once(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<Option<InstanceBindings>> {
        fn part<T>(instances: &[T]) -> (&[u8], u64) {
            // SAFETY: as for `instance_bytes`' other callers, the scene's
            // primitives are plain `repr(C)` data.
            let data = unsafe { WgpuRendererCore::instance_bytes(instances) };
            (data, (std::mem::size_of::<T>() as u64).max(1))
        }
        if self.uses_webgl_instance_data {
            return Ok(None);
        }
        let parts = [
            part(&scene.quads),
            part(&scene.shadows),
            part(&scene.underlines),
            part(&scene.monochrome_sprites),
            part(&scene.subpixel_sprites),
            part(&scene.polychrome_sprites),
        ];
        let start = *instance_offset;
        let mut end = start;
        let mut offsets = [0u64; 6];
        for (offset, (data, stride)) in offsets.iter_mut().zip(&parts) {
            *offset = end.next_multiple_of(least_common_multiple(self.instance_data_alignment, *stride));
            end = *offset + data.len() as u64;
        }
        if end > self.max_instance_data_size {
            return Ok(None);
        }
        if end > self.instance_data_capacity {
            self.grow_instance_data(end)?;
        }
        if let Some(size) = wgpu::BufferSize::new(end - start) {
            let resources = self.resources();
            let InstanceData::Storage(buffer) = &resources.instance_data else {
                return Ok(None);
            };
            let Some(mut upload) = resources.queue.write_buffer_with(buffer, start, size) else {
                return Ok(None);
            };
            let mut written = start;
            for (offset, (data, _)) in offsets.iter().zip(&parts) {
                // What lies between two kinds is never read; no old memory
                // is sent along all the same.
                upload.slice((written - start) as usize..(offset - start) as usize).fill(0);
                written = offset + data.len() as u64;
                upload.slice((offset - start) as usize..(written - start) as usize).copy_from_slice(data);
            }
        }
        *instance_offset = end;
        let mut next = offsets.iter().zip(&parts).map(|(offset, (_, stride))| offset / stride);
        let mut binding = || {
            let first_instance = u32::try_from(next.next().unwrap_or_default()).context("instance index exceeds u32 range")?;
            anyhow::Ok(InstanceBinding { bind_group: self.instance_bind_group(), first_instance })
        };
        Ok(Some(InstanceBindings {
            quads: binding()?,
            shadows: binding()?,
            underlines: binding()?,
            monochrome_sprites: binding()?,
            subpixel_sprites: binding()?,
            polychrome_sprites: binding()?,
        }))
    }

    fn write_instances(
        &mut self,
        scene: &Scene,
        instance_offset: &mut u64,
    ) -> Result<InstanceBindings> {
        if let Some(bindings) = self.write_instances_at_once(scene, instance_offset)? {
            return Ok(bindings);
        }
        Ok(InstanceBindings {
            quads: self.write_instance_binding(instance_offset, &scene.quads)?,
            shadows: self.write_instance_binding(instance_offset, &scene.shadows)?,
            underlines: self.write_instance_binding(instance_offset, &scene.underlines)?,
            monochrome_sprites: self.write_instance_binding(instance_offset, &scene.monochrome_sprites)?,
            subpixel_sprites: self.write_instance_binding(instance_offset, &scene.subpixel_sprites)?,
            polychrome_sprites: self.write_instance_binding(instance_offset, &scene.polychrome_sprites)?,
        })
    }

    fn create_texture_bind_group(
        &self,
        label: &str,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let resources = self.resources();
        resources
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &resources.bind_group_layouts.texture,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(texture_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&resources.atlas_sampler),
                    },
                ],
            })
    }

    fn prepare_texture_bind_groups(&mut self, scene: &Scene) {
        let mut texture_ids = SmallVec::<[AtlasTextureId; 8]>::new();
        for batch in scene.batches() {
            let texture_id = match batch {
                PrimitiveBatch::MonochromeSprites { texture_id, .. }
                | PrimitiveBatch::SubpixelSprites { texture_id, .. }
                | PrimitiveBatch::PolychromeSprites { texture_id, .. } => texture_id,
                _ => continue,
            };
            if !texture_ids.contains(&texture_id) {
                texture_ids.push(texture_id);
            }
        }

        self.resources_mut()
            .atlas_texture_bind_groups
            .retain(|texture_id, _| texture_ids.contains(texture_id));

        for texture_id in texture_ids {
            let Some(texture_info) = self.atlas.get_texture_info(texture_id) else {
                self.resources_mut()
                    .atlas_texture_bind_groups
                    .remove(&texture_id);
                continue;
            };
            let is_current = self
                .resources()
                .atlas_texture_bind_groups
                .get(&texture_id)
                .is_some_and(|cached| cached.texture_generation == texture_info.generation);
            if is_current {
                continue;
            }

            let bind_group =
                self.create_texture_bind_group("atlas_texture_bind_group", &texture_info.view);
            self.resources_mut().atlas_texture_bind_groups.insert(
                texture_id,
                CachedTextureBindGroup {
                    texture_generation: texture_info.generation,
                    bind_group,
                },
            );
        }
    }

    /// Mandara patch 16: writes this frame's transition uniforms and makes
    /// sure each has a bind group for its textures; returns how many slots
    /// are ready (`0` skips every transition batch). Builds the pipeline on
    /// the first transition and releases everything once none has been
    /// drawn for [`crate::transition::IDLE_RELEASE`].
    fn prepare_transitions(&mut self, scene: &Scene, viewport: [f32; 2]) -> usize {
        if scene.transitions.is_empty() {
            if self
                .resources
                .transitions
                .as_ref()
                .is_some_and(|t| t.last_used.elapsed() >= crate::transition::IDLE_RELEASE)
            {
                self.resources.release_transitions();
            }
            return 0;
        }
        let target_format = self.target_format;
        let texture_instances = self.uses_webgl_instance_data;
        let resources = &mut self.resources;
        let transitions = resources
            .transitions
            .get_or_insert_with(|| TransitionResources::new(&resources.device, &resources.queue, target_format, texture_instances));
        transitions.last_used = std::time::Instant::now();
        let mut ready = 0;
        for (slot, sprite) in scene
            .transitions
            .iter()
            .take(crate::transition::MAX_PER_FRAME)
            .enumerate()
        {
            let infos = [sprite.from, sprite.to, sprite.aux]
                .map(|tile| self.atlas.get_texture_info(tile.texture_id));
            let [Some(from), Some(to), Some(aux)] = infos else {
                // A texture went with a device loss; the view re-uploads or ends.
                break;
            };
            let sizes = [from.size, to.size, aux.size].map(|s| [s[0] as f32, s[1] as f32]);
            let uniforms = TransitionUniforms::new(sprite, viewport, sizes);
            resources.queue.write_buffer(
                &transitions.uniforms,
                transitions.stride * slot as u64,
                bytemuck::bytes_of(&uniforms),
            );
            let key = BindKey {
                ids: [sprite.from.texture_id, sprite.to.texture_id, sprite.aux.texture_id],
                generations: [from.generation, to.generation, aux.generation],
            };
            if transitions.bind_groups[slot]
                .as_ref()
                .is_none_or(|(cached, _)| *cached != key)
            {
                let bind_group = resources.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("transition_bind_group"),
                    layout: &transitions.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &transitions.uniforms,
                                offset: transitions.stride * slot as u64,
                                size: NonZeroU64::new(std::mem::size_of::<TransitionUniforms>() as u64),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&from.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&to.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&aux.view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&resources.atlas_sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::TextureView(&transitions.noise),
                        },
                        wgpu::BindGroupEntry {
                            binding: 6,
                            resource: wgpu::BindingResource::Sampler(&transitions.noise_sampler),
                        },
                    ],
                });
                transitions.bind_groups[slot] = Some((key, bind_group));
            }
            ready = slot + 1;
        }
        // Slots this frame did not use name textures that may be gone soon.
        for cached in transitions.bind_groups.iter_mut().skip(ready) {
            *cached = None;
        }
        ready
    }

    /// Mandara patch 35: plans this frame's glass and uploads it. Makes the
    /// pipelines on the first lens.
    fn prepare_lenses(&mut self, scene: &Scene, frame: &wgpu::Texture) {
        if scene.lenses.is_empty() {
            self.resources.release_idle_lenses();
            return;
        }
        let copies = frame.usage().contains(wgpu::TextureUsages::COPY_SRC);
        let (target_format, max_side) = (self.target_format, self.max_texture_size);
        let resources = &mut self.resources;
        let lenses = resources.lenses.get_or_insert_with(|| {
            LensResources::new(&resources.device, Arc::clone(&resources.lens_pipelines), target_format)
        });
        lenses.prepare(&resources.device, &resources.bind_group_layouts.globals, &resources.queue, &scene.lenses, [frame.width() as f32, frame.height() as f32], max_side, copies);
    }

    fn draw_transitions(
        &self,
        range: Range<usize>,
        ready: usize,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        let Some(transitions) = self.resources().transitions.as_ref() else {
            return;
        };
        for slot in range.filter(|slot| *slot < ready) {
            let Some((_, bind_group)) = transitions.bind_groups[slot].as_ref() else {
                continue;
            };
            pass.set_pipeline(&transitions.pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..4, 0..1);
        }
    }

    /// Mandara patch 35: [`Self::prepare_transitions`] for glass panes. A
    /// pane whose pictures the atlas no longer has draws nothing.
    fn prepare_panes(&mut self, scene: &Scene, viewport: [f32; 2]) -> usize {
        if scene.panes.is_empty() {
            if let Some(panes) = self.resources.panes.as_mut() {
                panes.shown = false;
            }
            if self.resources.panes_idle() {
                self.resources.release_panes();
            }
            return 0;
        }
        let target_format = self.target_format;
        let resources = &mut self.resources;
        if resources.panes.as_ref().is_some_and(|panes| !panes.fits(scene.panes.len())) {
            resources.panes = None;
        }
        let panes = resources
            .panes
            .get_or_insert_with(|| PaneResources::new(&resources.device, &resources.lens_pipelines, target_format, scene.panes.len()));
        panes.last_used = std::time::Instant::now();
        panes.shown = true;
        let Some((_, layout)) = resources.lens_pipelines.pane.get().map(crate::pane::Base::parts) else {
            return 0;
        };
        let ready = scene.panes.len().min(panes.slots.len());
        for slot in 0..panes.slots.len() {
            panes.slots[slot].bands = 0;
            let drawn = scene.panes.get(slot).and_then(|pane| {
                let (params, shapes) = scene.pane(pane)?;
                Some((pane, params, shapes, self.atlas.get_texture_info(params.picture.texture_id)?))
            });
            let Some((pane, params, shapes, picture)) = drawn else {
                // A slot this frame doesn't use names textures that may go.
                panes.slots[slot].bound = None;
                continue;
            };
            let uniforms = PaneUniforms::new(pane, params, shapes, viewport, [picture.size[0] as f32, picture.size[1] as f32]);
            panes.slots[slot].bands = uniforms.band_count();
            panes.write(slot, &uniforms);
            let key: crate::pane::BindKey = (params.picture.texture_id, picture.generation);
            if panes.slots[slot].bound.as_ref().is_some_and(|(bound, _)| *bound == key) {
                continue;
            }
            let bind_group = resources.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pane_bind_group"),
                layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &panes.uniforms,
                            offset: (panes.stride * slot) as u64,
                            size: NonZeroU64::new(std::mem::size_of::<PaneUniforms>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&picture.view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&resources.atlas_sampler),
                    },
                ],
            });
            panes.slots[slot].bound = Some((key, bind_group));
        }
        panes.upload(&resources.queue);
        ready
    }

    fn draw_panes(&self, range: Range<usize>, ready: usize, pass: &mut wgpu::RenderPass<'_>) {
        let resources = self.resources();
        let (Some(panes), Some((pipeline, _))) = (resources.panes.as_ref(), resources.lens_pipelines.pane.get().map(crate::pane::Base::parts)) else {
            return;
        };
        for state in range.filter(|slot| *slot < ready).map(|slot| &panes.slots[slot]) {
            let Some((_, bind_group)) = state.bound.as_ref().filter(|_| state.bands > 0) else {
                continue;
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.draw(0..4, 0..state.bands);
        }
    }

    fn draw_instances(
        &self,
        instances: &InstanceBinding,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) {
        if range.is_empty() {
            return;
        }
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.resources().globals_bind_group, &[]);
        pass.set_bind_group(1, &instances.bind_group, &[]);
        pass.draw(
            0..4,
            instances.first_instance + range.start..instances.first_instance + range.end,
        );
    }

    fn draw_sprites(
        &self,
        sprite_instances: &InstanceBinding,
        texture_id: AtlasTextureId,
        pipeline: &wgpu::RenderPipeline,
        range: Range<u32>,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        if range.is_empty() {
            return Ok(());
        }
        let resources = self.resources();
        // The atlas has released this texture; the batch belongs to a stale
        // paint that will be replaced once its view re-renders.
        let Some(texture) = resources.atlas_texture_bind_groups.get(&texture_id) else {
            return Ok(());
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &resources.globals_bind_group, &[]);
        pass.set_bind_group(1, &sprite_instances.bind_group, &[]);
        pass.set_bind_group(2, &texture.bind_group, &[]);
        pass.draw(
            0..4,
            sprite_instances.first_instance + range.start
                ..sprite_instances.first_instance + range.end,
        );
        Ok(())
    }

    unsafe fn instance_bytes<T>(instances: &[T]) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(
                instances.as_ptr() as *const u8,
                std::mem::size_of_val(instances),
            )
        }
    }

    fn draw_paths_from_intermediate(
        &mut self,
        paths: &[Path<ScaledPixels>],
        instance_offset: &mut u64,
        pass: &mut wgpu::RenderPass<'_>,
    ) -> Result<()> {
        let first_path = &paths[0];
        let sprites: Vec<PathSprite> = if paths.last().map(|p| &p.order) == Some(&first_path.order)
        {
            paths
                .iter()
                .map(|p| PathSprite {
                    bounds: p.clipped_bounds(),
                })
                .collect()
        } else {
            let mut bounds = first_path.clipped_bounds();
            for path in paths.iter().skip(1) {
                bounds = bounds.union(&path.clipped_bounds());
            }
            vec![PathSprite { bounds }]
        };

        let Some(path_intermediate_view) = self.resources().path_intermediate_view.clone() else {
            return Ok(());
        };
        let instances =
            self.write_instance_binding(instance_offset, &sprites)?;
        let texture = self.create_texture_bind_group(
            "path_intermediate_texture_bind_group",
            &path_intermediate_view,
        );
        let resources = self.resources();
        pass.set_pipeline(&resources.pipelines.paths);
        pass.set_bind_group(0, &resources.globals_bind_group, &[]);
        pass.set_bind_group(1, &instances.bind_group, &[]);
        pass.set_bind_group(2, &texture, &[]);
        pass.draw(
            0..4,
            instances.first_instance..instances.first_instance + sprites.len() as u32,
        );
        Ok(())
    }

    fn draw_paths_to_intermediate(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        paths: &[Path<ScaledPixels>],
        instance_offset: &mut u64,
    ) -> Result<bool> {
        let mut vertices = Vec::with_capacity(paths.iter().map(|path| path.vertices.len()).sum());
        for path in paths {
            let bounds = path.clipped_bounds();
            // Mandara patch: stamp the path's scroll edge-fade id into Background's pad slot.
            let mut color = path.color;
            color.set_edge_fade_id(path.edge_fade_id.0);
            vertices.extend(path.vertices.iter().map(|v| PathRasterizationVertex {
                xy_position: v.xy_position,
                st_position: v.st_position,
                color,
                bounds,
                content_mask: path.content_mask,
            }));
        }

        if vertices.is_empty() {
            return Ok(false);
        }

        let vertex_binding = self.write_instance_binding(instance_offset, &vertices)?;

        let resources = self.resources();
        let Some(path_intermediate_view) = resources.path_intermediate_view.as_ref() else {
            return Ok(false);
        };

        let (target_view, resolve_target) = if let Some(ref msaa_view) = resources.path_msaa_view {
            (msaa_view, Some(path_intermediate_view))
        } else {
            (path_intermediate_view, None)
        };

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("path_rasterization_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                ..Default::default()
            });

            pass.set_pipeline(&resources.pipelines.path_rasterization);
            pass.set_bind_group(0, &resources.path_globals_bind_group, &[]);
            pass.set_bind_group(1, &vertex_binding.bind_group, &[]);
            // The path rasterization shader loads records by vertex index
            // rather than instance index, so the allocation's base shifts the
            // vertex range here.
            pass.draw(
                vertex_binding.first_instance
                    ..vertex_binding.first_instance + vertices.len() as u32,
                0..1,
            );
        }

        Ok(true)
    }

    fn write_instance_binding<T>(
        &mut self,
        instance_offset: &mut u64,
        instances: &[T],
    ) -> Result<InstanceBinding> {
        let data = unsafe { Self::instance_bytes(instances) };
        let stride = (std::mem::size_of::<T>() as u64).max(1);
        // The allocation has no binding offset: the shader indexes the data
        // absolutely, so it must start on a whole instance (a stride
        // multiple). In a texture it must also start on a whole texel and end
        // on a texel boundary, so the zero padding of its final partial texel
        // cannot overlap the next allocation.
        let alignment = least_common_multiple(self.instance_data_alignment, stride);
        let allocation_size = if self.uses_webgl_instance_data {
            (data.len() as u64).next_multiple_of(INSTANCE_TEXTURE_TEXEL_SIZE)
        } else {
            data.len() as u64
        };
        let mut offset = (*instance_offset).next_multiple_of(alignment);
        if offset + allocation_size > self.instance_data_capacity {
            self.grow_instance_data(allocation_size)?;
            offset = 0;
        }
        *instance_offset = offset + allocation_size;
        let first_instance =
            u32::try_from(offset / stride).context("instance index exceeds u32 range")?;

        let resources = self.resources_mut();
        if !data.is_empty() {
            match &resources.instance_data {
                InstanceData::Storage(buffer) => resources.queue.write_buffer(buffer, offset, data),
                InstanceData::Texture { .. } => {
                    Self::write_instance_texture(resources, offset, data)
                }
            }
        }
        Ok(InstanceBinding {
            bind_group: self.instance_bind_group(),
            first_instance,
        })
    }

    fn instance_bind_group(&mut self) -> wgpu::BindGroup {
        let resources = self.resources_mut();
        resources.instance_bind_group.get_or_insert_with(|| {
            resources
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("instances_bind_group"),
                    layout: &resources.bind_group_layouts.instances,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: match &resources.instance_data {
                            InstanceData::Storage(buffer) => buffer.as_entire_binding(),
                            InstanceData::Texture { view, .. } => {
                                wgpu::BindingResource::TextureView(view)
                            }
                        },
                    }],
                })
        }).clone()
    }

    fn write_instance_texture(resources: &WgpuResources, offset: u64, data: &[u8]) {
        let InstanceData::Texture {
            texture,
            width,
            height,
            ..
        } = &resources.instance_data
        else {
            return;
        };
        let mut byte_offset = 0usize;
        let mut texel_offset = offset / INSTANCE_TEXTURE_TEXEL_SIZE;
        while byte_offset < data.len() {
            let x = (texel_offset % u64::from(*width)) as u32;
            let y = (texel_offset / u64::from(*width)) as u32;
            if y >= *height {
                // The capacity check in write_instance_binding should make this
                // unreachable. Truncating silently would leave stale bytes in the
                // texture and draw garbage for the remaining instances.
                debug_assert!(
                    false,
                    "instance texture write out of bounds: row {y} >= height {}",
                    *height
                );
                log::error!(
                    "instance texture write out of bounds; dropping {} bytes of instance data",
                    data.len() - byte_offset
                );
                return;
            }
            let available_texels = u64::from(*width - x);
            let remaining_bytes = data.len() - byte_offset;
            let complete_texels = remaining_bytes as u64 / INSTANCE_TEXTURE_TEXEL_SIZE;
            let texels = complete_texels.min(available_texels);
            if texels > 0 {
                let byte_count = (texels * INSTANCE_TEXTURE_TEXEL_SIZE) as usize;
                resources.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &data[byte_offset..byte_offset + byte_count],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(byte_count as u32),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: texels as u32,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                );
                byte_offset += byte_count;
                texel_offset += texels;
                continue;
            }

            let mut final_texel = [0; INSTANCE_TEXTURE_TEXEL_SIZE as usize];
            final_texel[..remaining_bytes].copy_from_slice(&data[byte_offset..]);
            resources.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &final_texel,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(INSTANCE_TEXTURE_TEXEL_SIZE as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
            );
            break;
        }
    }

    fn grow_instance_data(&mut self, required: u64) -> Result<()> {
        let capacity = (self.instance_data_capacity * 2)
            .max(required.next_power_of_two())
            .min(self.max_instance_data_size);
        anyhow::ensure!(
            capacity >= required,
            "instance data needs {required} bytes, above the maximum of {}",
            self.max_instance_data_size
        );
        anyhow::ensure!(
            capacity > self.instance_data_capacity,
            "frame instance data exceeds the {}-byte maximum",
            self.max_instance_data_size
        );
        log::debug!(
            "instance data grown from {} to {capacity}",
            self.instance_data_capacity
        );
        // Bind groups created earlier in the frame keep the previous buffer or
        // texture alive, so allocations written before the grow remain valid;
        // only subsequent writes land in the new allocation.
        let uses_webgl_instance_data = self.uses_webgl_instance_data;
        let resources = self.resources_mut();
        resources.instance_bind_group = None;
        if uses_webgl_instance_data {
            let max_texture_dimension = resources.device.limits().max_texture_dimension_2d;
            let (instance_data, actual_capacity) =
                Self::create_instance_texture(&resources.device, capacity, max_texture_dimension);
            resources.instance_data = instance_data;
            self.instance_data_capacity = actual_capacity;
        } else {
            resources.instance_data =
                InstanceData::Storage(resources.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("instance_buffer"),
                    size: capacity,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            self.instance_data_capacity = capacity;
        }
        Ok(())
    }
}

impl WgpuRenderer {
    /// Mark the surface as unconfigured so rendering is skipped until a new
    /// surface is provided via [`replace_surface`](Self::replace_surface).
    ///
    /// This does **not** drop the renderer — the device, queue, atlas, and
    /// pipelines stay alive.  Use this when the native window is destroyed
    /// (e.g. Android `TerminateWindow`) but you intend to re-create the
    /// surface later without losing cached atlas textures.
    pub fn unconfigure_surface(&mut self) {
        self.state = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready { core, surface } => {
                drop(surface);
                RendererState::Unconfigured { core }
            }
            state @ (RendererState::Unconfigured { .. } | RendererState::Released) => state,
        };
        // Drop intermediate textures since they reference the old surface size.
        if let Some(core) = self.core_mut() {
            core.resources.invalidate_intermediate_textures();
        }
    }

    /// Replace the wgpu surface with a new one (e.g. after Android destroys
    /// and recreates the native window).  Keeps the device, queue, atlas, and
    /// all pipelines intact so cached `AtlasTextureId`s remain valid.
    ///
    /// The `instance` **must** be the same [`wgpu::Instance`] that was used to
    /// create the adapter and device (i.e. from the [`WgpuContext`]).  Using a
    /// different instance will cause a "Device does not exist" panic because
    /// the wgpu device is bound to its originating instance.
    #[cfg(not(target_family = "wasm"))]
    pub fn replace_surface<W: HasWindowHandle>(
        &mut self,
        window: &W,
        config: WgpuSurfaceConfig,
        instance: &wgpu::Instance,
    ) -> anyhow::Result<()> {
        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let surface = create_surface(instance, window_handle.as_raw())?;

        let width = (config.size.width.0 as u32).max(1);
        let height = (config.size.height.0 as u32).max(1);

        let alpha_mode = if config.transparent {
            self.transparent_alpha_mode
        } else {
            self.opaque_alpha_mode
        };

        self.surface_config.width = width;
        self.surface_config.height = height;
        self.surface_config.alpha_mode = alpha_mode;
        if let Some(mode) = memory_tuning::present_mode_override().or(config.preferred_present_mode) {
            self.surface_config.present_mode = mode;
        }

        let mut core = match std::mem::replace(&mut self.state, RendererState::Released) {
            RendererState::Ready {
                core,
                surface: old_surface,
            } => {
                drop(old_surface);
                core
            }
            RendererState::Unconfigured { core } => core,
            RendererState::Released => {
                anyhow::bail!("Cannot replace the surface: GPU resources have been released")
            }
        };
        surface.configure(&core.resources.device, &self.surface_config);
        #[cfg(all(any(target_os = "linux", target_os = "freebsd"), feature = "vulkan"))]
        self.damage.forget();
        core.resources.invalidate_intermediate_textures();
        core.resources.release_transitions();
        core.resources.lenses = None;
        core.resources.release_panes();
        self.state = RendererState::Ready { surface, core };

        Ok(())
    }

    pub fn destroy(&mut self) {
        // Release surface-bound GPU resources eagerly so the underlying native
        // window can be destroyed before the renderer itself is dropped.
        self.state = RendererState::Released;
    }

    /// Returns true if the GPU device was lost and recovery is needed.
    pub fn device_lost(&self) -> bool {
        self.device_errors.device_lost()
    }

    /// Mandara patch 20: how long until idle GPU memory (path textures,
    /// transition resources) is due for [`release_idle_resources`], `None`
    /// when there is none. A surface that draws nothing more would otherwise
    /// keep it until its next frame.
    ///
    /// [`release_idle_resources`]: Self::release_idle_resources
    pub fn idle_release_in(&self) -> Option<std::time::Duration> {
        self.core().and_then(WgpuRendererCore::idle_release_in)
    }

    /// Mandara patch 20: frees whatever has been idle long enough, without
    /// drawing. Call it when [`idle_release_in`](Self::idle_release_in) has
    /// elapsed.
    pub fn release_idle_resources(&mut self) {
        if let Some(core) = self.core_mut() {
            core.release_idle();
        }
    }

    /// Returns true if a redraw is needed because GPU state was cleared.
    /// Calling this method clears the flag.
    pub fn needs_redraw(&mut self) -> bool {
        std::mem::take(&mut self.needs_redraw)
    }

    /// Recovers from a lost GPU device by recreating the renderer with a new context.
    ///
    /// Call this after detecting `device_lost()` returns true.
    ///
    /// This method coordinates recovery across multiple windows:
    /// - The first window to call this will recreate the shared context
    /// - Subsequent windows will adopt the already-recovered context
    ///
    /// Mandara patch 19: never sleeps and never gives up. A step that is
    /// not due, or that fails, returns [`Recovery::RetryIn`] with how long
    /// the caller should wait (a timer, not the event loop's thread) before
    /// calling again: 350 ms for the driver to settle, then doubling up to
    /// 10 s, so a GPU that stays away costs one attempt per 10 s and one that
    /// comes back (suspend / resume) is picked up.
    #[cfg(not(target_family = "wasm"))]
    pub fn recover<W>(&mut self, window: &W) -> Recovery
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let gpu_context = self.context.as_ref().expect("recover requires gpu_context");

        // Check if another window already recovered the context
        let needs_new_context = gpu_context
            .borrow()
            .as_ref()
            .is_none_or(|ctx| ctx.device_lost());

        let now = std::time::Instant::now();
        if needs_new_context && let Some(wait) = self.recovery.wait(now) {
            return Recovery::RetryIn(wait);
        }
        match self.try_recover(window, needs_new_context) {
            Ok(()) => Recovery::Recovered,
            Err(err) => {
                let delay = self.recovery.failed(now);
                log::warn!("GPU recovery failed, retrying in {delay:?}: {err:#}");
                Recovery::RetryIn(delay)
            }
        }
    }

    #[cfg(not(target_family = "wasm"))]
    fn try_recover<W>(&mut self, window: &W, needs_new_context: bool) -> anyhow::Result<()>
    where
        W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
    {
        let gpu_context = self.context.as_ref().expect("recover requires gpu_context");

        let window_handle = window
            .window_handle()
            .map_err(|e| anyhow::anyhow!("Failed to get window handle: {e}"))?;

        let surface = if needs_new_context {
            log::warn!("GPU device lost, recreating context...");

            // Drop old resources to release Arc<Device>/Arc<Queue> and GPU resources
            self.state = RendererState::Released;
            *gpu_context.borrow_mut() = None;

            // Recreate the context without software renderers. If this
            // fails the caller retries after `recovery`'s delay (the real GPU
            // may need more time to come back, e.g. after suspend/resume); the
            // driver already had its settle period.
            let (new_context, surface) =
                new_context_and_surface(window, window_handle.as_raw(), self.compositor_gpu, true)?;
            *gpu_context.borrow_mut() = Some(new_context);
            surface
        } else {
            let ctx_ref = gpu_context.borrow();
            let instance = &ctx_ref.as_ref().unwrap().instance;
            create_surface(instance, window_handle.as_raw())?
        };

        let config = WgpuSurfaceConfig {
            size: gpui::Size {
                width: gpui::DevicePixels(self.surface_config.width as i32),
                height: gpui::DevicePixels(self.surface_config.height as i32),
            },
            transparent: self.surface_config.alpha_mode != wgpu::CompositeAlphaMode::Opaque,
            preferred_present_mode: Some(self.surface_config.present_mode),
        };
        let gpu_context = Rc::clone(gpu_context);
        let ctx_ref = gpu_context.borrow();
        let context = ctx_ref.as_ref().expect("context should exist");

        self.state = RendererState::Released;
        self.atlas.handle_device_lost(context);

        let is_bgr = self.is_bgr;
        *self = Self::new_internal(
            Some(gpu_context.clone()),
            context,
            surface,
            config,
            self.compositor_gpu,
            self.atlas.clone(),
        )?;
        self.set_subpixel_layout(is_bgr);

        log::info!("GPU recovery complete");
        Ok(())
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
struct HeadlessRenderTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl HeadlessRenderTarget {
    fn size(&self) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(self.texture.width() as i32),
            height: DevicePixels(self.texture.height() as i32),
        }
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
pub struct WgpuHeadlessRenderer {
    context: WgpuContext,
    core: WgpuRendererCore,
    render_target: Option<HeadlessRenderTarget>,
    observed_error_generation: u64,
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl WgpuHeadlessRenderer {
    pub fn new() -> anyhow::Result<Self> {
        let (context, target_format) = WgpuContext::new_headless()?;
        // The device may be shared with earlier renderers; observe only errors raised from
        // here on, including any while this renderer builds its pipelines.
        let observed_error_generation = context.errors().current_generation();
        let atlas = Arc::new(WgpuAtlas::from_context(&context));
        let core = WgpuRendererCore::new(
            &context,
            atlas,
            target_format,
            wgpu::CompositeAlphaMode::Opaque,
        );

        Ok(Self {
            context,
            core,
            render_target: None,
            observed_error_generation,
        })
    }

    fn ensure_render_target(&mut self, size: Size<DevicePixels>) -> anyhow::Result<()> {
        anyhow::ensure!(
            size.width.0 > 0 && size.height.0 > 0,
            "invalid headless render target size: {size:?}"
        );
        anyhow::ensure!(
            size.width.0 as u32 <= self.core.max_texture_size
                && size.height.0 as u32 <= self.core.max_texture_size,
            "headless render target size {size:?} exceeds maximum texture dimension {}",
            self.core.max_texture_size
        );
        if self
            .render_target
            .as_ref()
            .is_some_and(|target| target.size() == size)
        {
            return Ok(());
        }

        let texture = self
            .core
            .resources
            .device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("headless_render_target"),
                size: wgpu::Extent3d {
                    width: size.width.0 as u32,
                    height: size.height.0 as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.core.target_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.render_target = Some(HeadlessRenderTarget { texture, view });
        Ok(())
    }

    fn check_gpu_errors(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.context.device_lost(),
            "GPU device was lost during headless rendering"
        );
        if let Some(error) = self
            .context
            .errors()
            .observe_error(&mut self.observed_error_generation)
        {
            anyhow::bail!("GPU error during headless rendering: {error}");
        }
        Ok(())
    }

    fn render(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.check_gpu_errors()?;
        self.ensure_render_target(size)?;
        let target = self
            .render_target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?;
        self.core
            .render_frame(scene, &target.texture, &target.view, size, false, wgpu::Color::BLACK)?;
        Ok(())
    }

    /// Copies the current render target back to the CPU. Dimensions come from the
    /// target texture itself, so the copy can never disagree with what was rendered.
    fn read_image(&mut self) -> anyhow::Result<image::RgbaImage> {
        let target = self
            .render_target
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Headless render target was not created"))?;
        let width = target.texture.width();
        let height = target.texture.height();
        let bytes_per_row = width
            .checked_mul(4)
            .ok_or_else(|| anyhow::anyhow!("Headless render target row size overflowed"))?;
        let padded_bytes_per_row = bytes_per_row
            .checked_next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
            .ok_or_else(|| anyhow::anyhow!("Headless padded row size overflowed"))?;
        let buffer_size = u64::from(padded_bytes_per_row)
            .checked_mul(u64::from(height))
            .ok_or_else(|| anyhow::anyhow!("Headless readback buffer size overflowed"))?;
        anyhow::ensure!(
            buffer_size <= self.core.resources.device.limits().max_buffer_size,
            "Headless readback buffer size {buffer_size} exceeds maximum buffer size {}",
            self.core.resources.device.limits().max_buffer_size
        );
        let readback_buffer = self
            .core
            .resources
            .device
            .create_buffer(&wgpu::BufferDescriptor {
                label: Some("headless_readback_buffer"),
                size: buffer_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
        let mut encoder =
            self.core
                .resources
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("headless_readback_encoder"),
                });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let submission = self
            .core
            .resources
            .queue
            .submit(std::iter::once(encoder.finish()));
        let (sender, receiver) = std::sync::mpsc::channel();
        readback_buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                if sender.send(result).is_err() {
                    log::error!("Headless readback receiver was dropped before mapping completed");
                }
            });
        self.core
            .resources
            .device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(30)),
            })
            .map_err(|error| anyhow::anyhow!("Failed to wait for headless rendering: {error}"))?;
        receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .map_err(|error| anyhow::anyhow!("Failed to receive headless mapping result: {error}"))?
            .map_err(|error| anyhow::anyhow!("Failed to map headless readback buffer: {error}"))?;
        self.check_gpu_errors()?;

        let mapped_data = readback_buffer.slice(..).get_mapped_range()?;
        let pixel_capacity = usize::try_from(u64::from(bytes_per_row) * u64::from(height))
            .map_err(|_| anyhow::anyhow!("Headless image size exceeds addressable memory"))?;
        let mut pixels = Vec::with_capacity(pixel_capacity);
        for row in mapped_data
            .chunks_exact(padded_bytes_per_row as usize)
            .take(height as usize)
        {
            pixels.extend_from_slice(&row[..bytes_per_row as usize]);
        }
        drop(mapped_data);
        readback_buffer.unmap();

        if self.core.target_format == wgpu::TextureFormat::Bgra8Unorm {
            // Mandara patch 13: convert channels in place without a second pixel buffer.
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }

        image::RgbaImage::from_raw(width, height, pixels)
            .ok_or_else(|| anyhow::anyhow!("Failed to create image from headless pixel data"))
    }
}

#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
impl gpui::PlatformHeadlessRenderer for WgpuHeadlessRenderer {
    fn render_scene_to_image(
        &mut self,
        scene: &Scene,
        size: Size<DevicePixels>,
    ) -> anyhow::Result<image::RgbaImage> {
        self.render(scene, size)?;
        self.read_image()
    }

    fn render_scene(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<()> {
        self.render(scene, size)
    }

    fn sprite_atlas(&self) -> Arc<dyn gpui::PlatformAtlas> {
        self.core.atlas.clone()
    }
}

/// Device-pixel bounding box of the frame's paths, clamped to the frame:
/// `((x, y), (width, height))`, or `None` when no path covers a pixel.
/// (Mandara patch.)
fn paths_bounding_box(scene: &Scene, size: Size<DevicePixels>) -> Option<((u32, u32), (u32, u32))> {
    let mut paths = scene.paths.iter().map(|path| path.clipped_bounds());
    let first = paths.next()?;
    let union = paths.fold(first, |acc, bounds| acc.union(&bounds));
    let clamp = |value: f32, limit: i32| value.clamp(0.0, limit.max(0) as f32);
    let left = clamp(union.origin.x.0.floor(), size.width.0);
    let top = clamp(union.origin.y.0.floor(), size.height.0);
    let right = clamp((union.origin.x.0 + union.size.width.0).ceil(), size.width.0);
    let bottom = clamp((union.origin.y.0 + union.size.height.0).ceil(), size.height.0);
    (right > left && bottom > top).then_some((
        (left as u32, top as u32),
        ((right - left) as u32, (bottom - top) as u32),
    ))
}

fn instance_range(range: Range<usize>) -> Range<u32> {
    range.start as u32..range.end as u32
}

#[cfg(not(target_family = "wasm"))]
/// Creates a context and a surface for `window`, trying
/// [`WgpuContext::backend_attempts`] in order (Mandara patch 7): a
/// Vulkan-only instance first, so a Vulkan machine never initializes EGL and
/// the Mesa GL driver; a GL instance only when no Vulkan adapter can
/// configure the surface. Each backend is tried for a hardware adapter before
/// any software one is accepted ([`WgpuContext::software_passes`], patch 17).
#[cfg(not(target_family = "wasm"))]
fn new_context_and_surface<W>(
    window: &W,
    raw_window_handle: raw_window_handle::RawWindowHandle,
    compositor_gpu: Option<CompositorGpuHint>,
    reject_software: bool,
) -> anyhow::Result<(WgpuContext, wgpu::Surface<'static>)>
where
    W: HasWindowHandle + HasDisplayHandle + std::fmt::Debug + Send + Sync + Clone + 'static,
{
    let mut last_error = anyhow::anyhow!("no wgpu backend to try");
    for &refuse_software in WgpuContext::software_passes(reject_software) {
        for backends in WgpuContext::backend_attempts() {
            let instance = WgpuContext::instance_with_backends(Some(Box::new(window.clone())), backends);
            let attempt = create_surface(&instance, raw_window_handle).and_then(|surface| {
                let context = if refuse_software {
                    WgpuContext::new_rejecting_software(instance, &surface, compositor_gpu)?
                } else {
                    WgpuContext::new(instance, &surface, compositor_gpu)?
                };
                Ok((context, surface))
            });
            match attempt {
                Ok(created) => return Ok(created),
                Err(error) => {
                    log::info!(
                        "wgpu backends {backends:?} unusable{} ({error:#}), trying the next",
                        if refuse_software { " without software rendering" } else { "" }
                    );
                    last_error = error;
                }
            }
        }
    }
    Err(last_error)
}

fn create_surface(
    instance: &wgpu::Instance,
    raw_window_handle: raw_window_handle::RawWindowHandle,
) -> anyhow::Result<wgpu::Surface<'static>> {
    unsafe {
        instance
            .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                // Fall back to the display handle already provided via InstanceDescriptor::display.
                raw_display_handle: None,
                raw_window_handle,
            })
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
}

struct RenderingParameters {
    path_sample_count: u32,
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    subpixel_enhanced_contrast: f32,
}

impl RenderingParameters {
    fn new(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        use std::env;

        let format_features = adapter.get_texture_format_features(surface_format);
        // The adapter may report counts (e.g. 2) that the device only accepts
        // with TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES; WebGPU guarantees 1
        // and 4. (Mandara patch: upstream only ever picked 4 or 1.)
        let adapter_specific = device
            .features()
            .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES);
        let requested_sample_count = memory_tuning::path_sample_count();
        let path_sample_count = [4, 2, 1]
            .into_iter()
            .filter(|&n| n <= requested_sample_count)
            .filter(|&n| adapter_specific || n == 1 || n == 4)
            .find(|&n| format_features.flags.sample_count_supported(n))
            .unwrap_or(1);

        let gamma = env::var("ZED_FONTS_GAMMA")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.8_f32)
            .clamp(1.0, 2.2);
        let gamma_ratios = get_gamma_correction_ratios(gamma);

        let grayscale_enhanced_contrast = env::var("ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0_f32)
            .max(0.0);

        let subpixel_enhanced_contrast = env::var("ZED_FONTS_SUBPIXEL_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.5_f32)
            .max(0.0);

        Self {
            path_sample_count,
            gamma_ratios,
            grayscale_enhanced_contrast,
            subpixel_enhanced_contrast,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        BorderStyle, ColorSpace, ContentMask, Corners, Edges, Hsla, MonochromeSprite,
        PolychromeSprite, Quad, Shadow, Size, SubpixelSprite, Underline, linear_color_stop,
        linear_gradient,
    };
    #[cfg(target_os = "linux")]
    use gpui::{DevicePixels, PlatformHeadlessRenderer, Scene};

    #[test]
    fn recovery_waits_for_the_driver_then_backs_off_to_a_cap() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut pacing = RecoveryPacing::default();
        // The first call after a loss starts the settle period, which then runs out.
        assert_eq!(pacing.wait(start), Some(RecoveryPacing::SETTLE));
        assert_eq!(
            pacing.wait(start + Duration::from_millis(100)),
            Some(Duration::from_millis(250))
        );
        assert_eq!(pacing.wait(start + RecoveryPacing::SETTLE), None);
        // Each failure doubles the wait, up to the cap, and no attempt is due before it.
        let mut now = start + RecoveryPacing::SETTLE;
        let mut previous = RecoveryPacing::SETTLE;
        for _ in 0..12 {
            let delay = pacing.failed(now);
            assert!(delay >= previous && delay <= RecoveryPacing::MAX_DELAY);
            assert_eq!(pacing.wait(now), Some(delay));
            assert_eq!(pacing.wait(now + delay), None);
            previous = delay;
            now += delay;
        }
        assert_eq!(previous, RecoveryPacing::MAX_DELAY);
    }

    #[test]
    fn idle_remaining_counts_down_and_stops_at_zero() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let limit = Duration::from_millis(1500);
        assert_eq!(idle_remaining(None, limit, now), None);
        assert_eq!(idle_remaining(Some(now), limit, now), Some(limit));
        assert_eq!(
            idle_remaining(Some(now), limit, now + Duration::from_millis(500)),
            Some(Duration::from_millis(1000))
        );
        assert_eq!(idle_remaining(Some(now), limit, now + limit * 2), Some(Duration::ZERO));
    }

    #[cfg(target_os = "linux")]
    fn device_size(width: i32, height: i32) -> Size<DevicePixels> {
        Size {
            width: DevicePixels(width),
            height: DevicePixels(height),
        }
    }

    #[cfg(target_os = "linux")]
    fn solid_quad(x: f32, y: f32, width: f32, height: f32, color: Hsla) -> Quad {
        let bounds = Bounds {
            origin: Point {
                x: x.into(),
                y: y.into(),
            },
            size: Size {
                width: width.into(),
                height: height.into(),
            },
        };
        Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds,
            content_mask: ContentMask::rect(bounds),
            background: color.into(),
            border_color: color,
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        }
    }

    /// Glass of one full colour: it takes a little of its strength from what
    /// is under it, and nothing else.
    #[cfg(target_os = "linux")]
    #[track_caller]
    fn assert_coloured(image: &image::RgbaImage, x: u32, y: u32, channel: usize) {
        let pixel = image.get_pixel(x, y).0;
        for (i, value) in pixel.into_iter().take(3).enumerate() {
            assert!(if i == channel { value > 210 } else { value < 12 }, "pixel ({x}, {y}) was {pixel:?}");
        }
    }

    /// Channels are compared with a small tolerance so the assertions hold across
    /// drivers without pinning exact rasterizer output.
    #[cfg(target_os = "linux")]
    fn assert_pixel(image: &image::RgbaImage, x: u32, y: u32, expected: [u8; 4]) {
        let actual = image.get_pixel(x, y).0;
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(actual, expected)| actual.abs_diff(expected) <= 3),
            "pixel ({x}, {y}) was {actual:?}, expected {expected:?}"
        );
    }

    #[cfg(target_os = "linux")]
    const RED: [u8; 4] = [255, 0, 0, 255];
    #[cfg(target_os = "linux")]
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    #[cfg(target_os = "linux")]
    const BLACK: [u8; 4] = [0, 0, 0, 255];

    // Mandara patch 13: atlas uploads borrow their input only until wgpu stages it.
    /// Mandara patch 13: GPU readback must reflect staged bytes, including after the texture slot is reused.
    #[cfg(target_os = "linux")]
    #[test]
    fn atlas_uploads_copy_before_return_and_reused_textures_show_new_pixels() -> anyhow::Result<()> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        use std::borrow::Cow;

        for format in [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm] {
            let mut renderer = WgpuHeadlessRenderer::new()?;
            renderer.core.atlas = Arc::new(WgpuAtlas::new(renderer.context.device.clone(), renderer.context.queue.clone(), format));
            let key = |id| AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 });
            let mut bytes = [0, 0, 255, 255].repeat(4);
            let first = renderer.core.atlas.get_or_insert_with(key(1), &mut || Ok(Some((device_size(2, 2), Cow::Borrowed(&bytes)))))?.unwrap();
            for pixel in bytes.as_chunks_mut::<4>().0 { *pixel = [255, 0, 0, 255]; }
            let bounds = solid_quad(0.0, 0.0, 8.0, 8.0, gpui::red()).bounds;
            let sprite = |tile| PolychromeSprite { order: 0, pad: 0, tile, grayscale: false.into(), opacity: 1.0, bounds, content_mask: ContentMask::rect(bounds), corner_radii: Corners::default(), transformation: gpui::TransformationMatrix::unit(), clip_planes: Default::default() };
            let mut scene = Scene::default();
            scene.insert_primitive(sprite(first));
            scene.finish();
            let image = renderer.render_scene_to_image(&scene, device_size(8, 8))?;
            assert_pixel(&image, 4, 4, RED);

            renderer.core.atlas.remove(&key(1));
            let second = renderer.core.atlas.get_or_insert_with(key(2), &mut || Ok(Some((device_size(2, 2), Cow::Borrowed(&bytes)))))?.unwrap();
            assert_eq!(first.texture_id, second.texture_id);
            let mut scene = Scene::default();
            scene.insert_primitive(sprite(second));
            scene.finish();
            let image = renderer.render_scene_to_image(&scene, device_size(8, 8))?;
            assert_pixel(&image, 4, 4, BLUE);
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_draws_quads_with_distinct_colors() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0.0, 0.0, 32.0, 32.0, gpui::red()));
        scene.insert_primitive(solid_quad(32.0, 0.0, 32.0, 32.0, gpui::blue()));
        scene.finish();

        let image = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
        assert_eq!(image.dimensions(), (64, 32));
        assert_pixel(&image, 8, 16, RED);
        assert_pixel(&image, 24, 16, RED);
        assert_pixel(&image, 40, 16, BLUE);
        assert_pixel(&image, 56, 16, BLUE);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_captures_each_requested_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(2.0, 2.0, 4.0, 3.0, gpui::red()));
        scene.finish();

        // 13 px rows are 52 bytes, forcing readback to strip copy-row padding.
        let image = renderer.render_scene_to_image(&scene, device_size(13, 7))?;
        assert_eq!(image.dimensions(), (13, 7));
        assert_pixel(&image, 0, 0, BLACK);
        assert_pixel(&image, 3, 3, RED);
        assert_pixel(&image, 12, 6, BLACK);

        let image = renderer.render_scene_to_image(&scene, device_size(17, 9))?;
        assert_eq!(image.dimensions(), (17, 9));
        assert_pixel(&image, 3, 3, RED);
        assert_pixel(&image, 16, 8, BLACK);

        let image = renderer.render_scene_to_image(&Scene::default(), device_size(13, 7))?;
        assert_eq!(image.dimensions(), (13, 7));
        assert!(image.pixels().all(|pixel| pixel.0 == BLACK));
        Ok(())
    }

    /// A filled rectangle path in frame coordinates (Mandara patch tests).
    #[cfg(target_os = "linux")]
    fn rect_path(x: f32, y: f32, width: f32, height: f32, color: Background) -> Path<ScaledPixels> {
        let at = |x: f32, y: f32| Point {
            x: gpui::px(x),
            y: gpui::px(y),
        };
        let mut path = Path::new(at(x, y));
        path.line_to(at(x + width, y));
        path.line_to(at(x + width, y + height));
        path.line_to(at(x, y + height));
        path.line_to(at(x, y));
        path.content_mask = ContentMask::rect(Bounds {
            origin: at(0.0, 0.0),
            size: Size {
                width: gpui::px(10_000.0),
                height: gpui::px(10_000.0),
            },
        });
        path.color = color;
        path.scale(1.0)
    }

    /// Mandara patch: a rounded rectangle in device pixels, for rounded content masks.
    #[cfg(target_os = "linux")]
    fn rounded_mask(x: f32, y: f32, side: f32, radius: f32) -> ContentMask<ScaledPixels> {
        ContentMask {
            bounds: Bounds {
                origin: Point {
                    x: ScaledPixels(x),
                    y: ScaledPixels(y),
                },
                size: Size {
                    width: ScaledPixels(side),
                    height: ScaledPixels(side),
                },
            },
            corner_radii: Corners::all(ScaledPixels(radius)),
        }
    }

    /// Mandara patch: content drawn inside a rounded content mask is clipped to the
    /// rounded shape with an antialiased arc, while rectangular masks still clip
    /// hard. Covers the quad and the path pipelines (the sprite pipelines share the
    /// same `content_mask_alpha` and are covered by shader validation).
    #[cfg(target_os = "linux")]
    #[test]
    fn rounded_content_masks_clip_to_the_rounded_shape() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let frame = device_size(192, 96);
        let mut scene = Scene::default();

        // A quad much larger than its 64 px mask with 16 px corners at (16, 16).
        let mut quad = solid_quad(0.0, 0.0, 96.0, 96.0, gpui::red());
        quad.content_mask = rounded_mask(16.0, 16.0, 64.0, 16.0);
        scene.insert_primitive(quad);
        // The same for a path, at (112, 16).
        let mut path = rect_path(96.0, 0.0, 96.0, 96.0, gpui::blue().into());
        path.content_mask = rounded_mask(112.0, 16.0, 64.0, 16.0);
        scene.insert_primitive(path);
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, frame)?;

        for (dx, color) in [(0, RED), (96, BLUE)] {
            // Inside, and on the straight edges (full coverage, no darkening).
            assert_pixel(&image, 48 + dx, 48, color);
            assert_pixel(&image, 16 + dx, 48, color);
            assert_pixel(&image, 48 + dx, 79, color);
            // Outside the mask rectangle.
            assert_pixel(&image, 15 + dx, 48, BLACK);
            // In the mask rectangle but outside the arcs: every corner is cut.
            for (x, y) in [(17, 17), (78, 17), (78, 78), (17, 78)] {
                assert_pixel(&image, x + dx, y, BLACK);
            }
            // On the arc (its 45° point is at 20.7, 20.7) coverage is partial.
            let channel = if dx == 0 { 0 } else { 2 };
            let edge = image.get_pixel(20 + dx, 20).0[channel];
            assert!(
                (1..255).contains(&edge),
                "arc pixel should be antialiased, was {edge}"
            );
        }

        // A rectangular mask still clips hard, to the rectangle.
        let mut scene = Scene::default();
        let mut quad = solid_quad(0.0, 0.0, 96.0, 96.0, gpui::red());
        quad.content_mask = rounded_mask(16.0, 16.0, 64.0, 0.0);
        scene.insert_primitive(quad);
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, frame)?;
        assert_pixel(&image, 16, 16, RED);
        assert_pixel(&image, 79, 79, RED);
        assert_pixel(&image, 15, 16, BLACK);
        assert_pixel(&image, 80, 79, BLACK);
        Ok(())
    }

    /// Mandara patch: edge-fade content masks smoothly fade children's own alpha
    /// to transparent at scrolled edges (vertical and horizontal, quads and paths)
    /// with zero darkened band over translucent backgrounds.
    #[cfg(target_os = "linux")]
    #[test]
    fn edge_fade_content_masks_fade_smoothly_to_transparent() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let frame = device_size(224, 96);
        let mut scene = Scene::default();

        // Vertical fade on a red quad: y in [16, 80], top fade 16 px, bottom fade 20 px.
        let v_fade = scene.intern_edge_fade_chain(&[gpui::EdgeFadeBand::vertical(
            ScaledPixels(16.0),
            ScaledPixels(16.0),
            ScaledPixels(80.0),
            ScaledPixels(20.0),
        )]);
        let mut quad = solid_quad(0.0, 0.0, 96.0, 96.0, gpui::red());
        quad.content_mask = rounded_mask(16.0, 16.0, 64.0, 0.0);
        scene.insert_primitive_with_edge_fade(quad, v_fade);

        // Horizontal fade on a blue path: x in [112, 176], left fade 16 px, right fade 16 px.
        let h_fade = scene.intern_edge_fade_chain(&[gpui::EdgeFadeBand::horizontal(
            ScaledPixels(112.0),
            ScaledPixels(16.0),
            ScaledPixels(176.0),
            ScaledPixels(16.0),
        )]);
        let mut path = rect_path(96.0, 0.0, 96.0, 96.0, gpui::blue().into());
        path.content_mask = rounded_mask(112.0, 16.0, 64.0, 0.0);
        scene.insert_primitive_with_edge_fade(path, h_fade);

        scene.finish();
        let image = renderer.render_scene_to_image(&scene, frame)?;

        // Clear middle of the red quad stays full red.
        assert_pixel(&image, 48, 48, RED);
        // Outside the clip stays black.
        assert_pixel(&image, 48, 15, BLACK);
        assert_pixel(&image, 48, 80, BLACK);
        // Inside the top fade (y=16..32) and bottom fade (y=60..80), red ramps monotonically.
        let top_edge = image.get_pixel(48, 16).0[0];
        let top_mid = image.get_pixel(48, 24).0[0];
        let bot_mid = image.get_pixel(48, 70).0[0];
        let bot_edge = image.get_pixel(48, 79).0[0];
        assert!(top_edge < top_mid && top_mid < 250, "top fade should ramp up: {top_edge} -> {top_mid}");
        assert!(bot_edge < bot_mid && bot_mid < 250, "bottom fade should ramp down: {bot_mid} -> {bot_edge}");
        assert!((110..=145).contains(&bot_mid), "bottom midpoint near half alpha, was {bot_mid}");

        // Horizontal fade on the blue path: full in middle, fading on both left and right.
        assert_pixel(&image, 144, 48, BLUE);
        let left_edge = image.get_pixel(112, 48).0[2];
        let left_mid = image.get_pixel(120, 48).0[2];
        let right_mid = image.get_pixel(168, 48).0[2];
        let right_edge = image.get_pixel(175, 48).0[2];
        assert!(left_edge < left_mid && left_mid < 250, "left fade should ramp up: {left_edge} -> {left_mid}");
        assert!(right_edge < right_mid && right_mid < 250, "right fade should ramp down: {right_mid} -> {right_edge}");
        Ok(())
    }

    /// Mandara patch: every GPU primitive type (quads, shadows, paths, underlines,
    /// monochrome sprites, polychrome sprites) respects the 0-byte-per-primitive
    /// edge-fade table, including combined with rounded content-mask corners.
    #[cfg(target_os = "linux")]
    #[test]
    fn edge_fade_covers_all_primitive_types_and_rounded_corners() -> anyhow::Result<()> {
        use gpui::{
            AtlasKey, FontId, GlyphId, ImageId, PlatformAtlas, RenderGlyphParams,
            RenderImageParams, TransformationMatrix, Underline, px,
        };
        use std::borrow::Cow;

        let mut renderer = WgpuHeadlessRenderer::new()?;
        let frame = device_size(384, 96);
        let mut scene = Scene::default();

        // Shared vertical fade: y in [16, 80], top fade 20 px, bottom fade 20 px.
        let v_fade = scene.intern_edge_fade_chain(&[gpui::EdgeFadeBand::vertical(
            ScaledPixels(16.0),
            ScaledPixels(20.0),
            ScaledPixels(80.0),
            ScaledPixels(20.0),
        )]);
        let col_mask = |x: f32, radius: f32| rounded_mask(x, 16.0, 64.0, radius);

        // Column 0 (x=0..64): Quad with rounded corners + vertical fade.
        let mut quad = solid_quad(0.0, 0.0, 64.0, 96.0, gpui::red());
        quad.content_mask = col_mask(0.0, 14.0);
        scene.insert_primitive_with_edge_fade(quad, v_fade);

        // Column 1 (x=64..128): Shadow (blur = 0 for crisp predictable fill).
        let shadow_bounds = solid_quad(64.0, 0.0, 64.0, 96.0, gpui::red()).bounds;
        scene.insert_primitive_with_edge_fade(
            Shadow {
                order: 0,
                blur_radius: ScaledPixels(0.0),
                bounds: shadow_bounds,
                corner_radii: Corners::default(),
                content_mask: col_mask(64.0, 0.0),
                color: gpui::red(),
                element_bounds: shadow_bounds,
                element_corner_radii: Corners::default(),
                inset: 0,
                pad: 0,
            },
            v_fade,
        );

        // Column 2 (x=128..192): Path.
        let mut path = rect_path(128.0, 0.0, 64.0, 96.0, gpui::red().into());
        path.content_mask = col_mask(128.0, 0.0);
        scene.insert_primitive_with_edge_fade(path, v_fade);

        // Column 3 (x=192..256): Underline (solid vertical bar covering the fade zone).
        let ul_bounds = solid_quad(192.0, 0.0, 64.0, 96.0, gpui::red()).bounds;
        scene.insert_primitive_with_edge_fade(
            Underline {
                order: 0,
                pad: 0,
                bounds: ul_bounds,
                content_mask: col_mask(192.0, 0.0),
                color: gpui::red(),
                thickness: ScaledPixels(96.0),
                wavy: false.into(),
            },
            v_fade,
        );

        // Column 4 (x=256..320): MonochromeSprite.
        let glyph_params = RenderGlyphParams {
            font_id: FontId(91),
            glyph_id: GlyphId(1),
            font_size: px(16.0),
            subpixel_variant: Default::default(),
            scale_factor: 1.0,
            is_emoji: false,
            subpixel_rendering: false,
            dilation: 0,
        };
        let mono_cov = [255u8].repeat(16 * 16);
        let mono_tile = renderer
            .core
            .atlas
            .get_or_insert_with(AtlasKey::Glyph(glyph_params), &mut || {
                Ok(Some((device_size(16, 16), Cow::Borrowed(&mono_cov))))
            })?
            .unwrap();
        scene.insert_primitive_with_edge_fade(
            MonochromeSprite {
                order: 0,
                animation: gpui::SpriteAnimationId::NONE,
                tile: mono_tile,
                bounds: solid_quad(256.0, 0.0, 64.0, 96.0, gpui::red()).bounds,
                content_mask: col_mask(256.0, 0.0),
                color: gpui::red(),
                transformation: TransformationMatrix::unit(),
            },
            v_fade,
        );

        // Column 5 (x=320..384): PolychromeSprite (solid red BGRA = [0, 0, 255, 255]).
        let poly_bytes = [0u8, 0, 255, 255].repeat(4 * 4);
        let poly_tile = renderer
            .core
            .atlas
            .get_or_insert_with(
                AtlasKey::Image(RenderImageParams {
                    image_id: ImageId(777),
                    frame_index: 0,
                }),
                &mut || Ok(Some((device_size(4, 4), Cow::Borrowed(&poly_bytes)))),
            )?
            .unwrap();
        scene.insert_primitive_with_edge_fade(
            PolychromeSprite {
                order: 0,
                pad: 0,
                tile: poly_tile,
                grayscale: false.into(),
                opacity: 1.0,
                bounds: solid_quad(320.0, 0.0, 64.0, 96.0, gpui::red()).bounds,
                content_mask: col_mask(320.0, 0.0),
                corner_radii: Corners::default(),
                transformation: TransformationMatrix::unit(),
                clip_planes: Default::default(),
            },
            v_fade,
        );

        scene.finish();
        let image = renderer.render_scene_to_image(&scene, frame)?;

        // Rounded corner on column 0 is still cut cleanly outside the arc.
        assert_pixel(&image, 1, 17, BLACK);

        // Every single primitive column has full red in the middle and ramps smoothly at
        // both top (y=16..36) and bottom (y=60..80).
        for (col, name) in [
            (0u32, "quad+rounded"),
            (1, "shadow"),
            (2, "path"),
            (3, "underline"),
            (4, "mono_sprite"),
            (5, "poly_sprite"),
        ] {
            let cx = col * 64 + 32;
            let mid = image.get_pixel(cx, 48).0[0];
            let top_edge = image.get_pixel(cx, 16).0[0];
            let top_mid = image.get_pixel(cx, 26).0[0];
            let bot_mid = image.get_pixel(cx, 70).0[0];
            let bot_edge = image.get_pixel(cx, 79).0[0];
            assert!(mid >= 250, "{name}: clear middle should be full red, was {mid}");
            assert!(
                top_edge < 25 && top_edge < top_mid && top_mid < 200,
                "{name}: top fade should ramp smoothly: edge={top_edge}, mid={top_mid}"
            );
            assert!(
                bot_edge < 25 && bot_edge < bot_mid && bot_mid < 200,
                "{name}: bottom fade should ramp smoothly: mid={bot_mid}, edge={bot_edge}"
            );
        }
        Ok(())
    }

    /// Mandara patch: parent-linked edge-fade chains multiply cleanly for both
    /// cross-axis nesting (horizontal inside vertical) and same-axis nesting
    /// (inner vertical inside outer vertical, fading to 0 at the inner clip edge
    /// instead of hard-cutting), independent of band ordering.
    #[cfg(target_os = "linux")]
    #[test]
    fn edge_fade_nested_cross_axis_and_same_axis_multiply_cleanly() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let frame = device_size(256, 96);
        let mut scene = Scene::default();

        // 1) Cross-axis: outer vertical [16..80] (20px fades) + inner horizontal [16..80] (20px fades).
        let outer_v = gpui::EdgeFadeBand::vertical(
            ScaledPixels(16.0),
            ScaledPixels(20.0),
            ScaledPixels(80.0),
            ScaledPixels(20.0),
        );
        let inner_h = gpui::EdgeFadeBand::horizontal(
            ScaledPixels(16.0),
            ScaledPixels(20.0),
            ScaledPixels(80.0),
            ScaledPixels(20.0),
        );
        let cross_id = scene.intern_edge_fade_chain(&[outer_v, inner_h]);
        let mut cross_quad = solid_quad(0.0, 0.0, 96.0, 96.0, gpui::red());
        cross_quad.content_mask = rounded_mask(16.0, 16.0, 64.0, 0.0);
        scene.insert_primitive_with_edge_fade(cross_quad, cross_id);

        // 2) Same-axis: outer vertical [16..88] (24px top fade) + inner vertical [28..80] (20px top fade).
        //    Inner clip starts at y=28 (halfway through the outer fade): pixel at y=28 must fade to
        //    near-0 (inner band = 0 -> outer * inner = 0), NOT hard-cut at ~50% alpha!
        let outer_same = gpui::EdgeFadeBand::vertical(
            ScaledPixels(16.0),
            ScaledPixels(24.0),
            ScaledPixels(88.0),
            ScaledPixels(0.0),
        );
        let inner_same = gpui::EdgeFadeBand::vertical(
            ScaledPixels(28.0),
            ScaledPixels(20.0),
            ScaledPixels(80.0),
            ScaledPixels(0.0),
        );
        let same_id = scene.intern_edge_fade_chain(&[outer_same, inner_same]);
        let mut same_quad = solid_quad(96.0, 0.0, 80.0, 96.0, gpui::red());
        same_quad.content_mask = ContentMask::rect(
            solid_quad(104.0, 28.0, 64.0, 52.0, gpui::red()).bounds,
        );
        scene.insert_primitive_with_edge_fade(same_quad, same_id);

        // 3) Reversed band order for same-axis nesting: proves commutativity on GPU.
        let same_rev_id = scene.intern_edge_fade_chain(&[inner_same, outer_same]);
        let mut same_rev_quad = solid_quad(176.0, 0.0, 80.0, 96.0, gpui::red());
        same_rev_quad.content_mask = ContentMask::rect(
            solid_quad(184.0, 28.0, 64.0, 52.0, gpui::red()).bounds,
        );
        scene.insert_primitive_with_edge_fade(same_rev_quad, same_rev_id);

        scene.finish();
        let image = renderer.render_scene_to_image(&scene, frame)?;

        // Cross-axis: clear center is full red; single-edge midpoints are ~0.5; corner where
        // BOTH fades overlap is ~0.25 (product of both smoothsteps, strictly dimmer than either).
        assert_pixel(&image, 48, 48, RED);
        let top_only = image.get_pixel(48, 26).0[0];
        let left_only = image.get_pixel(26, 48).0[0];
        let corner_both = image.get_pixel(26, 26).0[0];
        assert!((110..=145).contains(&top_only), "top-only midpoint ~128, was {top_only}");
        assert!((110..=145).contains(&left_only), "left-only midpoint ~128, was {left_only}");
        assert!(
            (45..=85).contains(&corner_both) && corner_both < top_only && corner_both < left_only,
            "cross-axis corner should multiply (~64): corner={corner_both}, top={top_only}, left={left_only}"
        );

        // Same-axis: pixel at inner clip edge y=28 fades to near-0 (NOT a ~128 hard cut!),
        // midpoint y=38 is strictly dimmer than a single fade, and y=60 is full red.
        let inner_edge = image.get_pixel(136, 28).0[0];
        let inner_mid = image.get_pixel(136, 38).0[0];
        let inner_full = image.get_pixel(136, 60).0[0];
        assert!(
            inner_edge <= 12,
            "same-axis inner clip edge must fade to ~0 (not hard-cut), was {inner_edge}"
        );
        assert!(
            inner_edge < inner_mid && inner_mid < 140,
            "same-axis overlap should ramp smoothly: edge={inner_edge}, mid={inner_mid}"
        );
        assert!(inner_full >= 250, "clear interior should be full red, was {inner_full}");

        // Commutativity: reversed chain order produces identical pixel values.
        for y in [28u32, 34, 38, 44, 60] {
            let a = image.get_pixel(136, y).0[0];
            let b = image.get_pixel(216, y).0[0];
            assert!(
                a.abs_diff(b) <= 1,
                "same-axis chain order must be commutative at y={y}: {a} vs {b}"
            );
        }
        Ok(())
    }

    /// Mandara patch: every band of a long chain counts, the outermost too.
    #[cfg(target_os = "linux")]
    #[test]
    fn edge_fade_chain_applies_every_band() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut scene = Scene::default();
        let top = |length: f32| gpui::EdgeFadeBand::vertical(ScaledPixels(0.0), ScaledPixels(length), ScaledPixels(64.0), ScaledPixels(0.0));
        let bands: Vec<_> = std::iter::once(20).chain(1..=12).map(|length| top(length as f32 / if length == 20 { 1.0 } else { 2.0 })).collect();
        for (x, bands) in [(0.0, &bands[..]), (32.0, &bands[..1])] {
            let id = scene.intern_edge_fade_chain(bands);
            scene.insert_primitive_with_edge_fade(solid_quad(x, 0.0, 32.0, 64.0, gpui::red()), id);
        }
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(64, 64))?;
        // Past the short bands only the outermost, 20 px one is left.
        let (chain, alone) = (image.get_pixel(16, 10).0[0], image.get_pixel(48, 10).0[0]);
        assert!((110..=165).contains(&alone), "half faded, was {alone}");
        assert!(chain.abs_diff(alone) <= 1, "the outermost band is dropped: {chain} vs {alone}");
        Ok(())
    }

    /// Mandara patch: paths render at their frame position through a path
    /// texture that only covers their bounding box, gradients stay anchored in
    /// frame space, and frames without paths allocate nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn paths_render_through_bounding_box_textures() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let frame = device_size(512, 384);

        renderer.render_scene(&Scene::default(), frame)?;
        assert!(renderer.core.resources.path_intermediate_texture.is_none());

        let mut scene = Scene::default();
        scene.insert_primitive(rect_path(300.0, 200.0, 40.0, 30.0, gpui::red().into()));
        let gradient = linear_gradient(
            90.0,
            linear_color_stop(gpui::red(), 0.0),
            linear_color_stop(gpui::blue(), 1.0),
        );
        scene.insert_primitive(rect_path(330.0, 250.0, 100.0, 20.0, gradient));
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, frame)?;
        assert_pixel(&image, 320, 215, RED);
        assert_pixel(&image, 290, 215, BLACK);
        assert_pixel(&image, 350, 215, BLACK);
        assert_pixel(&image, 320, 240, BLACK);
        // Left end red, right end blue: the gradient spans the path's bounds.
        let left = image.get_pixel(332, 260).0;
        let right = image.get_pixel(427, 260).0;
        assert!(left[0] > 200 && left[2] < 60, "left end {left:?}");
        assert!(right[2] > 200 && right[0] < 60, "right end {right:?}");

        let texture = renderer
            .core
            .resources
            .path_intermediate_texture
            .as_ref()
            .expect("path texture");
        // Bounding box 130 × 70 at (300, 200), rounded up to the granularity.
        assert_eq!(
            (texture.width(), texture.height()),
            (2 * PATH_TEXTURE_GRANULARITY_PX, PATH_TEXTURE_GRANULARITY_PX)
        );

        for _ in 0..PATH_TEXTURE_IDLE_FRAMES {
            renderer.render_scene(&Scene::default(), frame)?;
        }
        assert!(renderer.core.resources.path_intermediate_texture.is_none());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_reuses_target_for_same_size() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let target_texture = |renderer: &WgpuHeadlessRenderer| {
            renderer
                .render_target
                .as_ref()
                .map(|target| target.texture.clone())
        };

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        let first = target_texture(&renderer);
        assert!(first.is_some());

        renderer.render_scene(&Scene::default(), device_size(16, 16))?;
        assert_eq!(target_texture(&renderer), first);

        renderer.render_scene(&Scene::default(), device_size(16, 17))?;
        assert_ne!(target_texture(&renderer), first);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn headless_renderer_rejects_invalid_sizes() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let too_large = renderer.core.max_texture_size as i32 + 1;

        for size in [
            device_size(0, 8),
            device_size(8, 0),
            device_size(-1, 8),
            device_size(too_large, 8),
        ] {
            assert!(
                renderer.render_scene(&Scene::default(), size).is_err(),
                "{size:?} should be rejected"
            );
            assert!(
                renderer
                    .render_scene_to_image(&Scene::default(), size)
                    .is_err(),
                "{size:?} should be rejected"
            );
        }

        // Rejection must leave the renderer usable.
        let image = renderer.render_scene_to_image(&Scene::default(), device_size(4, 4))?;
        assert_eq!(image.dimensions(), (4, 4));
        Ok(())
    }

    #[test]
    fn transition_shader_is_valid_wgsl() {
        // Mandara patch 16: its own module, uniforms only (WebGL2 can run it).
        assert!(!crate::transition::TRANSITION_SHADER.contains("var<storage"));
        validate_wgsl(crate::transition::TRANSITION_SHADER, naga::valid::Capabilities::empty());
        validate_wgsl(&crate::compatibility::transition_shader(true), naga::valid::Capabilities::empty());
    }

    #[test]
    fn pane_shader_is_valid_wgsl() {
        // Mandara patch 35: uniforms only, so WebGL2 can run it as it is.
        assert!(!crate::pane::PANE_SHADER.contains("var<storage"));
        validate_wgsl(crate::pane::PANE_SHADER, naga::valid::Capabilities::empty());
    }

    /// An image whose red grows from left to right and green downwards.
    #[cfg(target_os = "linux")]
    fn ramp_image(renderer: &mut WgpuHeadlessRenderer, id: usize, (w, h): (i32, i32)) -> anyhow::Result<gpui::AtlasTile> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        let bytes: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| [0, (y * 255 / (h - 1)) as u8, (x * 255 / (w - 1)) as u8, 255])).collect();
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 });
        renderer
            .core
            .atlas
            .get_or_insert_with(key, &mut || Ok(Some((device_size(w, h), std::borrow::Cow::Borrowed(&bytes)))))?
            .ok_or_else(|| anyhow::anyhow!("no tile"))
    }

    #[cfg(target_os = "linux")]
    fn pane_shape(x: f32, y: f32, w: f32, h: f32, radius: f32) -> gpui::PaneShape<ScaledPixels> {
        gpui::PaneShape { bounds: solid_quad(x, y, w, h, gpui::red()).bounds, corner_radii: gpui::Corners::all(radius.into()), tint: [0.0; 4], opacity: 1.0 }
    }

    /// Clear glass over all of a 96 × 64 picture: no bend, light or colour.
    #[cfg(target_os = "linux")]
    fn clear_pane(picture: gpui::AtlasTile) -> gpui::PaneParams {
        gpui::PaneParams {
            shapes: (0, 0),
            picture,
            size: [96, 64],
            area: solid_quad(0.0, 0.0, 96.0, 64.0, gpui::red()).bounds,
            outside: [0.0; 4],
            edge: 12.0.into(),
            bend: 0.0.into(),
            merge: 0.0.into(),
            dispersion: 0.0,
            light: 0.0,
            shade: 0.0,
            haze: 0.0,
            levels: [0.0; 2],
            band: gpui::GlassBand::CLEAR,
            scale: 1.0,
        }
    }

    #[cfg(target_os = "linux")]
    fn draw_pane(renderer: &mut WgpuHeadlessRenderer, params: gpui::PaneParams, shapes: &[gpui::PaneShape<ScaledPixels>]) -> anyhow::Result<image::RgbaImage> {
        let whole = solid_quad(0.0, 0.0, 96.0, 64.0, gpui::red()).bounds;
        let mut scene = Scene::default();
        scene.insert_pane(whole, ContentMask::rect(whole), params, shapes.iter().copied());
        scene.finish();
        renderer.render_scene_to_image(&scene, device_size(96, 64))
    }

    /// Mandara patch 35: glass that doesn't bend shows the picture as it
    /// lies; bending moves the rim's pixels towards the middle and leaves the
    /// flat alone; corners are cut and nothing is drawn beside the shape.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_pane_bends_only_its_rim() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let picture = ramp_image(&mut renderer, 1, (96, 64))?;
        let shapes = [pane_shape(8.0, 8.0, 80.0, 48.0, 14.0)];
        let flat = draw_pane(&mut renderer, clear_pane(picture), &shapes)?;
        for (x, y) in [(10, 32), (48, 9), (48, 32), (86, 32), (48, 54)] {
            let expected = [(x * 255 / 95) as u8, (y * 255 / 63) as u8, 0, 255];
            assert_pixel(&flat, x, y, expected);
        }
        for (x, y) in [(2, 32), (8, 8), (87, 55), (48, 60)] {
            assert_pixel(&flat, x, y, BLACK);
        }
        let bent = draw_pane(&mut renderer, gpui::PaneParams { bend: 16.0.into(), ..clear_pane(picture) }, &shapes)?;
        assert_eq!(bent.get_pixel(48, 32), flat.get_pixel(48, 32), "the flat middle is a plain window");
        let red = |image: &image::RgbaImage, x: u32| i32::from(image.get_pixel(x, 32).0[0]);
        assert!(red(&bent, 9) > red(&flat, 9) + 15, "the left rim shows what lies further right");
        assert!(red(&bent, 86) < red(&flat, 86) - 15, "and the right rim what lies further left");
        // Colours part only at the rim.
        let split = draw_pane(&mut renderer, gpui::PaneParams { bend: 16.0.into(), dispersion: 0.5, ..clear_pane(picture) }, &shapes)?;
        assert!(red(&split, 9) > red(&bent, 9) + 5);
        assert_eq!(split.get_pixel(48, 32), bent.get_pixel(48, 32));
        Ok(())
    }

    /// Mandara patch 35: two shapes near one another join, and don't without
    /// `merge`; every one keeps its colour and opacity.
    #[cfg(target_os = "linux")]
    #[test]
    fn pane_shapes_join_like_drops() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let picture = solid_image(&mut renderer, 1, (96, 64), [0, 0, 255, 255])?;
        let shapes = [pane_shape(8.0, 16.0, 36.0, 32.0, 16.0), pane_shape(50.0, 16.0, 36.0, 32.0, 16.0)];
        let apart = draw_pane(&mut renderer, clear_pane(picture), &shapes)?;
        assert_pixel(&apart, 47, 32, BLACK);
        assert_pixel(&apart, 26, 32, RED);
        let joined = draw_pane(&mut renderer, gpui::PaneParams { merge: 14.0.into(), ..clear_pane(picture) }, &shapes)?;
        assert_pixel(&joined, 47, 32, RED);
        assert_pixel(&joined, 47, 17, BLACK);
        let mut tinted = shapes;
        tinted[0].tint = [0.0, 0.0, 1.0, 1.0];
        tinted[1].opacity = 0.5;
        let tinted = draw_pane(&mut renderer, clear_pane(picture), &tinted)?;
        assert_coloured(&tinted, 26, 32, 2);
        assert!(tinted.get_pixel(68, 32).0[0].abs_diff(128) < 4, "half of it shows");
        Ok(())
    }

    /// Mandara patch 35: beside the picture lies its fill, or its own edge.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_pane_past_its_picture_shows_the_fill() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let picture = solid_image(&mut renderer, 1, (48, 64), [0, 0, 255, 255])?;
        let half = solid_quad(0.0, 0.0, 48.0, 64.0, gpui::red()).bounds;
        let shapes = [pane_shape(0.0, 0.0, 96.0, 64.0, 0.0)];
        let edge = draw_pane(&mut renderer, gpui::PaneParams { area: half, size: [48, 64], ..clear_pane(picture) }, &shapes)?;
        assert_pixel(&edge, 80, 32, RED);
        let filled = draw_pane(&mut renderer, gpui::PaneParams { area: half, size: [48, 64], outside: [0.0, 0.0, 1.0, 1.0], ..clear_pane(picture) }, &shapes)?;
        assert_pixel(&filled, 20, 32, RED);
        assert_pixel(&filled, 80, 32, BLUE);
        Ok(())
    }

    /// Mandara patch 35: the resources exist only while panes are drawn, a
    /// sheet at rest is uploaded once, and one whose picture left the atlas
    /// draws nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn pane_resources_come_and_go() -> anyhow::Result<()> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        assert!(renderer.core.resources.panes.is_none());
        let picture = solid_image(&mut renderer, 1, (96, 64), [0, 0, 255, 255])?;
        let shapes = [pane_shape(8.0, 8.0, 80.0, 48.0, 14.0)];
        draw_pane(&mut renderer, clear_pane(picture), &shapes)?;
        assert!(renderer.core.resources.panes.as_ref().is_some_and(|l| l.slots[0].bands == 1 && l.slots[1].bound.is_none()));
        let age = |renderer: &mut WgpuHeadlessRenderer| {
            if let Some(panes) = renderer.core.resources.panes.as_mut() {
                panes.last_used -= crate::pane::IDLE_RELEASE;
            }
            renderer.core.release_idle();
        };
        // On screen they stay, however long ago they were drawn.
        age(&mut renderer);
        assert!(renderer.core.resources.panes.is_some() && renderer.core.idle_release_in().is_none());
        renderer.core.atlas.remove(&AtlasKey::Image(RenderImageParams { image_id: ImageId(1), frame_index: 0 }));
        let gone = draw_pane(&mut renderer, clear_pane(picture), &shapes)?;
        assert_pixel(&gone, 48, 32, BLACK);
        renderer.render_scene_to_image(&Scene::default(), device_size(96, 64))?;
        assert!(renderer.core.idle_release_in().is_some_and(|left| left <= crate::pane::IDLE_RELEASE));
        age(&mut renderer);
        assert!(renderer.core.resources.panes.is_none());
        Ok(())
    }

    /// Mandara patch 35: a window makes room for as many panes as it draws, in
    /// the frame that needs it, and leaves out those past the most it has.
    #[cfg(target_os = "linux")]
    #[test]
    fn more_panes_than_there_was_room_for_are_all_drawn() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let picture = solid_image(&mut renderer, 1, (96, 64), [0, 0, 255, 255])?;
        let whole = solid_quad(0.0, 0.0, 96.0, 64.0, gpui::red()).bounds;
        let mut draw = |count: usize| {
            let mut scene = Scene::default();
            for i in 0..count {
                let (x, y) = ((i % 48) as f32 * 2.0, (i / 48) as f32 * 4.0);
                scene.insert_pane(whole, ContentMask::rect(whole), clear_pane(picture), [pane_shape(x, y, 2.0, 4.0, 0.0)].into_iter());
            }
            scene.finish();
            let image = renderer.render_scene_to_image(&scene, device_size(96, 64))?;
            let room = renderer.core.resources.panes.as_ref().map_or(0, |panes| panes.slots.len());
            anyhow::Ok((image, room))
        };
        let (image, room) = draw(11)?;
        assert!(room >= 11, "{room}");
        for i in 0..11 {
            assert_pixel(&image, i * 2, 2, RED);
        }
        let (image, room) = draw(crate::pane::MAX_PER_FRAME + 20)?;
        assert_eq!(room, crate::pane::MAX_PER_FRAME);
        assert_pixel(&image, 0, 2, RED);
        assert_pixel(&image, 2 * (255 % 48), 4 * (255 / 48) + 2, RED);
        assert_pixel(&image, 2 * (270 % 48), 4 * (270 / 48) + 2, BLACK);
        Ok(())
    }

    /// A `w × h` BGRA image of one colour, uploaded as image `id`.
    #[cfg(target_os = "linux")]
    fn solid_image(renderer: &mut WgpuHeadlessRenderer, id: usize, (w, h): (i32, i32), bgra: [u8; 4]) -> anyhow::Result<gpui::AtlasTile> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        let bytes = bgra.repeat((w * h) as usize);
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 });
        renderer
            .core
            .atlas
            .get_or_insert_with(key, &mut || Ok(Some((device_size(w, h), std::borrow::Cow::Borrowed(&bytes)))))?
            .ok_or_else(|| anyhow::anyhow!("no tile"))
    }

    #[cfg(target_os = "linux")]
    fn transition(from: gpui::AtlasTile, to: gpui::AtlasTile, kind: u32, progress: f32, (w, h): (f32, f32)) -> gpui::TransitionSprite {
        let bounds = solid_quad(0.0, 0.0, w, h, gpui::red()).bounds;
        gpui::TransitionSprite {
            order: 0,
            pad: 0,
            bounds,
            content_mask: ContentMask::rect(bounds),
            from,
            to,
            aux: to,
            params: gpui::TransitionParams {
                kind,
                progress,
                time: progress * 2.0,
                origin: [0.5, 0.5],
                focus: [0.5, 0.5],
                seed: 11,
                intensity: 1.0,
                scale: 1.0,
                line_width: 2.0,
                line: [1.0, 1.0, 1.0, 1.0],
                glow: [1.0, 0.6, 0.2, 1.0],
                wash: [0.0, 0.0, 0.0, 0.5],
                draw_share: 0.5,
                fill_style: 1,
                draw_order: 1,
                grid: [8, 5],
                ..Default::default()
            },
        }
    }

    /// Mandara patch 16: every kind shows exactly the old image at 0 and the
    /// new one at 1, mixes them in between, and the transition's GPU
    /// resources exist only while frames draw one.
    #[cfg(target_os = "linux")]
    #[test]
    fn transitions_start_on_the_old_image_and_end_on_the_new_one() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let size = (96, 54);
        // BGRA bytes: red and blue.
        let from = solid_image(&mut renderer, 1, size, [0, 0, 255, 255])?;
        let to = solid_image(&mut renderer, 2, size, [255, 0, 0, 255])?;
        assert!(renderer.core.resources.transitions.is_none(), "nothing before the first transition");
        for kind in gpui::TRANSITION_KIND_FADE..=gpui::TRANSITION_KIND_SKETCH {
            for (progress, expected) in [(0.0, RED), (1.0, BLUE)] {
                let mut scene = Scene::default();
                scene.insert_primitive(transition(from, to, kind, progress, (96.0, 54.0)));
                scene.finish();
                let image = renderer.render_scene_to_image(&scene, device_size(size.0, size.1))?;
                for (x, y) in [(1, 1), (48, 27), (94, 52), (10, 40)] {
                    let actual = image.get_pixel(x, y).0;
                    assert!(actual.iter().zip(expected).all(|(a, e)| a.abs_diff(e) <= 3), "kind {kind} at {progress}: pixel ({x}, {y}) was {actual:?}, expected {expected:?}");
                }
            }
            let mut scene = Scene::default();
            scene.insert_primitive(transition(from, to, kind, 0.7, (96.0, 54.0)));
            scene.finish();
            let image = renderer.render_scene_to_image(&scene, device_size(size.0, size.1))?;
            assert!(image.pixels().all(|p| p.0[3] == 255), "kind {kind}: the output is opaque");
            let changed = image.pixels().filter(|p| p.0[2] > 40).count();
            assert!(changed > 0, "kind {kind}: something of the new image shows at 70 %");
        }
        assert!(renderer.core.resources.transitions.is_some());
        // Mandara patch 21: path textures coming and going leave them alone.
        renderer.core.resources.invalidate_intermediate_textures();
        assert!(renderer.core.resources.transitions.is_some(), "kept across path texture changes");
        // A frame without transitions keeps them for a moment, then frees them.
        renderer.render_scene_to_image(&Scene::default(), device_size(8, 8))?;
        assert!(renderer.core.resources.transitions.is_some());
        if let Some(t) = renderer.core.resources.transitions.as_mut() {
            t.last_used -= crate::transition::IDLE_RELEASE;
        }
        renderer.render_scene_to_image(&Scene::default(), device_size(8, 8))?;
        assert!(renderer.core.resources.transitions.is_none(), "released after the idle period");
        Ok(())
    }

    /// Mandara patch 20: idle transition resources are released by
    /// `release_idle_resources`, without another frame.
    #[cfg(target_os = "linux")]
    #[test]
    fn idle_transition_resources_are_released_without_a_frame() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let from = solid_image(&mut renderer, 1, (8, 8), [0, 0, 255, 255])?;
        let to = solid_image(&mut renderer, 2, (8, 8), [255, 0, 0, 255])?;
        assert!(renderer.core.idle_release_in().is_none(), "nothing to release yet");
        let mut scene = Scene::default();
        scene.insert_primitive(transition(from, to, gpui::TRANSITION_KIND_FADE, 0.5, (8.0, 8.0)));
        scene.finish();
        renderer.render_scene_to_image(&scene, device_size(8, 8))?;
        assert!(renderer.core.idle_release_in().is_some_and(|left| left <= crate::transition::IDLE_RELEASE));
        renderer.core.release_idle();
        assert!(renderer.core.resources.transitions.is_some(), "not idle long enough yet");
        if let Some(t) = renderer.core.resources.transitions.as_mut() {
            t.last_used -= crate::transition::IDLE_RELEASE;
        }
        assert_eq!(renderer.core.idle_release_in(), Some(std::time::Duration::ZERO));
        renderer.core.release_idle();
        assert!(renderer.core.resources.transitions.is_none());
        assert!(renderer.core.idle_release_in().is_none());
        Ok(())
    }

    #[test]
    fn lens_shader_is_valid_wgsl() {
        assert!(!crate::lens::LENS_SHADER.contains("var<storage"));
        validate_wgsl(crate::lens::LENS_SHADER, naga::valid::Capabilities::empty());
    }

    /// Glass over `(x, y, w, h)` that changes nothing until told to.
    #[cfg(target_os = "linux")]
    fn clear_lens((x, y, w, h): (f32, f32, f32, f32), radius: f32) -> gpui::Lens {
        gpui::Lens {
            bounds: gpui::Bounds { origin: gpui::point(gpui::px(x), gpui::px(y)), size: gpui::size(gpui::px(w), gpui::px(h)) },
            corner_radii: gpui::Corners::all(gpui::px(radius)),
            drop: None,
            tint: gpui::transparent_black(),
            optics: gpui::LensOptics {
                edge: gpui::px(12.0),
                bend: gpui::px(0.0),
                merge: gpui::px(0.0),
                blur: gpui::px(0.0),
                dispersion: 0.0,
                light: 0.0,
                shade: 0.0,
                band: gpui::GlassBand::CLEAR,
                magnify: 1.0,
            },
            snap: true,
        }
    }

    /// A red half and a blue half, `split` px from the left, then `lenses`.
    #[cfg(target_os = "linux")]
    fn draw_lenses(renderer: &mut WgpuHeadlessRenderer, split: f32, lenses: &[gpui::Lens]) -> anyhow::Result<image::RgbaImage> {
        let whole = solid_quad(0.0, 0.0, 96.0, 64.0, gpui::red()).bounds;
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0.0, 0.0, split, 64.0, gpui::red()));
        scene.insert_primitive(solid_quad(split, 0.0, 96.0 - split, 64.0, gpui::blue()));
        for lens in lenses {
            scene.insert_primitive(gpui::LensSprite::new(lens, ContentMask::rect(whole), 1.0, 1.0));
        }
        scene.finish();
        renderer.render_scene_to_image(&scene, device_size(96, 64))
    }

    /// Mandara patch 35: clear glass changes nothing; its rim shows what lies
    /// further in, and the flat middle what lies there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_lens_bends_what_is_under_its_rim() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let plain = draw_lenses(&mut renderer, 16.0, &[])?;
        let clear = clear_lens((10.0, 8.0, 70.0, 48.0), 14.0);
        assert_eq!(draw_lenses(&mut renderer, 16.0, &[clear])?, plain, "clear glass is invisible");
        let mut bent = clear;
        bent.optics.bend = gpui::px(14.0);
        let image = draw_lenses(&mut renderer, 16.0, &[bent])?;
        assert_pixel(&plain, 11, 32, RED);
        assert_pixel(&image, 11, 32, BLUE);
        assert_pixel(&image, 9, 32, RED);
        assert_pixel(&image, 48, 32, BLUE);
        // The middle magnifies.
        let mut close = clear;
        close.optics.magnify = 4.0;
        // (45 is its middle: 15 px beside that lies what was under 4 px.)
        assert_pixel(&draw_lenses(&mut renderer, 40.0, &[])?, 30, 32, RED);
        assert_pixel(&draw_lenses(&mut renderer, 40.0, &[close])?, 30, 32, BLUE);
        Ok(())
    }

    /// Mandara patch 35: a lens over another shows it as it looks, and both
    /// keep their colour; two drops near one another join.
    #[cfg(target_os = "linux")]
    #[test]
    fn lenses_stack_and_drops_join() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let green = gpui::hsla(120.0 / 360.0, 1.0, 0.5, 1.0);
        let below = gpui::Lens { tint: green, ..clear_lens((8.0, 8.0, 60.0, 40.0), 0.0) };
        let image = draw_lenses(&mut renderer, 48.0, &[below, clear_lens((20.0, 20.0, 70.0, 20.0), 6.0)])?;
        assert_coloured(&image, 40, 30, 1);
        assert_pixel(&image, 80, 30, BLUE);
        let mut drops = gpui::Lens { tint: green, ..clear_lens((8.0, 16.0, 36.0, 32.0), 16.0) };
        drops.drop = Some((gpui::Bounds { origin: gpui::point(gpui::px(50.0), gpui::px(16.0)), size: gpui::size(gpui::px(36.0), gpui::px(32.0)) }, gpui::px(16.0)));
        let apart = draw_lenses(&mut renderer, 0.0, &[drops])?;
        assert_pixel(&apart, 47, 32, BLUE);
        assert_coloured(&apart, 68, 32, 1);
        drops.optics.merge = gpui::px(14.0);
        let joined = draw_lenses(&mut renderer, 0.0, &[drops])?;
        assert!(joined.get_pixel(47, 32).0[1] > 180, "glass between them");
        assert_pixel(&joined, 47, 17, BLUE);
        Ok(())
    }

    /// Mandara patch 35: frosted glass blends its surroundings smoothly and
    /// never takes in what lies under another lens.
    #[cfg(target_os = "linux")]
    #[test]
    fn frosted_glass_softens_only_its_own() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let frosted = |area| {
            let mut lens = clear_lens(area, 4.0);
            lens.optics.blur = gpui::px(4.0);
            lens
        };
        let image = draw_lenses(&mut renderer, 48.0, &[frosted((8.0, 4.0, 80.0, 24.0)), frosted((4.0, 36.0, 24.0, 24.0)), frosted((68.0, 36.0, 24.0, 24.0))])?;
        let red = |x: u32| i32::from(image.get_pixel(x, 16).0[0]);
        assert!((96..160).contains(&red(48)), "half and half at the seam: {}", red(48));
        assert!((20..84).all(|x| red(x + 1) <= red(x) + 2 && red(x) - red(x + 1) < 40), "no steps");
        assert!(red(12) > 250 && red(84) < 5);
        assert_pixel(&image, 16, 48, RED);
        assert_pixel(&image, 80, 48, BLUE);
        Ok(())
    }

    /// Mandara patch 35: frosted glass shows nothing but what was copied, up
    /// to edges that end within a pixel of its smaller copies, also after
    /// another lens used the same place.
    #[cfg(target_os = "linux")]
    #[test]
    fn frosted_glass_takes_in_nothing_from_beyond_its_copy() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        for (w, h) in [(31.0, 23.0), (37.0, 29.0), (43.0, 33.0)] {
            for blur in [2.0, 5.0, 11.0] {
                let mut lens = clear_lens((96.0 - w, 64.0 - h, w, h), 0.0);
                lens.optics.blur = gpui::px(blur);
                // All blue before, all red now.
                draw_lenses(&mut renderer, 0.0, &[clear_lens((0.0, 0.0, 96.0, 64.0), 0.0), lens])?;
                let image = draw_lenses(&mut renderer, 96.0, &[lens])?;
                for (x, y, pixel) in image.enumerate_pixels() {
                    assert!(pixel.0.iter().zip(RED).all(|(a, b)| a.abs_diff(b) <= 1), "{w}x{h} blur {blur}: {pixel:?} at {x} {y}");
                }
            }
        }
        Ok(())
    }

    /// Mandara patch 41: a window too narrow for the softest copies still
    /// shows each pane only what lies under it.
    #[cfg(target_os = "linux")]
    #[test]
    fn frosted_glass_in_a_narrow_window_takes_in_nothing_of_another() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let whole = solid_quad(0.0, 0.0, 8.0, 128.0, gpui::red()).bounds;
        for blur in [3.0, 6.5, 11.0] {
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(0.0, 0.0, 8.0, 64.0, gpui::blue()));
            scene.insert_primitive(solid_quad(0.0, 64.0, 8.0, 64.0, gpui::red()));
            for y in [0.0, 108.0] {
                let mut lens = clear_lens((0.0, y, 8.0, 20.0), 0.0);
                lens.optics.blur = gpui::px(blur);
                scene.insert_primitive(gpui::LensSprite::new(&lens, ContentMask::rect(whole), 1.0, 1.0));
            }
            scene.finish();
            let image = renderer.render_scene_to_image(&scene, device_size(8, 128))?;
            for (x, y, pixel) in image.enumerate_pixels() {
                let own = if y < 64 { BLUE } else { RED };
                assert!(pixel.0.iter().zip(own).all(|(a, b)| a.abs_diff(b) <= 1), "blur {blur}: {pixel:?} at {x} {y}");
            }
        }
        Ok(())
    }

    /// Mandara patch 41: light glass keeps the strongest colour as bright as
    /// its band says, and dark glass as dark.
    #[cfg(target_os = "linux")]
    #[test]
    fn glass_holds_strong_colours_in_its_band() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let luminance = |rgb: [f32; 3]| {
            let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
        };
        for (low, high) in [(0.76, 1.0), (0.0, 0.42)] {
            let mut lens = clear_lens((0.0, 0.0, 96.0, 64.0), 0.0);
            lens.optics.band = gpui::GlassBand { low, high, shoulder: 3.5, colour: 1.2 };
            let image = draw_lenses(&mut renderer, 48.0, &[lens])?;
            for x in [20, 76] {
                let [r, g, b, _] = image.get_pixel(x, 32).0;
                let shown = luminance([r, g, b].map(|c| f32::from(c) / 255.0));
                if low > 0.0 {
                    assert!(shown >= luminance([low; 3]) - 0.01, "{:?} is too dark", [r, g, b]);
                } else {
                    assert!(shown <= luminance([high; 3]) + 0.01, "{:?} is too bright", [r, g, b]);
                }
            }
        }
        Ok(())
    }

    /// Mandara patch 41: where two drops join, glass lies beside both; it is
    /// drawn also where only that shows.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_fillet_shows_where_the_drops_are_cut_off() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let green = gpui::hsla(120.0 / 360.0, 1.0, 0.5, 1.0);
        let mut lens = gpui::Lens { tint: green, ..clear_lens((0.0, 10.0, 10.0, 10.0), 5.0) };
        lens.drop = Some((gpui::Bounds { origin: gpui::point(gpui::px(10.0), gpui::px(10.0)), size: gpui::size(gpui::px(10.0), gpui::px(10.0)) }, gpui::px(5.0)));
        lens.optics.merge = gpui::px(12.0);
        let mut image = |cut: f32| {
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(0.0, 0.0, 96.0, 64.0, gpui::blue()));
            scene.insert_primitive(gpui::LensSprite::new(&lens, ContentMask::rect(solid_quad(0.0, 0.0, 96.0, cut, green).bounds), 1.0, 1.0));
            scene.finish();
            renderer.render_scene_to_image(&scene, device_size(96, 64))
        };
        let (whole, cut) = (image(64.0)?, image(10.0)?);
        assert!(whole.get_pixel(10, 9).0[1] > 20, "the fillet reaches there: {:?}", whole.get_pixel(10, 9));
        assert_eq!(cut.get_pixel(10, 9), whole.get_pixel(10, 9));
        Ok(())
    }

    /// Mandara patch 35: glass over a see-through part of the window stays
    /// see-through but for its colour; without access to the frame the
    /// colour and light are blended instead, the same there.
    #[cfg(target_os = "linux")]
    #[test]
    fn glass_over_nothing_keeps_it_see_through() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let mut lens = clear_lens((8.0, 8.0, 80.0, 48.0), 14.0);
        (lens.tint, lens.optics.light, lens.optics.shade) = (gpui::white().opacity(0.25), 0.8, 0.5);
        let mut scene = Scene::default();
        let whole = solid_quad(0.0, 0.0, 96.0, 64.0, gpui::red()).bounds;
        scene.insert_primitive(gpui::LensSprite::new(&lens, ContentMask::rect(whole), 1.0, 1.0));
        scene.finish();
        let size = device_size(96, 64);
        let mut images = Vec::new();
        for copies in [true, false] {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | if copies { wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() };
            let target = renderer.core.resources.device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width: 96, height: 64, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: renderer.core.target_format,
                usage,
                view_formats: &[],
            });
            let view = target.create_view(&Default::default());
            renderer.core.render_frame(&scene, &target, &view, size, true, wgpu::Color::TRANSPARENT)?;
            renderer.check_gpu_errors()?;
            if copies {
                renderer.render_target = Some(HeadlessRenderTarget { view, texture: target });
                images.push(renderer.read_image()?);
            } else {
                assert!(renderer.core.resources.lenses.as_ref().is_some_and(|l| l.under_size().is_none()));
            }
        }
        // Over a picture, glass that bends nothing looks as if it had
        // looked: only the way there differs.
        let light = |magnify| {
            let mut lens = lens;
            lens.optics.magnify = magnify;
            lens
        };
        let (plain, looked) = (draw_lenses(&mut renderer, 48.0, &[light(1.0)])?, draw_lenses(&mut renderer, 48.0, &[light(1.0001)])?);
        for (a, b) in plain.pixels().zip(looked.pixels()) {
            assert!(a.0.iter().zip(b.0).all(|(a, b)| a.abs_diff(b) <= 40), "only its light takes on other colours: {a:?} {b:?}");
        }
        let alpha = images[0].get_pixel(48, 32).0[3];
        assert!(alpha.abs_diff(64) <= 1, "a quarter covered: {alpha}");
        assert_eq!(images[0].get_pixel(2, 2).0, [0; 4]);
        Ok(())
    }

    /// Mandara patch 35: the copy is as small as the glass, is reused, and
    /// goes before the pipelines do.
    #[cfg(target_os = "linux")]
    #[test]
    fn lens_resources_come_and_go() -> anyhow::Result<()> {
        let mut renderer = WgpuHeadlessRenderer::new()?;
        draw_lenses(&mut renderer, 48.0, &[])?;
        assert!(renderer.core.resources.lenses.is_none());
        let mut lens = clear_lens((8.0, 8.0, 80.0, 48.0), 14.0);
        draw_lenses(&mut renderer, 48.0, &[lens])?;
        assert!(renderer.core.resources.lenses.as_ref().is_some_and(|l| l.under_size().is_none()), "light alone copies nothing");
        lens.optics.bend = gpui::px(6.0);
        draw_lenses(&mut renderer, 48.0, &[lens])?;
        let under = |renderer: &WgpuHeadlessRenderer| renderer.core.resources.lenses.as_ref().and_then(|l| l.under_size());
        assert_eq!(under(&renderer), Some([128, 128, 1]), "one size until something is frosted");
        lens.optics.blur = gpui::px(3.0);
        draw_lenses(&mut renderer, 48.0, &[lens])?;
        assert_eq!(under(&renderer), Some([128, 128, 5]));
        let age = |renderer: &mut WgpuHeadlessRenderer, by| {
            if let Some(lenses) = renderer.core.resources.lenses.as_mut() {
                lenses.last_used -= by;
                lenses.copied_at -= by;
            }
            renderer.core.release_idle();
        };
        assert!(renderer.core.idle_release_in().is_some_and(|left| left <= crate::lens::IDLE_RELEASE));
        // Glass that stopped bending keeps its buffers.
        if let Some(lenses) = renderer.core.resources.lenses.as_mut() {
            lenses.copied_at -= crate::lens::IDLE_RELEASE;
        }
        renderer.core.release_idle();
        assert!(under(&renderer).is_none() && renderer.core.resources.lenses.is_some());
        draw_lenses(&mut renderer, 48.0, &[lens])?;
        assert!(under(&renderer).is_some(), "made again when needed");
        age(&mut renderer, crate::lens::IDLE_RELEASE);
        assert!(renderer.core.resources.lenses.is_none());
        Ok(())
    }

    /// A picture with its smaller sizes, as `mandara-glass` makes them.
    #[cfg(target_os = "linux")]
    fn sized_picture(renderer: &mut WgpuHeadlessRenderer, id: usize, picture: &image::RgbaImage) -> anyhow::Result<gpui::AtlasTile> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        let size = [picture.width(), picture.height()];
        let [w, h] = gpui::pane_image_size(size);
        let mut all = image::RgbaImage::new(w, h);
        for level in 0..gpui::PANE_LEVELS {
            let [x, y, w, h] = gpui::pane_level(size, level);
            image::imageops::replace(&mut all, &image::imageops::resize(picture, w, h, image::imageops::FilterType::Triangle), x.into(), y.into());
        }
        for pixel in all.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 });
        renderer
            .core
            .atlas
            .get_or_insert_with(key, &mut || Ok(Some((device_size(w as i32, h as i32), std::borrow::Cow::Borrowed(all.as_raw())))))?
            .ok_or_else(|| anyhow::anyhow!("no tile"))
    }

    /// Draws sample surfaces and controls over the picture `LENS_PICTURE` to
    /// `LENS_SHEET` (a PNG), to look at. `LENS_LIGHT`: light glass.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "writes a picture to look at"]
    fn lens_sheet() -> anyhow::Result<()> {
        let (Some(path), Some(picture)) = (std::env::var_os("LENS_SHEET"), std::env::var_os("LENS_PICTURE")) else {
            return Ok(());
        };
        let light = std::env::var_os("LENS_LIGHT").is_some();
        let value = |name: &str, or: f32| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let (w, h, s) = (720.0, 450.0, 2.0);
        let picture = image::open(picture)?.resize_to_fill(900, 562, image::imageops::FilterType::Triangle).into_rgba8();
        let tile = sized_picture(&mut renderer, 1, &picture)?;
        let whole = solid_quad(0.0, 0.0, w * s, h * s, gpui::red()).bounds;
        let mask = ContentMask::rect(whole);
        let mut scene = Scene::default();
        let band = |high: f32| if light { gpui::GlassBand { low: 0.55, high: 1.0, shoulder: 3.5, colour: 1.2 } } else { gpui::GlassBand { low: 0.0, high, shoulder: 3.5, colour: 1.2 } };
        let pane = |edge: f32, bend: f32, haze: f32, band: gpui::GlassBand| gpui::PaneParams {
            shapes: (0, 0),
            picture: tile,
            size: [900, 562],
            area: whole,
            outside: [0.0; 4],
            edge: (edge * s).into(),
            bend: (bend * s).into(),
            merge: (14.0 * s).into(),
            dispersion: value("DISPERSION", 0.1),
            light: value("LIGHT", 0.75),
            shade: 0.7,
            haze,
            levels: [value("CLEAR", 0.5), value("HAZE", 4.7)],
            band,
            scale: s,
        };
        let shape = |x: f32, y: f32, w: f32, h: f32, r: f32| gpui::PaneShape { bounds: solid_quad(x * s, y * s, w * s, h * s, gpui::red()).bounds, corner_radii: gpui::Corners::all((r * s).into()), tint: if light { [1.0, 1.0, 1.0, 0.10] } else { [0.05, 0.06, 0.09, 0.12] }, opacity: 1.0 };
        let clear = gpui::PaneParams { bend: 0.0.into(), edge: 0.01.into(), merge: 0.0.into(), dispersion: 0.0, light: 0.0, shade: 0.0, haze: 0.0, levels: [0.0; 2], ..pane(1.0, 0.0, 0.0, gpui::GlassBand::CLEAR) };
        scene.insert_pane(whole, mask, clear, [gpui::PaneShape { tint: [0.0; 4], ..shape(0.0, 0.0, w, h, 0.0) }]);
        let shadow = |scene: &mut Scene, x: f32, y: f32, w: f32, h: f32, r: f32| {
            let bounds = solid_quad(x * s, (y + 8.0) * s, w * s, h * s, gpui::red()).bounds;
            scene.insert_primitive(gpui::Shadow { order: 0, blur_radius: (26.0 * s).into(), bounds, corner_radii: gpui::Corners::all((r * s).into()), content_mask: mask, color: gpui::black().opacity(0.30), element_bounds: bounds, element_corner_radii: gpui::Corners::all((r * s).into()), inset: 0, pad: 0 });
        };
        // A bar with the panel it opened, a sidebar, a dock and a clear card.
        shadow(&mut scene, 190.0, 50.0, 250.0, 300.0, 22.0);
        scene.insert_pane(whole, mask, pane(13.0, 27.0, value("FROST", 0.86), band(value("HIGH", 0.46))), [shape(12.0, 10.0, 696.0, 34.0, 17.0), shape(190.0, 50.0, 250.0, 300.0, 22.0)]);
        shadow(&mut scene, 12.0, 60.0, 160.0, 310.0, 20.0);
        scene.insert_pane(whole, mask, pane(14.0, 30.0, 0.9, band(0.46)), [shape(12.0, 60.0, 160.0, 310.0, 20.0)]);
        shadow(&mut scene, 210.0, 388.0, 300.0, 50.0, 18.0);
        scene.insert_pane(whole, mask, pane(13.0, 28.0, 0.75, band(0.5)), [shape(210.0, 388.0, 300.0, 50.0, 18.0)]);
        shadow(&mut scene, 470.0, 70.0, 230.0, 110.0, 24.0);
        scene.insert_pane(whole, mask, pane(18.0, 34.0, 0.0, gpui::GlassBand { low: 0.0, high: 1.0, shoulder: 0.0, colour: 1.1 }), [gpui::PaneShape { tint: [0.0; 4], ..shape(470.0, 70.0, 230.0, 110.0, 24.0) }]);
        let ink = |l: f32, a: f32| gpui::hsla(0.6, 0.05, if light { 1.0 - l } else { l }, a);
        let quad = |scene: &mut Scene, (x, y, w, h): (f32, f32, f32, f32), r: f32, colour: gpui::Hsla| {
            let mut quad = solid_quad(x * s, y * s, w * s, h * s, colour);
            quad.corner_radii = gpui::Corners::all((r * s).into());
            quad.content_mask = mask;
            scene.insert_primitive(quad);
        };
        let glass = |area: (f32, f32, f32, f32), r: f32, tint: gpui::Hsla| {
            let mut lens = clear_lens(area, r);
            let edge = (area.2.min(area.3) * 0.38).clamp(4.0, 14.0);
            lens.tint = tint;
            lens.optics = gpui::LensOptics { edge: gpui::px(edge), bend: gpui::px(edge * 2.0), merge: gpui::px(14.0), blur: gpui::px(2.0), dispersion: 0.1, light: 0.75, shade: 0.7, band: gpui::GlassBand::CLEAR, magnify: 1.0 };
            lens
        };
        let put = |scene: &mut Scene, lens: gpui::Lens| scene.insert_primitive(gpui::LensSprite::new(&lens, mask, 1.0, s));
        let milk = |a: f32| if light { gpui::white().opacity(a * 2.2) } else { gpui::white().opacity(a) };
        for i in 0..7 {
            let y = 78.0 + 34.0 * i as f32;
            if i == 1 {
                quad(&mut scene, (20.0, y - 9.0, 144.0, 30.0), 10.0, ink(1.0, 0.13));
            }
            quad(&mut scene, (30.0, y, 12.0, 12.0), 4.0, gpui::hsla(0.58, 0.9, 0.6, 1.0));
            quad(&mut scene, (50.0, y + 3.0, 50.0 + 11.0 * (i % 4) as f32, 6.0), 2.0, ink(0.95, 0.92));
        }
        // A card with rows, a slider and a switch.
        quad(&mut scene, (204.0, 66.0, 222.0, 110.0), 14.0, ink(1.0, 0.08));
        for i in 0..3 {
            quad(&mut scene, (218.0, 82.0 + 32.0 * i as f32, 80.0, 7.0), 2.0, ink(0.95, 0.92));
            quad(&mut scene, (218.0, 94.0 + 32.0 * i as f32, 52.0, 5.0), 2.0, ink(0.9, 0.55));
        }
        quad(&mut scene, (218.0, 200.0, 194.0, 6.0), 3.0, ink(1.0, 0.22));
        quad(&mut scene, (218.0, 200.0, 110.0, 6.0), 3.0, gpui::hsla(0.58, 0.9, 0.58, 1.0));
        put(&mut scene, { let mut lens = glass((306.0, 190.0, 40.0, 26.0), 13.0, milk(0.05)); lens.optics.blur = gpui::px(0.0); lens.optics.magnify = 1.2; lens });
        put(&mut scene, glass((204.0, 236.0, 105.0, 34.0), 17.0, milk(0.10)));
        put(&mut scene, glass((321.0, 236.0, 105.0, 34.0), 17.0, gpui::hsla(0.58, 0.95, 0.52, 0.8)));
        put(&mut scene, glass((204.0, 284.0, 222.0, 34.0), 17.0, ink(0.0, 0.16)));
        put(&mut scene, glass((207.0, 287.0, 74.0, 28.0), 14.0, milk(0.16)));
        for (x, y, w) in [(236.0, 250.0, 42.0), (353.0, 250.0, 42.0), (226.0, 298.0, 36.0), (298.0, 298.0, 36.0), (370.0, 298.0, 36.0), (28.0, 24.0, 60.0), (330.0, 24.0, 62.0), (632.0, 24.0, 60.0)] {
            quad(&mut scene, (x, y, w, 6.0), 2.0, ink(1.0, 0.95));
        }
        // Round buttons over the bare picture, and two drops about to join.
        for i in 0..3 {
            let (x, r) = (490.0 + 62.0 * i as f32, 24.0);
            put(&mut scene, glass((x, 220.0, 48.0, 48.0), r, if i == 2 { gpui::hsla(0.97, 0.9, 0.55, 0.7) } else { milk(0.06) }));
        }
        let mut drops = glass((490.0, 300.0, 80.0, 40.0), 20.0, milk(0.05));
        drops.optics.blur = gpui::px(0.0);
        drops.drop = Some((gpui::Bounds { origin: gpui::point(gpui::px(576.0), gpui::px(300.0)), size: gpui::size(gpui::px(70.0), gpui::px(40.0)) }, gpui::px(20.0)));
        put(&mut scene, drops);
        for i in 0..6 {
            quad(&mut scene, (226.0 + 46.0 * i as f32, 396.0, 34.0, 34.0), 9.0, gpui::hsla(i as f32 / 6.0, 0.7, 0.55, 1.0));
        }
        scene.finish();
        renderer.render_scene_to_image(&scene, device_size((w * s) as i32, (h * s) as i32))?.save(path)?;
        Ok(())
    }

    /// Mandara patch 16: a transition whose texture the atlas no longer has
    /// is skipped (the frame still renders).
    #[cfg(target_os = "linux")]
    #[test]
    fn transitions_skip_released_textures() -> anyhow::Result<()> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let from = solid_image(&mut renderer, 1, (8, 8), [0, 0, 255, 255])?;
        let to = solid_image(&mut renderer, 2, (8, 8), [255, 0, 0, 255])?;
        // Both share one atlas texture: it goes with the second.
        for id in [1, 2] {
            renderer.core.atlas.remove(&AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 }));
        }
        let mut scene = Scene::default();
        scene.insert_primitive(transition(from, to, gpui::TRANSITION_KIND_FADE, 0.5, (8.0, 8.0)));
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(8, 8))?;
        assert_pixel(&image, 4, 4, BLACK);
        Ok(())
    }

    /// Mandara patch 15, re-checked: an image drawn through a small clip
    /// fills exactly the clip and samples the same texels as unclipped.
    #[cfg(target_os = "linux")]
    #[test]
    fn poly_sprites_rasterize_only_their_clip() -> anyhow::Result<()> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        // Left half red, right half blue (BGRA).
        let (w, h) = (16, 8);
        let mut bytes = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..h {
            for x in 0..w {
                bytes.extend_from_slice(if x < w / 2 { &[0, 0, 255, 255] } else { &[255, 0, 0, 255] });
            }
        }
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(9), frame_index: 0 });
        let tile = renderer.core.atlas.get_or_insert_with(key, &mut || Ok(Some((device_size(w, h), std::borrow::Cow::Borrowed(&bytes)))))?.unwrap();
        let bounds = solid_quad(0.0, 0.0, 64.0, 32.0, gpui::red()).bounds;
        let clip = solid_quad(24.0, 8.0, 24.0, 16.0, gpui::red()).bounds;
        let mut scene = Scene::default();
        scene.insert_primitive(PolychromeSprite { order: 0, pad: 0, tile, grayscale: false.into(), opacity: 1.0, bounds, content_mask: ContentMask::rect(clip), corner_radii: Corners::default(), transformation: gpui::TransformationMatrix::unit(), clip_planes: Default::default() });
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(64, 32))?;
        assert_pixel(&image, 26, 12, RED);
        assert_pixel(&image, 44, 20, BLUE);
        for (x, y) in [(2, 2), (23, 12), (48, 12), (30, 7), (30, 24), (60, 30)] {
            assert_pixel(&image, x, y, BLACK);
        }
        Ok(())
    }

    /// Mandara patch 30: a blurred shadow is close to the true blur of its
    /// box, and an inset one whose spread closed its hole fills the element.
    #[cfg(target_os = "linux")]
    #[test]
    fn shadows_blur_like_a_gaussian() -> anyhow::Result<()> {
        use gpui::{ScaledPixels, Shadow};
        // The normal distribution, summed.
        let below = |x: f32, sigma: f32| -> f32 {
            (-600..(x / sigma * 100.0) as i32).map(|i| (-(i as f32 / 100.0).powi(2) / 2.0).exp()).sum::<f32>() / 250.6628
        };
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let full = solid_quad(0.0, 0.0, 96.0, 96.0, gpui::black()).bounds;
        let base = Shadow { order: 0, blur_radius: ScaledPixels(6.0), bounds: solid_quad(28.0, 28.0, 40.0, 40.0, gpui::red()).bounds, corner_radii: Corners::default(), content_mask: ContentMask::rect(full), color: gpui::white(), element_bounds: full, element_corner_radii: Corners::default(), inset: 0, pad: 0 };
        let mut draw = |shadow: Shadow| {
            let mut scene = Scene::default();
            scene.insert_primitive(solid_quad(0.0, 0.0, 96.0, 96.0, gpui::black()));
            scene.insert_primitive(shadow);
            scene.finish();
            renderer.render_scene_to_image(&scene, device_size(96, 96))
        };
        let image = draw(base)?;
        // Through the middle, out over an edge (away from the corners).
        for x in 12..84u32 {
            let at = x as f32 + 0.5;
            let expected = (below(at - 28.0, 6.0) - below(at - 68.0, 6.0)) * 255.0;
            let drawn = f32::from(image.get_pixel(x, 48).0[0]);
            assert!((drawn - expected).abs() < 10.0, "{x}: {drawn} for {expected}");
        }
        let hole = gpui::Bounds { origin: base.bounds.center(), size: gpui::Size::default() };
        let image = draw(Shadow { inset: 1, bounds: hole, ..base })?;
        for (x, y) in [(1, 1), (48, 48), (47, 48), (94, 20)] {
            assert_eq!(image.get_pixel(x, y).0, [255; 4], "{x}, {y}");
        }
        Ok(())
    }

    /// Mandara patch 22 (with `gpui` patch 16): a glyph turned out of its
    /// line's upright layer is drawn turned, where the mask lets it show
    /// although its upright box is mostly outside the mask, and a quad
    /// painted after the line over the turned glyph's end is drawn over it.
    #[cfg(target_os = "linux")]
    #[test]
    fn turned_glyphs_are_drawn_and_ordered_where_they_turn() -> anyhow::Result<()> {
        use gpui::{AtlasKey, FontId, GlyphId, PlatformAtlas, Radians, RenderGlyphParams, ScaledPixels, TransformationMatrix, px};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        // A solid 40 × 8 glyph (coverage only).
        let params = RenderGlyphParams { font_id: FontId(7), glyph_id: GlyphId(3), font_size: px(16.0), subpixel_variant: Default::default(), scale_factor: 1.0, is_emoji: false, subpixel_rendering: false, dilation: 0 };
        let coverage = [255u8].repeat(40 * 8);
        let tile = renderer.core.atlas.get_or_insert_with(AtlasKey::Glyph(params), &mut || Ok(Some((device_size(40, 8), std::borrow::Cow::Borrowed(&coverage)))))?.unwrap();
        let bounds = |x: f32, y: f32, w: f32, h: f32| solid_quad(x, y, w, h, gpui::black()).bounds;
        // The text's mask: y 10–32; the upright line (y 28–36) is mostly
        // outside it, the glyph turned a quarter around (32, 32) runs from
        // y 12 to 52.
        let mask = bounds(0.0, 10.0, 64.0, 22.0);
        let centre = Point { x: ScaledPixels(32.0), y: ScaledPixels(32.0) };
        let turn = TransformationMatrix::unit().translate(centre).rotate(Radians(std::f32::consts::FRAC_PI_2)).translate(Point { x: ScaledPixels(-32.0), y: ScaledPixels(-32.0) });
        let mut scene = Scene::default();
        scene.insert_primitive(solid_quad(0.0, 0.0, 64.0, 64.0, gpui::black()));
        scene.push_layer(bounds(12.0, 28.0, 40.0, 4.0));
        scene.insert_primitive(MonochromeSprite { order: 0, animation: gpui::SpriteAnimationId::NONE, tile, bounds: bounds(12.0, 28.0, 40.0, 8.0), content_mask: ContentMask::rect(mask), color: gpui::red(), transformation: turn });
        scene.pop_layer();
        scene.insert_primitive(solid_quad(30.0, 14.0, 4.0, 4.0, gpui::blue()));
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(64, 64))?;
        assert_pixel(&image, 32, 16, BLUE);
        for (x, y) in [(32, 22), (32, 30)] {
            assert_pixel(&image, x, y, RED);
        }
        // Not where it stood upright, and not past the mask.
        for (x, y) in [(16, 30), (48, 30), (32, 44), (32, 6)] {
            assert_pixel(&image, x, y, BLACK);
        }
        Ok(())
    }

    /// Mandara patch 22 (with `gpui` patch 16's ordering): a layer and an
    /// image painted before it share an order when their bounds don't meet.
    /// A glyph turned out of the layer onto the image is drawn over it, and
    /// an image the layer paints after the glyph is drawn over the glyph.
    #[cfg(target_os = "linux")]
    #[test]
    fn turned_glyphs_go_over_earlier_images_sharing_their_order() -> anyhow::Result<()> {
        use gpui::{AtlasKey, FontId, GlyphId, ImageId, PlatformAtlas, Radians, RenderGlyphParams, RenderImageParams, ScaledPixels, TransformationMatrix, px};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let params = RenderGlyphParams { font_id: FontId(7), glyph_id: GlyphId(4), font_size: px(16.0), subpixel_variant: Default::default(), scale_factor: 1.0, is_emoji: false, subpixel_rendering: false, dilation: 0 };
        let coverage = [255u8].repeat(40 * 8);
        let glyph = renderer.core.atlas.get_or_insert_with(AtlasKey::Glyph(params), &mut || Ok(Some((device_size(40, 8), std::borrow::Cow::Borrowed(&coverage)))))?.unwrap();
        // Solid red and solid green images (BGRA).
        let image = |id: usize, bgra: [u8; 4], renderer: &mut WgpuHeadlessRenderer| -> anyhow::Result<gpui::AtlasTile> {
            let bytes = bgra.repeat(16 * 16);
            Ok(renderer.core.atlas.get_or_insert_with(AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 }), &mut || Ok(Some((device_size(16, 16), std::borrow::Cow::Borrowed(&bytes)))))?.unwrap())
        };
        let red = image(21, [0, 0, 255, 255], &mut renderer)?;
        let green = image(22, [0, 255, 0, 255], &mut renderer)?;
        let bounds = |x: f32, y: f32, w: f32, h: f32| solid_quad(x, y, w, h, gpui::black()).bounds;
        let screen = bounds(0.0, 0.0, 64.0, 64.0);
        let picture = |tile, b| PolychromeSprite { order: 0, pad: 0, tile, grayscale: false.into(), opacity: 1.0, bounds: b, content_mask: ContentMask::rect(screen), corner_radii: Corners::default(), transformation: TransformationMatrix::unit(), clip_planes: Default::default() };
        let line = bounds(12.0, 28.0, 40.0, 8.0);
        let turn = TransformationMatrix::unit().translate(Point { x: ScaledPixels(32.0), y: ScaledPixels(32.0) }).rotate(Radians(std::f32::consts::FRAC_PI_2)).translate(Point { x: ScaledPixels(-32.0), y: ScaledPixels(-32.0) });
        let mut scene = Scene::default();
        // The red image (y 4–16) is clear of the line (y 28–36).
        scene.insert_primitive(picture(red, bounds(24.0, 4.0, 16.0, 12.0)));
        scene.push_layer(line);
        // The blue glyph turned a quarter around (32, 32) runs from y 12
        // to y 52, over the red image.
        scene.insert_primitive(MonochromeSprite { order: 0, animation: gpui::SpriteAnimationId::NONE, tile: glyph, bounds: line, content_mask: ContentMask::rect(screen), color: gpui::blue(), transformation: turn });
        // Painted later in the line: a green image over the glyph's lower end.
        scene.insert_primitive(picture(green, bounds(28.0, 44.0, 8.0, 8.0)));
        scene.pop_layer();
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(64, 64))?;
        assert_pixel(&image, 32, 14, BLUE);
        assert_pixel(&image, 26, 8, RED);
        assert_pixel(&image, 32, 48, [0, 255, 0, 255]);
        assert_pixel(&image, 32, 30, BLUE);
        Ok(())
    }

    /// Mandara patch 22 (with `gpui` patch 16's text cull), through the
    /// whole pipeline (real shaping, the line painter, the atlas, the GPU):
    /// in a line 80 px tall the baseline sits ~46 px below its top. Half a
    /// turn around (60, 40) carries the glyphs into a mask (x 80–128,
    /// y 0–50) that the turned line top (y 59–80) misses; they are drawn
    /// there, and nowhere else.
    #[cfg(target_os = "linux")]
    #[test]
    fn turned_text_is_drawn_where_its_baseline_turns() -> anyhow::Result<()> {
        use gpui::{AppContext as _, ContentMask, IntoElement, PlatformTextSystem as _, Radians, Render, SharedString, SpriteGeometry, Styled as _, TextAlign, TextRun, canvas, fill, font, point, px, size};
        const IBM_PLEX: &[u8] = include_bytes!("../../../assets/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf");
        struct Turned;
        impl Render for Turned {
            fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
                canvas(|_, _, _| {}, |_, _, window, cx| {
                    let rect = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
                    window.paint_quad(fill(rect(0.0, 0.0, 128.0, 96.0), gpui::black()));
                    let line = window.text_system().shape_line(SharedString::new("HH"), px(16.), &[TextRun { len: 2, font: font("IBM Plex Sans"), color: gpui::red(), ..TextRun::default() }], None);
                    window.with_content_mask(Some(ContentMask::rect(rect(80.0, 0.0, 48.0, 50.0))), |window| {
                        window.with_sprite_geometry(SpriteGeometry::rotated(Radians(std::f32::consts::PI), point(px(60.0), px(40.0))), |window| line.paint(point(px(20.0), px(0.0)), px(80.), TextAlign::Left, None, window, cx))
                    })
                    .unwrap();
                })
                .size_full()
            }
        }
        let text_system = crate::CosmicTextSystem::new_without_system_fonts("IBM Plex Sans");
        text_system.add_fonts(vec![std::borrow::Cow::Borrowed(IBM_PLEX)])?;
        let mut cx = gpui::HeadlessAppContext::with_platform(std::sync::Arc::new(text_system), std::sync::Arc::new(()), || Ok(Some(Box::new(WgpuHeadlessRenderer::new()?) as Box<dyn PlatformHeadlessRenderer>)));
        let window = cx.open_window(size(px(128.0), px(96.0)), |_, cx| cx.new(|_| Turned))?;
        let scale = cx.update_window(window.into(), |_, window, cx| {
            window.draw(cx).clear(cx);
            window.scale_factor()
        })?;
        let image = cx.capture_screenshot(window.into())?;
        let red = |x: f32, y: f32| {
            let [r, g, b, _] = image.get_pixel((x * scale) as u32, (y * scale) as u32).0;
            r > 128 && g < 96 && b < 96
        };
        let count = |x0: f32, x1: f32, y0: f32, y1: f32| {
            let mut n = 0;
            let mut y = y0;
            while y < y1 {
                let mut x = x0;
                while x < x1 {
                    n += usize::from(red(x, y));
                    x += 0.5;
                }
                y += 0.5;
            }
            n
        };
        assert!(count(80.0, 104.0, 28.0, 50.0) > 40, "the turned glyphs are drawn in the mask");
        assert_eq!(count(0.0, 80.0, 0.0, 96.0), 0, "nothing left of the mask (the upright line)");
        assert_eq!(count(80.0, 128.0, 50.0, 96.0), 0, "nothing below the mask");
        Ok(())
    }

    /// Mandara patch 22: an image cut along two lines (a wedge) keeps only
    /// the pixels between them, and a turned image is drawn turned, its
    /// rounded corners measured in its own frame.
    #[cfg(target_os = "linux")]
    #[test]
    fn poly_sprites_are_cut_and_turned() -> anyhow::Result<()> {
        use gpui::{AtlasKey, ClipPlane, ImageId, PlatformAtlas, Radians, RenderImageParams, ScaledPixels, TransformationMatrix};
        let mut renderer = WgpuHeadlessRenderer::new()?;
        // Solid red (BGRA).
        let bytes = [0, 0, 255, 255].repeat(16 * 16);
        let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(11), frame_index: 0 });
        let tile = renderer.core.atlas.get_or_insert_with(key, &mut || Ok(Some((device_size(16, 16), std::borrow::Cow::Borrowed(&bytes)))))?.unwrap();
        let sprite = |bounds: Bounds<ScaledPixels>, corner_radii, transformation, clip_planes| PolychromeSprite { order: 0, pad: 0, tile, grayscale: false.into(), opacity: 1.0, bounds, content_mask: ContentMask::rect(solid_quad(0.0, 0.0, 64.0, 64.0, gpui::red()).bounds), corner_radii, transformation, clip_planes };

        // A wedge with its tip at (32, 0) opening downwards, 45° each side.
        let tip = Point { x: ScaledPixels(32.0), y: ScaledPixels(0.0) };
        let cuts = [ClipPlane::through(tip, [1.0, 1.0]), ClipPlane::through(tip, [-1.0, 1.0])];
        let full = solid_quad(0.0, 0.0, 64.0, 64.0, gpui::red()).bounds;
        let mut scene = Scene::default();
        scene.insert_primitive(sprite(full, Corners::default(), TransformationMatrix::unit(), cuts));
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(64, 64))?;
        for (x, y) in [(32, 20), (20, 40), (44, 40), (32, 60)] {
            assert_pixel(&image, x, y, RED);
        }
        for (x, y) in [(4, 20), (60, 20), (10, 8), (54, 8)] {
            assert_pixel(&image, x, y, BLACK);
        }
        assert!((cuts[0].distance(Point { x: ScaledPixels(24.0), y: ScaledPixels(8.0) })).abs() < 1e-4, "the line passes through the tip at 45°");

        // A 40 × 8 bar turned a quarter around its centre stands upright.
        let bar = solid_quad(12.0, 28.0, 40.0, 8.0, gpui::red()).bounds;
        let centre = Point { x: ScaledPixels(32.0), y: ScaledPixels(32.0) };
        let turn = TransformationMatrix::unit().translate(centre).rotate(Radians(std::f32::consts::FRAC_PI_2)).translate(Point { x: ScaledPixels(-32.0), y: ScaledPixels(-32.0) });
        let mut scene = Scene::default();
        scene.insert_primitive(sprite(bar, Corners::all(ScaledPixels(4.0)), turn, Default::default()));
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(64, 64))?;
        for (x, y) in [(32, 16), (32, 32), (32, 48)] {
            assert_pixel(&image, x, y, RED);
        }
        for (x, y) in [(16, 32), (48, 32), (32, 10), (32, 54)] {
            assert_pixel(&image, x, y, BLACK);
        }
        // The rounded corners turn with it: the bar's far corners are cut.
        assert!(image.get_pixel(28, 12).0[0] < 128 && image.get_pixel(35, 51).0[0] < 128, "rounded corners in the image's frame");

        // A 32 × 32 square turned 45° around its centre: a diamond whose
        // edge |dx| + |dy| = 16√2 crosses pixels, which fade across it. The
        // pixel whose centre is a quarter pixel outside the edge is partly
        // drawn (it was not drawn at all when the turned quad was rasterised
        // as is), the one 0.44 px inside nearly fully, the one 0.97 px
        // outside not at all.
        let square = solid_quad(16.0, 16.0, 32.0, 32.0, gpui::red()).bounds;
        let turn = TransformationMatrix::unit().translate(centre).rotate(Radians(std::f32::consts::FRAC_PI_4)).translate(Point { x: ScaledPixels(-32.0), y: ScaledPixels(-32.0) });
        let mut scene = Scene::default();
        scene.insert_primitive(sprite(square, Corners::default(), turn, Default::default()));
        scene.finish();
        let image = renderer.render_scene_to_image(&scene, device_size(64, 64))?;
        let red = |x: u32, y: u32| image.get_pixel(x, y).0[0];
        assert_pixel(&image, 32, 32, RED);
        for (outside, inside, beyond) in [((43, 43), (43, 42), (44, 43)), ((20, 20), (20, 21), (19, 20)), ((43, 20), (42, 20), (43, 19)), ((20, 43), (21, 43), (20, 44))] {
            let (soft, solid, none) = (red(outside.0, outside.1), red(inside.0, inside.1), red(beyond.0, beyond.1));
            assert!((16..=200).contains(&soft), "the edge fades outside it at {outside:?}: {soft}");
            assert!(solid > soft && solid >= 200, "just inside is nearly solid at {inside:?}: {solid}");
            assert!(none <= 8, "a pixel further out stays clear at {beyond:?}: {none}");
        }
        Ok(())
    }

    /// Writes frames of one transition for looking at them:
    /// `MANDARA_TRANSITION_FRAMES=<out dir>` with `MANDARA_TRANSITION_FROM`,
    /// `_TO` (PNG files of one size), optional `_AUX`, `_KIND` (0-9).
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "writes images; run by hand"]
    fn render_transition_frames() -> anyhow::Result<()> {
        use gpui::{AtlasKey, ImageId, PlatformAtlas, RenderImageParams};
        let out = std::path::PathBuf::from(std::env::var("MANDARA_TRANSITION_FRAMES")?);
        let load = |var: &str| -> anyhow::Result<Option<image::RgbaImage>> {
            Ok(match std::env::var(var) {
                Ok(path) => Some(image::open(path)?.to_rgba8()),
                Err(_) => None,
            })
        };
        let from = load("MANDARA_TRANSITION_FROM")?.ok_or_else(|| anyhow::anyhow!("no from"))?;
        let to = load("MANDARA_TRANSITION_TO")?.ok_or_else(|| anyhow::anyhow!("no to"))?;
        let aux = load("MANDARA_TRANSITION_AUX")?;
        let kinds: Vec<u32> = std::env::var("MANDARA_TRANSITION_KIND").unwrap_or_else(|_| "0".into()).split(',').map(|k| k.trim().parse().unwrap_or(0)).collect();
        let steps: Vec<f32> = std::env::var("MANDARA_TRANSITION_STEPS").unwrap_or_else(|_| "0.25,0.5,0.75".into()).split(',').map(|k| k.trim().parse().unwrap_or(0.5)).collect();
        let subject = std::env::var("MANDARA_TRANSITION_SUBJECT").is_ok();
        // `MANDARA_TRANSITION_BENCH=<frames>`: time instead of writing images.
        let bench: Option<u32> = std::env::var("MANDARA_TRANSITION_BENCH").ok().and_then(|n| n.parse().ok());
        let (w, h) = from.dimensions();
        let mut renderer = WgpuHeadlessRenderer::new()?;
        let upload = |id, img: &image::RgbaImage| -> anyhow::Result<gpui::AtlasTile> {
            let mut bgra = img.as_raw().clone();
            for p in bgra.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            let key = AtlasKey::Image(RenderImageParams { image_id: ImageId(id), frame_index: 0 });
            let (iw, ih) = img.dimensions();
            Ok(renderer.core.atlas.get_or_insert_with(key, &mut || Ok(Some((device_size(iw as i32, ih as i32), std::borrow::Cow::Borrowed(&bgra)))))?.unwrap())
        };
        let from_tile = upload(1, &from)?;
        let to_tile = upload(2, &to)?;
        let aux_tile = aux.as_ref().map(|a| upload(3, a)).transpose()?;
        let scale: f32 = std::env::var("MANDARA_TRANSITION_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1.5);
        for kind in kinds {
            for &progress in &steps {
                let mut sprite = transition(from_tile, to_tile, kind, progress, (w as f32, h as f32));
                sprite.params.scale = scale;
                sprite.params.line_width = 2.0 * scale;
                sprite.params.line = [0.55, 0.82, 0.86, 1.0];
                sprite.params.glow = [0.55, 0.82, 0.86, 0.9];
                sprite.params.wash = [0.04, 0.05, 0.07, 0.55];
                sprite.params.draw_order = 0;
                sprite.params.flags = gpui::TRANSITION_FLAG_GLOW;
                sprite.params.time = progress * 4.0;
                sprite.params.grid = [13, 7];
                if kind == gpui::TRANSITION_KIND_DISSOLVE {
                    sprite.params.glow = [1.0, 0.55, 0.25, 1.0];
                }
                if let Some(t) = aux_tile {
                    sprite.aux = t;
                    sprite.params.flags |= gpui::TRANSITION_FLAG_AUX;
                    if subject {
                        sprite.params.flags |= gpui::TRANSITION_FLAG_SUBJECT;
                    }
                }
                let mut scene = Scene::default();
                scene.insert_primitive(sprite);
                scene.finish();
                if let Some(n) = bench {
                    // Frames rendered back to back, then one readback to wait for the GPU.
                    renderer.render_scene_to_image(&scene, device_size(w as i32, h as i32))?;
                    let started = std::time::Instant::now();
                    for _ in 0..n {
                        renderer.render_scene(&scene, device_size(w as i32, h as i32))?;
                    }
                    renderer.render_scene_to_image(&scene, device_size(w as i32, h as i32))?;
                    println!("kind {kind} at {progress}: {:.2} ms/frame", started.elapsed().as_secs_f64() * 1000.0 / (n + 1) as f64);
                    continue;
                }
                let image = renderer.render_scene_to_image(&scene, device_size(w as i32, h as i32))?;
                image.save(out.join(format!("k{kind}-{:03}.png", (progress * 100.0).round() as u32)))?;
            }
        }
        Ok(())
    }

    #[test]
    fn webgl_shader_is_valid_wgsl_without_storage_buffers() {
        assert!(!WEBGL_SHADERS.contains("var<storage"));
        validate_wgsl(WEBGL_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn storage_buffer_shader_is_valid_wgsl() {
        validate_wgsl(STORAGE_BUFFER_SHADERS, naga::valid::Capabilities::empty());
    }

    #[test]
    fn subpixel_shader_is_valid_wgsl() {
        validate_wgsl(
            SUBPIXEL_SHADERS,
            naga::valid::Capabilities::DUAL_SOURCE_BLENDING,
        );
    }

    fn validate_wgsl(source: &str, capabilities: naga::valid::Capabilities) {
        let module = naga::front::wgsl::parse_str(source).expect("shader should parse");
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), capabilities)
            .validate(&module)
            .expect("shader should validate");
    }

    #[test]
    fn webgl_record_sizes_match_shader_word_strides() {
        // Mandara patch: every content mask gained 4 words of corner radii; edge fades
        // use each primitive's existing padding word (0 bytes added per primitive).
        assert_eq!(std::mem::size_of::<ContentMask<ScaledPixels>>(), 8 * 4);
        assert_eq!(std::mem::size_of::<gpui::EdgeFadeEntry>(), 8 * 4);
        assert_eq!(std::mem::size_of::<Quad>(), 44 * 4);
        assert_eq!(std::mem::size_of::<Shadow>(), 32 * 4);
        assert_eq!(std::mem::size_of::<PathRasterizationVertex>(), 34 * 4);
        assert_eq!(std::mem::size_of::<PathSprite>(), 4 * 4);
        assert_eq!(std::mem::size_of::<Underline>(), 20 * 4);
        assert_eq!(std::mem::size_of::<MonochromeSprite>(), 32 * 4);
        assert_eq!(std::mem::size_of::<SubpixelSprite>(), 32 * 4);
        assert_eq!(std::mem::size_of::<PolychromeSprite>(), 42 * 4);
    }

    #[test]
    fn webgl_quad_layout_matches_fixed_decoder() {
        let quad = Quad {
            order: 41,
            border_style: BorderStyle::Dashed,
            bounds: Bounds {
                origin: Point {
                    x: 1.0.into(),
                    y: 2.0.into(),
                },
                size: Size {
                    width: 3.0.into(),
                    height: 4.0.into(),
                },
            },
            content_mask: ContentMask {
                bounds: Bounds {
                    origin: Point {
                        x: 5.0.into(),
                        y: 6.0.into(),
                    },
                    size: Size {
                        width: 7.0.into(),
                        height: 8.0.into(),
                    },
                },
                corner_radii: Corners {
                    top_left: 9.0.into(),
                    top_right: 10.0.into(),
                    bottom_right: 9.5.into(),
                    bottom_left: 10.5.into(),
                },
            },
            background: linear_gradient(
                11.0,
                linear_color_stop(
                    Hsla {
                        h: 12.0,
                        s: 13.0,
                        l: 14.0,
                        a: 15.0,
                    },
                    16.0,
                ),
                linear_color_stop(
                    Hsla {
                        h: 17.0,
                        s: 18.0,
                        l: 19.0,
                        a: 20.0,
                    },
                    21.0,
                ),
            )
            .color_space(ColorSpace::Oklab),
            border_color: Hsla {
                h: 22.0,
                s: 23.0,
                l: 24.0,
                a: 25.0,
            },
            corner_radii: Corners {
                top_left: 26.0.into(),
                top_right: 27.0.into(),
                bottom_right: 28.0.into(),
                bottom_left: 29.0.into(),
            },
            border_widths: Edges {
                top: 30.0.into(),
                right: 31.0.into(),
                bottom: 32.0.into(),
                left: 33.0.into(),
            },
        };

        let bytes = unsafe { WgpuRendererCore::instance_bytes(std::slice::from_ref(&quad)) };
        let words: &[u32] = bytemuck::cast_slice(bytes);
        assert_eq!(
            words,
            &[
                41,
                1,
                1.0_f32.to_bits(),
                2.0_f32.to_bits(),
                3.0_f32.to_bits(),
                4.0_f32.to_bits(),
                5.0_f32.to_bits(),
                6.0_f32.to_bits(),
                7.0_f32.to_bits(),
                8.0_f32.to_bits(),
                9.0_f32.to_bits(),
                10.0_f32.to_bits(),
                9.5_f32.to_bits(),
                10.5_f32.to_bits(),
                1,
                1,
                0,
                0,
                0,
                0,
                11.0_f32.to_bits(),
                12.0_f32.to_bits(),
                13.0_f32.to_bits(),
                14.0_f32.to_bits(),
                15.0_f32.to_bits(),
                16.0_f32.to_bits(),
                17.0_f32.to_bits(),
                18.0_f32.to_bits(),
                19.0_f32.to_bits(),
                20.0_f32.to_bits(),
                21.0_f32.to_bits(),
                0,
                22.0_f32.to_bits(),
                23.0_f32.to_bits(),
                24.0_f32.to_bits(),
                25.0_f32.to_bits(),
                26.0_f32.to_bits(),
                27.0_f32.to_bits(),
                28.0_f32.to_bits(),
                29.0_f32.to_bits(),
                30.0_f32.to_bits(),
                31.0_f32.to_bits(),
                32.0_f32.to_bits(),
                33.0_f32.to_bits(),
            ]
        );
    }
}
