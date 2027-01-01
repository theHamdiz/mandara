//! Mandara patch 35: the GPU half of `gpui::PaneSprite`, a pane of glass
//! over a picture.
//!
//! Like transitions, nothing exists until a frame draws a pane. What a window
//! holds for them fits the panes it draws, and goes [`IDLE_RELEASE`] after the
//! last frame with one; the pipeline is shared by every window on the device. A
//! frame uploads the panes that changed in one piece; bind groups are rebuilt
//! only when a texture changes. Only the bands the shapes touch are drawn.

use bytemuck::{Pod, Zeroable};
use crate::lens::LensPipelines;
use gpui::{AtlasTextureId, Bounds, Corners, PANE_LEVELS, PANE_MAX_SHAPES, PaneParams, PaneShape, PaneSprite, ScaledPixels, pane_level};
use std::num::NonZeroU64;
use std::ops::Range;
use std::time::{Duration, Instant};

pub(crate) const PANE_SHADER: &str = concat!(include_str!("shaders_glass.wgsl"), include_str!("shaders_pane.wgsl"));

/// Pane resources are released this long after the last frame with one.
pub(crate) const IDLE_RELEASE: Duration = Duration::from_millis(1500);

/// Panes a window has room for at first, and the most it ever draws; further
/// ones are skipped. (A full ring menu with its outer rings open draws some 30.)
const FIRST_ROOM: usize = 2;
pub(crate) const MAX_PER_FRAME: usize = 256;

/// Between the edges of [`PANE_MAX_SHAPES`] shapes, sorted, lie one fewer
/// bands than edges.
const MAX_BANDS: usize = PANE_MAX_SHAPES * 2;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable, PartialEq)]
struct ShapeUniform {
    rect: [f32; 4],
    radii: [f32; 4],
    tint: [f32; 4],
    look: [f32; 4],
}

/// The shader's `Lens` (std140-compatible: only `vec4`s).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, PartialEq)]
pub(crate) struct PaneUniforms {
    viewport: [f32; 4],
    clip: [f32; 4],
    clip_radii: [f32; 4],
    area: [f32; 4],
    levels: [[f32; 4]; PANE_LEVELS],
    outside: [f32; 4],
    optics: [f32; 4],
    look: [f32; 4],
    band: [f32; 4],
    frost: [f32; 4],
    counts: [u32; 4],
    shapes: [ShapeUniform; PANE_MAX_SHAPES],
    bands: [[f32; 4]; MAX_BANDS],
}

fn rect(b: &Bounds<ScaledPixels>) -> [f32; 4] {
    [b.origin.x.0, b.origin.y.0, b.size.width.0, b.size.height.0]
}

fn corners(c: &Corners<ScaledPixels>) -> [f32; 4] {
    [c.top_left.0, c.top_right.0, c.bottom_right.0, c.bottom_left.0]
}

impl PaneUniforms {
    /// The block for `pane` in a `viewport` (device px), its picture in a
    /// texture of `size` texels.
    pub(crate) fn new(pane: &PaneSprite, params: &PaneParams, shapes: &[PaneShape<ScaledPixels>], viewport: [f32; 2], size: [f32; 2]) -> Self {
        let tile = &params.picture.bounds.origin;
        let inv = |v: f32| 1.0 / v.max(1.0);
        let shapes = &shapes[..shapes.len().min(PANE_MAX_SHAPES)];
        let mut uniforms = [ShapeUniform::default(); PANE_MAX_SHAPES];
        for (to, shape) in uniforms.iter_mut().zip(shapes) {
            let [x, y, w, h] = rect(&shape.bounds);
            // No corner rounds past the middle of a side.
            let most = w.min(h) * 0.5;
            *to = ShapeUniform {
                rect: [x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5],
                radii: corners(&shape.corner_radii).map(|r| r.clamp(0.0, most.max(0.0))),
                tint: shape.tint,
                look: [shape.opacity.clamp(0.0, 1.0), 0.0, 0.0, 0.0],
            };
        }
        let (count, bands) = bands(shapes, params.merge.0, rect(&pane.content_mask.bounds));
        let area = rect(&params.area);
        let level = |level: f32| level.clamp(0.0, (PANE_LEVELS - 1) as f32);
        Self {
            viewport: [viewport[0], viewport[1], inv(size[0]), inv(size[1])],
            clip: rect(&pane.content_mask.bounds),
            clip_radii: corners(&pane.content_mask.corner_radii),
            area: [area[0], area[1], area[2].max(1.0), area[3].max(1.0)],
            levels: std::array::from_fn(|i| {
                let [x, y, w, h] = pane_level(params.size, i);
                [tile.x.0 as f32 + x as f32, tile.y.0 as f32 + y as f32, w as f32, h as f32]
            }),
            outside: params.outside,
            optics: [params.edge.0.max(0.01), params.bend.0, params.dispersion.clamp(0.0, 1.0), params.merge.0.max(0.0)],
            look: [params.light.clamp(0.0, 1.0), params.shade.clamp(0.0, 1.0), params.scale.max(0.1), 0.0],
            band: [params.band.low, params.band.high, params.band.shoulder.max(0.0), params.band.colour.max(0.0)],
            frost: [params.haze.clamp(0.0, 1.0), level(params.levels[0]), level(params.levels[1]), 0.0],
            counts: [shapes.len() as u32, count, 0, 0],
            shapes: uniforms,
            bands,
        }
    }

