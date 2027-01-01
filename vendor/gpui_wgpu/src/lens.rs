//! Mandara patch 35: the GPU half of `gpui::LensSprite`, glass over what the
//! frame has drawn so far.
//!
//! Lenses are drawn in rounds: those of one order, which never overlap. Each
//! round ends the frame's pass, copies the pixels under its lenses side by
//! side into one small texture (and softens them there, half the size at a
//! time, for frosted glass), and goes on with the frame. Every round reuses
//! the same texture, so it is as large as the largest round: for a few
//! controls a few hundred kilobytes.
//!
//! Nothing exists until a frame draws a lens. The pipelines are then shared
//! by every window on the device. A window's texture goes [`IDLE_RELEASE`]
//! after the last frame that copied something, its buffers as long after the
//! last one with a lens. Once warm, a frame allocates nothing, and one
//! whose glass didn't change uploads nothing.

use bytemuck::{Pod, Zeroable};
use gpui::{Bounds, Corners, LensSprite, ScaledPixels};
use std::ops::Range;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub(crate) const LENS_SHADER: &str = concat!(include_str!("shaders_glass.wgsl"), include_str!("shaders_lens.wgsl"));

/// What a window holds for its lenses is released this long after the last
/// frame that needed it, like everything else of it that is idle (one timer
/// serves them all). Making it again costs a fraction of a millisecond.
pub(crate) const IDLE_RELEASE: Duration = Duration::from_millis(1500);

/// Most lenses drawn in one frame; further ones are left out.
pub(crate) const MAX_PER_FRAME: usize = 512;

/// The softest copy is this many halvings down.
const MAX_LEVELS: u32 = 4;
/// Copies to soften start on a multiple of this, so that their edges stay
/// theirs at every size. The texture's sides are multiples of it too.
const ALIGN: u32 = 1 << MAX_LEVELS;
/// Sides of the texture grow in these steps.
const GROW: u32 = 128;
/// A round wraps into rows about this wide.
const ROW: u32 = 1024;

/// Light on an edge reaches this far in, logical px (`finish` in the shader).
const LIGHT_REACH: f32 = 12.0;

/// One lens as the shader reads it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable, PartialEq)]
pub(crate) struct LensInstance {
    area: [f32; 4],
    clip: [f32; 4],
    clip_radii: [f32; 4],
    body: [f32; 4],
    radii: [f32; 4],
    drop: [f32; 4],
    tint: [f32; 4],
    optics: [f32; 4],
    look: [f32; 4],
    more: [f32; 4],
    shift: [f32; 4],
    copied: [f32; 4],
    band: [f32; 4],
}

const ATTRIBUTES: [wgpu::VertexAttribute; 13] = wgpu::vertex_attr_array![
    0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4,
    6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4, 10 => Float32x4, 11 => Float32x4,
    12 => Float32x4
];
const SOFTEN_ATTRIBUTES: [wgpu::VertexAttribute; 1] = wgpu::vertex_attr_array![0 => Float32x4];

/// Pixels to copy: from the frame, to the texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Copy {
    pub(crate) from: [u32; 2],
    pub(crate) to: [u32; 2],
    pub(crate) size: [u32; 2],
}

/// Lenses drawn at once.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Round {
    /// The scene's lenses up to here are done after it.
    pub(crate) end: usize,
    /// Its instances, and its copies.
    pub(crate) lenses: Range<u32>,
    /// Those of glass that bends nothing: blended over the frame as it is.
    pub(crate) plain: Range<u32>,
    /// Its copies to soften, and how often to halve them.
    pub(crate) soft: Range<u32>,
    pub(crate) levels: u32,
}

/// What a frame's lenses need, worked out before it is recorded.
#[derive(Default)]
pub(crate) struct Plan {
    pub(crate) rounds: Vec<Round>,
    pub(crate) lenses: Vec<LensInstance>,
    /// Glass that bends nothing; uploaded after `lenses`.
    plain: Vec<LensInstance>,
    pub(crate) copies: Vec<Copy>,
    /// Where the copies to soften are, as shares of the texture.
    pub(crate) soft: Vec<[f32; 4]>,
    /// Smallest texture that holds every round.
    pub(crate) size: [u32; 2],
}