    /// How many bands to draw.
    pub(crate) fn band_count(&self) -> u32 {
        self.counts[1]
    }
}

/// The parts of `clip` that `shapes`, grown by the reach of their fillets,
/// touch: rectangles (min, max) that don't overlap, so nothing blends twice.
fn bands(shapes: &[PaneShape<ScaledPixels>], merge: f32, clip: [f32; 4]) -> (u32, [[f32; 4]; MAX_BANDS]) {
    let mut out = [[0.0; 4]; MAX_BANDS];
    let grow = merge.max(0.0) + 1.0;
    let (left, top, right, bottom) = (clip[0].floor(), clip[1].floor(), (clip[0] + clip[2]).ceil(), (clip[1] + clip[3]).ceil());
    let mut grown = [[0.0f32; 4]; PANE_MAX_SHAPES];
    let mut edges = [0.0f32; MAX_BANDS];
    let mut n = 0;
    for shape in shapes {
        let [x, y, w, h] = rect(&shape.bounds);
        let g = [(x - grow).floor().max(left), (y - grow).floor().max(top), (x + w + grow).ceil().min(right), (y + h + grow).ceil().min(bottom)];
        if w > 0.0 && h > 0.0 && g[0] < g[2] && g[1] < g[3] {
            grown[n] = g;
            (edges[n * 2], edges[n * 2 + 1]) = (g[1], g[3]);
            n += 1;
        }
    }
    let edges = &mut edges[..n * 2];
    edges.sort_unstable_by(f32::total_cmp);
    let mut count = 0;
    for pair in edges.windows(2) {
        let (y0, y1) = (pair[0], pair[1]);
        if y0 >= y1 {
            continue;
        }
        let (x0, x1) = grown[..n].iter().filter(|g| g[1] < y1 && g[3] > y0).fold((f32::MAX, f32::MIN), |(a, b), g| (a.min(g[0]), b.max(g[2])));
        if x0 >= x1 {
            continue;
        }
        if count > 0 && out[count - 1][0] == x0 && out[count - 1][2] == x1 && out[count - 1][3] == y0 {
            out[count - 1][3] = y1;
            continue;
        }
        out[count] = [x0, y0, x1, y1];
        count += 1;
    }
    (count as u32, out)
}

/// The atlas texture a pane's bind group names, with its generation.
pub(crate) type BindKey = (AtlasTextureId, u64);

/// One uniform slot: its bind group, and the bands to draw this frame.
#[derive(Default)]
pub(crate) struct Slot {
    pub(crate) bound: Option<(BindKey, wgpu::BindGroup)>,
    pub(crate) bands: u32,
}

/// What panes need of a device, for one kind of target: every window's
/// renderer shares it with the lenses' pipelines.
pub(crate) struct Base {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl Base {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("pane_shader"), source: wgpu::ShaderSource::Wgsl(PANE_SHADER.into()) });
        let size = std::mem::size_of::<PaneUniforms>() as u64;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pane_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: NonZeroU64::new(size) },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("pane_pipeline_layout"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("panes"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_pane"), buffers: &[], compilation_options: wgpu::PipelineCompilationOptions::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_pane"),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout }
    }

    /// The pipeline, and the layout of its bind groups.
    pub(crate) fn parts(&self) -> (&wgpu::RenderPipeline, &wgpu::BindGroupLayout) {
        (&self.pipeline, &self.layout)
    }
}

/// Everything a renderer holds while it draws panes.
pub(crate) struct PaneResources {
    pub(crate) uniforms: wgpu::Buffer,
    pub(crate) stride: usize,
    /// As many as there is room for.
    pub(crate) slots: Vec<Slot>,
    /// What `uniforms` holds, and the part of it that is newer here.
    written: Vec<u8>,
    newer: Range<usize>,
    /// The last frame drew panes: they are on screen, however long ago.
    pub(crate) shown: bool,
    pub(crate) last_used: Instant,
}