fn centre(b: &Bounds<ScaledPixels>) -> [f32; 4] {
    let (w, h) = (b.size.width.0 * 0.5, b.size.height.0 * 0.5);
    [b.origin.x.0 + w, b.origin.y.0 + h, w, h]
}

fn corners(c: &Corners<ScaledPixels>, half: [f32; 4]) -> [f32; 4] {
    // No corner rounds past the middle of a side.
    let most = half[2].min(half[3]).max(0.0);
    [c.top_left.0, c.top_right.0, c.bottom_right.0, c.bottom_left.0].map(|r| r.clamp(0.0, most))
}

/// How many halvings (a mip level, in between for blurs in between) look
/// like a blur of `sigma` px.
fn softness(sigma: f32) -> f32 {
    (sigma.max(0.0) * 1.25).max(1.0).log2().min(MAX_LEVELS as f32)
}

/// The parts of glass that shows nothing but light where it does: along the
/// edges. Its middle is most of a card, and would be blended for nothing.
fn rim(lens: &LensInstance, joined: bool) -> [Option<[f32; 4]>; 4] {
    let [x0, y0, x1, y1] = lens.area;
    let [x, y, w, h] = lens.body;
    // As far in as the slope, the line and the contour reach; in a corner
    // that lies further from the sides.
    let reach = lens.optics[0].max(LIGHT_REACH * lens.more[1]) + lens.radii.iter().copied().fold(0.0, f32::max) * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
    let inner = [x - w + reach, y - h + reach, x + w - reach, y + h - reach];
    let (left, top, right, bottom) = (inner[0].ceil(), inner[1].ceil(), inner[2].floor(), inner[3].floor());
    if joined || lens.tint[3] != 0.0 || left >= right || top >= bottom {
        return [Some(lens.area), None, None, None];
    }
    let part = |x0: f32, y0: f32, x1: f32, y1: f32| (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1]);
    let (upper, lower) = (top.clamp(y0, y1), bottom.clamp(y0, y1));
    [part(x0, y0, x1, upper), part(x0, lower, x1, y1), part(x0, upper, left.min(x1), lower), part(right.max(x0), upper, x1, lower)]
}

impl Plan {
    /// Plans `lenses` (sorted by order) for a frame of `frame` px.
    pub(crate) fn make(&mut self, lenses: &[LensSprite], frame: [f32; 2], max_side: u32) {
        self.rounds.clear();
        self.lenses.clear();
        self.plain.clear();
        self.copies.clear();
        self.soft.clear();
        self.size = [0; 2];
        let mut shelf = Shelf::default();
        let mut round = Round { end: 0, lenses: 0..0, plain: 0..0, soft: 0..0, levels: 0 };
        let count = lenses.len().min(MAX_PER_FRAME);
        for (i, lens) in lenses[..count].iter().enumerate() {
            if i > 0 && lenses[i - 1].order != lens.order {
                self.close(&mut round, &mut shelf, i);
            }
            self.add(lens, frame, max_side, &mut round, &mut shelf, i);
        }
        self.close(&mut round, &mut shelf, count);
        // The plain ones go behind the others in the same buffer.
        let bent = self.lenses.len() as u32;
        self.lenses.extend_from_slice(&self.plain);
        for round in &mut self.rounds {
            round.plain = round.plain.start + bent..round.plain.end + bent;
        }
        if !self.soft.is_empty() {
            self.size = self.size.map(|side| side.next_multiple_of(ALIGN));
        }
    }

    fn close(&mut self, round: &mut Round, shelf: &mut Shelf, end: usize) {
        self.size = [self.size[0].max(shelf.width), self.size[1].max(shelf.bottom)];
        *shelf = Shelf::default();
        round.end = end;
        (round.lenses.end, round.plain.end, round.soft.end) = (self.lenses.len() as u32, self.plain.len() as u32, self.soft.len() as u32);
        let next = Round { end, lenses: round.lenses.end..round.lenses.end, plain: round.plain.end..round.plain.end, soft: round.soft.end..round.soft.end, levels: 0 };
        self.rounds.push(std::mem::replace(round, next));
    }

    fn add(&mut self, lens: &LensSprite, frame: [f32; 2], max_side: u32, round: &mut Round, shelf: &mut Shelf, index: usize) {
        let finite = |b: &Bounds<ScaledPixels>| [b.origin.x.0, b.origin.y.0, b.size.width.0, b.size.height.0].iter().all(|v| v.is_finite());
        if !(finite(&lens.bounds) && finite(&lens.body) && finite(&lens.drop)) {
            return;
        }
        let joined = !lens.drop.is_empty() && lens.drop_radius.0 >= 0.0;
        // The fillet between two drops may lie a little beside both.
        let grow = 1.0 + if joined { lens.optics.merge.0.max(0.0) * 0.3 } else { 0.0 };
        let (b, m) = (&lens.bounds, &lens.content_mask.bounds);
        let min = [b.origin.x.0 - grow, b.origin.y.0 - grow];
        let max = [b.right().0 + grow, b.bottom().0 + grow];
        let low = [min[0].max(m.origin.x.0), min[1].max(m.origin.y.0)].map(|v| v.max(0.0).floor());
        let high = [max[0].min(m.right().0).min(frame[0]), max[1].min(m.bottom().0).min(frame[1])].map(f32::ceil);
        if low[0] >= high[0] || low[1] >= high[1] {
            return;
        }
        let o = &lens.optics;
        let (body, drop) = (centre(&lens.body), if joined { centre(&lens.drop) } else { [0.0; 4] });
        let mut instance = LensInstance {
            area: [low[0], low[1], high[0], high[1]],
            clip: centre(m),
            clip_radii: corners(&lens.content_mask.corner_radii, centre(m)),
            body,
            radii: corners(&lens.corner_radii, body),
            drop,
            tint: lens.tint.map(|v| f32::from(v) / 255.0),
            optics: [o.edge.0.max(0.01), o.bend.0, o.merge.0.max(0.0), o.dispersion.clamp(0.0, 1.0)],
            look: [o.light.clamp(0.0, 1.0), o.shade.clamp(0.0, 1.0), 0.0, o.magnify.clamp(0.25, 4.0)],
            more: [lens.opacity, lens.scale.max(0.1), 0.0, lens.drop_radius.0.clamp(0.0, drop[2].min(drop[3]).max(0.0))],
            shift: [0.0, 0.0, lens.fade as f32, 0.0],
            copied: [0.0; 4],
            band: [o.band.low, o.band.high, o.band.shoulder.max(0.0), o.band.colour.max(0.0)],
        };
        if !lens.bends() {
            self.plain.extend(rim(&instance, joined).into_iter().flatten().map(|area| LensInstance { area, ..instance }));
            return;
        }
        let level = softness(lens.optics.blur.0);
        // What is drawn of it, and what it shows: all that it covers in the
        // frame, and for a blur a little of what is around it.
        let around = if level > 0.0 { (2.0 * lens.optics.blur.0).ceil().min(64.0) } else { 0.0 };
        let from = [(min[0] - around).max(0.0).floor(), (min[1] - around).max(0.0).floor()];
        let to = [(max[0] + around).min(frame[0]).ceil(), (max[1] + around).min(frame[1]).ceil()];
        let size = [(to[0] - from[0]) as u32, (to[1] - from[1]) as u32];
        if size[0] == 0 || size[1] == 0 || size.iter().any(|side| *side > max_side) {
            return;
        }
        let align = if level > 0.0 { ALIGN } else { 1 };
        let at = match shelf.place(size, align, max_side) {
            Some(at) => at,
            None => {
                self.close(round, shelf, index);
                match shelf.place(size, align, max_side) {
                    Some(at) => at,
                    None => return,
                }
            }
        };
        if level > 0.0 {
            round.levels = round.levels.max(level.ceil() as u32);
            self.soft.push([at[0] as f32, at[1] as f32, (at[0] + size[0]) as f32, (at[1] + size[1]) as f32]);
        }
        self.copies.push(Copy { from: from.map(|v| v as u32), to: at, size });
        instance.more[2] = level;
        instance.shift = [at[0] as f32 - from[0], at[1] as f32 - from[1], lens.fade as f32, 0.0];
        instance.copied = [at[0] as f32, at[1] as f32, (at[0] + size[0]) as f32, (at[1] + size[1]) as f32];
        self.lenses.push(instance);
    }
}