impl PaneResources {
    /// With room for `panes`.
    pub(crate) fn new(device: &wgpu::Device, pipelines: &LensPipelines, format: wgpu::TextureFormat, panes: usize) -> Self {
        pipelines.pane.get_or_init(|| Base::new(device, format));
        let stride = std::mem::size_of::<PaneUniforms>().next_multiple_of((device.limits().min_uniform_buffer_offset_alignment as usize).max(16));
        let room = panes.clamp(FIRST_ROOM, MAX_PER_FRAME).next_power_of_two();
        let uniforms = device.create_buffer(&wgpu::BufferDescriptor { label: Some("pane_uniforms"), size: (stride * room) as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        Self { uniforms, stride, slots: std::iter::repeat_with(Slot::default).take(room).collect(), written: vec![0; stride * room], newer: 0..0, shown: false, last_used: Instant::now() }
    }

    /// Whether `panes` fit, or as many as are ever drawn.
    pub(crate) fn fits(&self, panes: usize) -> bool {
        self.slots.len() >= panes.min(MAX_PER_FRAME)
    }

    /// What `slot` is to hold; uploaded by [`Self::upload`]. A pane at rest
    /// costs nothing.
    pub(crate) fn write(&mut self, slot: usize, uniforms: &PaneUniforms) {
        let (from, new) = (slot * self.stride, bytemuck::bytes_of(uniforms));
        let held = &mut self.written[from..from + new.len()];
        if held != new {
            held.copy_from_slice(new);
            let to = from + new.len();
            self.newer = if self.newer.is_empty() { from..to } else { self.newer.start.min(from)..self.newer.end.max(to) };
        }
    }

    pub(crate) fn upload(&mut self, queue: &wgpu::Queue) {
        let newer = std::mem::replace(&mut self.newer, 0..0);
        if !newer.is_empty() {
            queue.write_buffer(&self.uniforms, newer.start as u64, &self.written[newer]);
        }
    }

    pub(crate) fn idle(&self) -> bool {
        !self.shown && self.last_used.elapsed() >= IDLE_RELEASE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    fn shape(x: f32, y: f32, w: f32, h: f32) -> PaneShape<ScaledPixels> {
        PaneShape { bounds: Bounds { origin: point(x.into(), y.into()), size: size(w.into(), h.into()) }, corner_radii: Corners::all(8.0.into()), tint: [0.0; 4], opacity: 1.0 }
    }

    #[test]
    fn the_uniform_block_is_vec4_packed_and_small() {
        assert_eq!(std::mem::size_of::<PaneUniforms>(), (17 + 16 * 4 + 32) * 16);
        assert_eq!(std::mem::align_of::<PaneUniforms>(), 4);
    }

    /// Every pixel of a shape is in exactly one band.
    #[test]
    fn bands_cover_the_shapes_once() {
        let shapes = [shape(0.0, 0.0, 400.0, 40.0), shape(100.0, 0.0, 120.0, 300.0), shape(300.0, 200.0, 50.0, 50.0), shape(500.0, 900.0, 10.0, 10.0)];
        let (n, bands) = bands(&shapes, 12.0, [0.0, 0.0, 420.0, 600.0]);
        let bands = &bands[..n as usize];
        let hits = |x: f32, y: f32| bands.iter().filter(|b| x >= b[0] && x < b[2] && y >= b[1] && y < b[3]).count();
        for (x, y) in [(1.0, 1.0), (399.0, 39.0), (219.0, 299.0), (325.0, 225.0), (110.0, 45.0), (230.0, 45.0)] {
            assert_eq!(hits(x, y), 1, "{x}, {y}: {bands:?}");
        }
        for y in 0..600 {
            for x in (0..420).step_by(7) {
                assert!(hits(x as f32 + 0.5, y as f32 + 0.5) <= 1, "{x}, {y} is drawn twice");
            }
        }
        assert_eq!(hits(10.0, 200.0), 0, "nothing beside the panel");
        assert!(bands.iter().all(|b| b[2] <= 420.0 && b[3] <= 600.0), "clipped: {bands:?}");
    }

    #[test]
    fn as_many_shapes_as_fit_make_no_more_bands_than_fit() {
        let shapes: Vec<_> = (0..PANE_MAX_SHAPES).map(|i| shape(i as f32 * 3.0, i as f32 * 31.0, 20.0 + i as f32, 17.0)).collect();
        let (n, _) = bands(&shapes, 4.0, [0.0, 0.0, 1000.0, 1000.0]);
        assert!(n as usize <= MAX_BANDS && n as usize >= PANE_MAX_SHAPES);
        assert_eq!(bands(&[], 4.0, [0.0, 0.0, 10.0, 10.0]).0, 0);
        assert_eq!(bands(&[shape(0.0, 0.0, 0.0, 9.0)], 4.0, [0.0, 0.0, 10.0, 10.0]).0, 0);
    }
}