/// Where a round's copies go: left to right in rows.
#[derive(Default)]
struct Shelf {
    x: u32,
    y: u32,
    /// Extent so far.
    width: u32,
    bottom: u32,
}

impl Shelf {
    /// `None` when there is no room left below.
    fn place(&mut self, [w, h]: [u32; 2], align: u32, max_side: u32) -> Option<[u32; 2]> {
        let (mut x, mut y) = (self.x.next_multiple_of(align), self.y.next_multiple_of(align));
        if x > 0 && x + w > ROW.min(max_side) {
            (x, y) = (0, self.bottom.next_multiple_of(align));
        }
        if y + h > max_side || (y > 0 && y + h > ROW * 2) {
            return None;
        }
        (self.x, self.y) = (x + w, y);
        (self.width, self.bottom) = (self.width.max(x + w), self.bottom.max(y + h));
        Some([x, y])
    }
}

/// The copy of the frame under a round's lenses.
struct Under {
    texture: wgpu::Texture,
    /// All of it, for the lenses.
    bound: wgpu::BindGroup,
    /// Its sizes from the second on, each with the one before it bound.
    levels: Vec<(wgpu::TextureView, wgpu::BindGroup)>,
}

/// What the pipelines are made of.
struct Base {
    module: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

/// What lenses need of a device, for one kind of target. Every window's
/// renderer shares it (patch 10), and each part is made when first drawn
/// with: opening a second window or coming back to one builds nothing.
#[derive(Default)]
pub(crate) struct LensPipelines {
    base: OnceLock<Base>,
    /// For glass that bends what is under it, and for glass that doesn't.
    glass: OnceLock<wgpu::RenderPipeline>,
    plain: OnceLock<wgpu::RenderPipeline>,
    soften: OnceLock<wgpu::RenderPipeline>,
    /// For panes (`pane.rs`).
    pub(crate) pane: OnceLock<crate::pane::Base>,
}

impl LensPipelines {
    fn base(&self, device: &wgpu::Device) -> &Base {
        self.base.get_or_init(|| Base {
            module: device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("lens_shader"), source: wgpu::ShaderSource::Wgsl(LENS_SHADER.into()) }),
            layout: device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("lens_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                ],
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("lens_sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
        })
    }
}

/// Everything a renderer holds while it draws lenses.
pub(crate) struct LensResources {
    pub(crate) plan: Plan,
    pipelines: Arc<LensPipelines>,
    format: wgpu::TextureFormat,
    /// Whether the frame can be copied: if not, glass doesn't bend.
    copies: bool,
    under: Option<Under>,
    instances: wgpu::Buffer,
    /// What `instances` holds.
    written: Vec<LensInstance>,
    softened: Option<wgpu::Buffer>,
    written_soft: Vec<[f32; 4]>,
    pub(crate) last_used: Instant,
    /// The last frame that something was copied for.
    pub(crate) copied_at: Instant,
}

fn buffer<T>(device: &wgpu::Device, label: &str, count: usize) -> wgpu::Buffer {
    let size = (count.max(1).next_power_of_two() * std::mem::size_of::<T>()) as u64;
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

/// Uploads `rows`, if they changed since.
fn upload<T: Pod + PartialEq>(device: &wgpu::Device, queue: &wgpu::Queue, label: &str, to: &mut wgpu::Buffer, written: &mut Vec<T>, rows: &[T]) {
    if written == rows {
        return;
    }
    let bytes: &[u8] = bytemuck::cast_slice(rows);
    if to.size() < bytes.len() as u64 {
        *to = buffer::<T>(device, label, rows.len());
    }
    queue.write_buffer(to, 0, bytes);
    written.clear();
    written.extend_from_slice(rows);
}

impl LensResources {
    pub(crate) fn new(device: &wgpu::Device, pipelines: Arc<LensPipelines>, format: wgpu::TextureFormat) -> Self {
        let now = Instant::now();
        Self {
            plan: Plan::default(),
            pipelines,
            format,
            copies: false,
            under: None,
            instances: buffer::<LensInstance>(device, "lens_instances", 16),
            written: Vec::new(),
            softened: None,
            written_soft: Vec::new(),
            last_used: now,
            copied_at: now,
        }
    }

    /// Plans this frame's `lenses` and gets everything ready to draw them.
    /// `copies`: whether the frame can be copied.
    pub(crate) fn prepare(&mut self, device: &wgpu::Device, globals: &wgpu::BindGroupLayout, queue: &wgpu::Queue, lenses: &[LensSprite], frame: [f32; 2], max_side: u32, copies: bool) {
        self.last_used = Instant::now();
        self.copies = copies;
        self.plan.make(lenses, frame, max_side);
        let bent = self.plan.copies.len();
        let base = self.pipelines.base(device);
        let make = |label, groups: &[Option<&wgpu::BindGroupLayout>], entry, blend| {
            let target = wgpu::ColorTargetState { format: self.format, blend, write_mask: wgpu::ColorWrites::ALL };
            pipeline(device, &base.module, label, groups, target, ("vs_lens", entry), rows::<LensInstance>(&ATTRIBUTES))
        };
        // Glass that saw the frame writes finished pixels; the other is
        // blended over it. (Made with the first glass at rest, not in the
        // middle of the first press that lifts a piece.)
        if copies {
            self.pipelines.glass.get_or_init(|| make("lenses", &[Some(globals), Some(&base.layout)], "fs_lens", None));
        }
        if !copies || self.plan.lenses.len() > bent {
            self.pipelines.plain.get_or_init(|| make("lenses_plain", &[Some(globals)], "fs_plain", Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING)));
        }
        if copies && bent > 0 {
            self.copied_at = self.last_used;
            self.fit(device, max_side);
        } else {
            self.release_copy();
        }
        upload(device, queue, "lens_instances", &mut self.instances, &mut self.written, &self.plan.lenses);
        let Some(under) = self.under.as_ref().filter(|_| self.copies && !self.plan.soft.is_empty()) else {
            return;
        };
        let size = [under.texture.width() as f32, under.texture.height() as f32];
        for rect in &mut self.plan.soft {
            *rect = [rect[0] / size[0], rect[1] / size[1], rect[2] / size[0], rect[3] / size[1]];
        }
        let to = self.softened.get_or_insert_with(|| buffer::<[f32; 4]>(device, "lens_softened", 8));
        upload(device, queue, "lens_softened", to, &mut self.written_soft, &self.plan.soft);
    }

    /// Makes the texture, or a larger one.
    fn fit(&mut self, device: &wgpu::Device, max_side: u32) {
        let levels = if self.plan.soft.is_empty() { 1 } else { MAX_LEVELS + 1 };
        let have = self.under.as_ref().map_or([0, 0, 0], |u| [u.texture.width(), u.texture.height(), u.texture.mip_level_count()]);
        if have[0] >= self.plan.size[0] && have[1] >= self.plan.size[1] && have[2] >= levels {
            return;
        }
        let side = |i: usize| self.plan.size[i].max(have[i]).next_multiple_of(GROW).min(max_side);
        let levels = levels.max(have[2]);
        // The old one first: both at once are never needed.
        self.under = None;
        let soft = if levels > 1 { wgpu::TextureUsages::RENDER_ATTACHMENT } else { wgpu::TextureUsages::empty() };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lens_under"),
            size: wgpu::Extent3d { width: side(0), height: side(1), depth_or_array_layers: 1 },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING | soft,
            view_formats: &[],
        });
        let base = self.pipelines.base(device);
        let bind = |view: &wgpu::TextureView| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("lens_bind_group"),
                layout: &base.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&base.sampler) },
                ],
            })
        };
        let level = |level: u32| texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: level, mip_level_count: Some(1), ..Default::default() });
        let bound = bind(&texture.create_view(&wgpu::TextureViewDescriptor::default()));
        let halves = (1..levels).map(|l| (level(l), bind(&level(l - 1)))).collect();
        if levels > 1 {
            self.pipelines.soften.get_or_init(|| pipeline(device, &base.module, "lens_soften", &[None, Some(&base.layout)], self.format.into(), ("vs_soften", "fs_soften"), rows::<[f32; 4]>(&SOFTEN_ATTRIBUTES)));
        }
        self.under = Some(Under { texture, bound, levels: halves });
    }

    /// Copies what is under `round` out of `frame`, between two passes.
    pub(crate) fn copy(&self, round: &Round, frame: &wgpu::Texture, encoder: &mut wgpu::CommandEncoder) {
        let Some(under) = self.under.as_ref() else {
            return;
        };
        for copy in &self.plan.copies[round.lenses.start as usize..round.lenses.end as usize] {
            let at = |texture, [x, y]: [u32; 2]| wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All };
            encoder.copy_texture_to_texture(at(frame, copy.from), at(&under.texture, copy.to), wgpu::Extent3d { width: copy.size[0], height: copy.size[1], depth_or_array_layers: 1 });
        }
        let (Some(pipeline), Some(softened)) = (self.pipelines.soften.get(), self.softened.as_ref()) else {
            return;
        };
        if round.soft.is_empty() {
            return;
        }
        for (view, before) in under.levels.iter().take(round.levels as usize) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lens_soften"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }, depth_slice: None })],
                depth_stencil_attachment: None,
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(1, before, &[]);
            pass.set_vertex_buffer(0, softened.slice(..));
            pass.draw(0..4, round.soft.clone());
        }
    }

    /// Whether `round` needs the frame's pixels.
    pub(crate) fn looks_under(&self, round: &Round) -> bool {
        self.copies && !round.lenses.is_empty()
    }

    /// Draws `round` into the frame.
    pub(crate) fn draw(&self, round: &Round, globals: &wgpu::BindGroup, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_bind_group(0, globals, &[]);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        if let (true, Some(glass), Some(under)) = (self.looks_under(round), self.pipelines.glass.get(), &self.under) {
            pass.set_pipeline(glass);
            pass.set_bind_group(1, &under.bound, &[]);
            pass.draw(0..4, round.lenses.clone());
        }
        let Some(plain) = self.pipelines.plain.get() else {
            return;
        };
        pass.set_pipeline(plain);
        for range in [(!self.copies).then_some(&round.lenses), Some(&round.plain)].into_iter().flatten().filter(|range| !range.is_empty()) {
            pass.draw(0..4, range.clone());
        }
    }

    /// Lets the texture go once it has been idle long enough.
    pub(crate) fn release_copy(&mut self) {
        if self.copied_at.elapsed() >= IDLE_RELEASE {
            self.under = None;
        }
    }

    /// Since when what goes next of it is unused.
    pub(crate) fn idle_since(&self) -> Instant {
        if self.under.is_some() { self.copied_at } else { self.last_used }
    }

    #[cfg(test)]
    pub(crate) fn under_size(&self) -> Option<[u32; 3]> {
        self.under.as_ref().map(|u| [u.texture.width(), u.texture.height(), u.texture.mip_level_count()])
    }
}

/// A pipeline of `module` drawing one strip per instance.
fn pipeline(device: &wgpu::Device, module: &wgpu::ShaderModule, label: &str, groups: &[Option<&wgpu::BindGroupLayout>], target: wgpu::ColorTargetState, (vertex, fragment): (&str, &str), instances: wgpu::VertexBufferLayout<'_>) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: groups, immediate_size: 0 });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState { module, entry_point: Some(vertex), buffers: &[Some(instances)], compilation_options: wgpu::PipelineCompilationOptions::default() },
        fragment: Some(wgpu::FragmentState { module, entry_point: Some(fragment), targets: &[Some(target)], compilation_options: wgpu::PipelineCompilationOptions::default() }),
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

fn rows<T>(attributes: &[wgpu::VertexAttribute]) -> wgpu::VertexBufferLayout<'_> {
    wgpu::VertexBufferLayout { array_stride: std::mem::size_of::<T>() as u64, step_mode: wgpu::VertexStepMode::Instance, attributes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ContentMask, LensOptics, point, size};

    pub(super) fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
        Bounds { origin: point(x.into(), y.into()), size: size(w.into(), h.into()) }
    }

    fn lens(order: u32, bounds: Bounds<ScaledPixels>, blur: f32) -> LensSprite {
        LensSprite {
            order,
            fade: 0,
            bounds,
            content_mask: ContentMask::rect(rect(0.0, 0.0, 400.0, 300.0)),
            body: bounds,
            corner_radii: Corners::all(8.0.into()),
            drop: Bounds::default(),
            drop_radius: 0.0.into(),
            opacity: 1.0,
            tint: [0; 4],
            optics: LensOptics { edge: 6.0.into(), bend: 4.0.into(), merge: 0.0.into(), blur: blur.into(), dispersion: 0.0, light: 0.0, shade: 0.0, band: gpui::GlassBand::CLEAR, magnify: 1.0 },
            scale: 1.0,
        }
    }

    fn plan(lenses: &[LensSprite], max_side: u32) -> Plan {
        let mut plan = Plan::default();
        plan.make(lenses, [400.0, 300.0], max_side);
        plan
    }

    #[test]
    fn lenses_of_an_order_share_a_round_and_rounds_share_the_texture() {
        let plan = plan(&[lens(3, rect(10.0, 10.0, 40.0, 20.0), 0.0), lens(3, rect(100.0, 10.0, 40.0, 20.0), 0.0), lens(5, rect(12.0, 12.0, 60.0, 30.0), 0.0)], 4096);
        assert_eq!(plan.rounds.iter().map(|r| (r.end, r.lenses.clone())).collect::<Vec<_>>(), [(2, 0..2), (3, 2..3)]);
        // Two of 42 x 22 (a pixel around each), then one of 62 x 32.
        assert_eq!(plan.size, [84, 32]);
        assert_eq!(plan.copies[1], Copy { from: [99, 9], to: [42, 0], size: [42, 22] });
        assert_eq!(plan.copies[2].to, [0, 0]);
    }

    #[test]
    fn copies_of_a_round_never_overlap_and_soft_ones_are_aligned() {
        let lenses: Vec<_> = (0..120).map(|i| lens(1, rect((i % 12) as f32 * 33.0, (i / 12) as f32 * 30.0, 30.0, 11.0 + (i % 5) as f32 * 4.0), if i % 3 == 0 { 3.0 } else { 0.0 })).collect();
        let plan = plan(&lenses, 4096);
        assert_eq!((plan.rounds.len(), plan.lenses.len()), (1, 120));
        for (i, a) in plan.copies.iter().enumerate() {
            assert!(a.to[0] + a.size[0] <= plan.size[0] && a.to[1] + a.size[1] <= plan.size[1]);
            assert!(a.from[0] + a.size[0] <= 400 && a.from[1] + a.size[1] <= 300, "inside the frame: {a:?}");
            if i % 3 == 0 {
                assert!(a.to.iter().all(|v| v % ALIGN == 0), "{a:?}");
            }
            for b in &plan.copies[..i] {
                assert!((0..2).any(|k| a.to[k] + a.size[k] <= b.to[k] || b.to[k] + b.size[k] <= a.to[k]), "{a:?} {b:?}");
            }
        }
        assert!(plan.size.iter().all(|side| side % ALIGN == 0));
    }

    #[test]
    fn a_full_round_goes_on_in_another() {
        let lenses: Vec<_> = (0..9).map(|_| lens(1, rect(0.0, 0.0, 120.0, 120.0), 0.0)).collect();
        let plan = plan(&lenses, 256);
        assert_eq!(plan.rounds.iter().map(|r| r.lenses.len()).collect::<Vec<_>>(), [4, 4, 1]);
        assert_eq!(plan.rounds.last().map(|r| r.end), Some(9));
        assert!(plan.size.iter().all(|side| *side <= 256));
    }

    #[test]
    fn what_cannot_be_drawn_is_left_out() {
        let nan = lens(1, rect(f32::NAN, 0.0, 10.0, 10.0), 0.0);
        let beside = lens(1, rect(500.0, 0.0, 10.0, 10.0), 0.0);
        let wide = lens(1, rect(0.0, 0.0, 400.0, 10.0), 0.0);
        assert!(self::plan(&[nan], 4096).lenses.is_empty());
        let plan = plan(&[nan, beside, wide], 256);
        assert!(plan.lenses.is_empty() && plan.copies.is_empty());
        assert_eq!(plan.rounds.last().map(|r| (r.end, r.lenses.len())), Some((3, 0)));
        // Partly outside the frame: only what is inside is copied.
        let plan = self::plan(&[lens(1, rect(-20.0, 290.0, 60.0, 60.0), 0.0)], 4096);
        assert_eq!(plan.copies, [Copy { from: [0, 289], to: [0, 0], size: [41, 11] }]);
    }

    #[test]
    fn glass_that_bends_nothing_copies_nothing() {
        let light = |x: f32| {
            let mut lens = lens(1, rect(x, 10.0, 30.0, 20.0), 0.0);
            (lens.optics.bend, lens.tint) = (0.0.into(), [255, 255, 255, 26]);
            lens
        };
        let plan = plan(&[light(0.0), lens(1, rect(50.0, 10.0, 30.0, 20.0), 0.0), light(100.0)], 4096);
        assert_eq!((plan.rounds.len(), plan.copies.len(), plan.lenses.len()), (1, 1, 3));
        assert_eq!((plan.rounds[0].lenses.clone(), plan.rounds[0].plain.clone()), (0..1, 1..3));
        assert_eq!(plan.lenses[0].area[0], 49.0, "the bending one first, as its copy is");
        assert_eq!(plan.size, [32, 22]);
    }

    #[test]
    fn light_alone_is_drawn_along_the_edges() {
        let card = |tint| {
            let mut lens = lens(1, rect(20.0, 20.0, 300.0, 200.0), 0.0);
            (lens.optics.bend, lens.tint) = (0.0.into(), [255, 255, 255, tint]);
            plan(&[lens], 4096)
        };
        assert_eq!(card(26).lenses.len(), 1, "a colour fills it");
        let parts = card(0);
        assert_eq!((parts.lenses.len(), parts.rounds[0].plain.clone()), (4, 0..4));
        let size = |a: [f32; 4]| (a[2] - a[0]) * (a[3] - a[1]);
        assert!(parts.lenses.iter().map(|l| size(l.area)).sum::<f32>() < 0.25 * 302.0 * 202.0);
        // None twice, and everything near an edge once.
        for (x, y) in [(20.5, 20.5), (170.5, 24.5), (27.5, 120.5), (319.5, 120.5), (22.5, 27.5), (170.5, 219.5)] {
            let hits = parts.lenses.iter().filter(|l| l.area[0] <= x && x < l.area[2] && l.area[1] <= y && y < l.area[3]).count();
            assert_eq!(hits, 1, "{x} {y}");
        }
    }

    #[test]
    fn too_many_lenses_end_with_the_last_one_drawn() {
        let lenses: Vec<_> = (0..MAX_PER_FRAME + 5).map(|_| lens(1, rect(0.0, 0.0, 10.0, 10.0), 0.0)).collect();
        assert_eq!(plan(&lenses, 4096).rounds.last().map(|r| r.end), Some(MAX_PER_FRAME));
    }

    #[test]
    fn softer_glass_uses_smaller_copies() {
        assert_eq!(softness(0.0), 0.0);
        assert_eq!(softness(0.5), 0.0);
        assert!(softness(2.0) > 1.0 && softness(4.0) > softness(2.0));
        assert_eq!(softness(1000.0), MAX_LEVELS as f32);
    }

    #[test]
    fn an_instance_is_thirteen_vectors() {
        assert_eq!(std::mem::size_of::<LensInstance>(), 208);
        assert_eq!(ATTRIBUTES.last().map(|a| a.offset), Some(192));
    }
}
