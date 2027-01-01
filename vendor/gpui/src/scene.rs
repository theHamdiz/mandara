// todo("windows"): remove
#![cfg_attr(windows, allow(dead_code))]

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AtlasTextureId, AtlasTile, Background, Bounds, ContentMask, Corners, EdgeFadeBand, Edges, Hsla,
    Pixels, Point, Radians, ScaledPixels, Size, TimedTransformation, bounds_tree::BoundsTree,
    point,
};
use smallvec::SmallVec;
use std::{
    fmt::Debug,
    iter::Peekable,
    ops::{Add, Range, Sub},
    slice,
    time::Duration,
};

#[allow(non_camel_case_types, unused)]
#[expect(missing_docs)]
pub type PathVertex_ScaledPixels = PathVertex<ScaledPixels>;

#[expect(missing_docs)]
pub type DrawOrder = u32;

/// Mandara patch: index into [`Scene::edge_fades`], packed into each GPU primitive's
/// existing padding word (`0` = no scroll edge fade).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct EdgeFadeId(pub u32);

impl EdgeFadeId {
    /// Sentinel indicating no edge fade is active.
    pub const NONE: Self = Self(0);
}

/// Mandara patch: capacity of the per-frame GPU scroll edge-fade table (`0` is reserved
/// for [`EdgeFadeId::NONE`], leaving 63 distinct fade entries per frame).
pub const MAX_EDGE_FADES: usize = 64;

/// Mandara patch: one parent-linked GPU edge-fade band in the per-frame uniform table
/// (32 bytes, 16-byte aligned for WGSL `var<uniform>` arrays).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
#[repr(C)]
pub struct EdgeFadeEntry {
    /// `[start_pos, start_len, end_pos, end_len]` in device pixels (positive lengths fade
    /// along Y; negative lengths fade along X).
    pub band: [f32; 4],
    /// `meta[0]` is the parent [`EdgeFadeId`] (`0` = none); `meta[1..4]` are zero padding.
    pub meta: [u32; 4],
}

/// A boolean stored as a `u32` so that GPU-facing structs contain no
/// compiler-inserted padding bytes, which would be undefined behavior to
/// reinterpret as `&[u8]` when writing instance buffers. Guaranteed to be
/// `0` or `1` by construction; shaders read it as a `u32`/`uint`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct PaddedBool32(u32);

impl From<bool> for PaddedBool32 {
    fn from(value: bool) -> Self {
        PaddedBool32(value as u32)
    }
}

#[derive(Default)]
#[expect(missing_docs)]
pub struct Scene {
    pub(crate) paint_operations: Vec<PaintOperation>,
    primitive_bounds: BoundsTree,
    /// Each active layer's order and (upright) bounds, and whether a turned
    /// sprite raised its order (Mandara patch 16).
    layer_stack: Vec<(DrawOrder, Bounds<ScaledPixels>, bool)>,
    pub shadows: Vec<Shadow>,
    pub quads: Vec<Quad>,
    pub paths: Vec<Path<ScaledPixels>>,
    pub underlines: Vec<Underline>,
    pub monochrome_sprites: Vec<MonochromeSprite>,
    pub subpixel_sprites: Vec<SubpixelSprite>,
    pub polychrome_sprites: Vec<PolychromeSprite>,
    pub surfaces: Vec<PaintSurface>,
    /// Mandara patch 7: full-surface image transitions ([`TransitionSprite`]).
    pub transitions: Vec<TransitionSprite>,
    /// Mandara patch 41: glass over what the frame has drawn so far.
    pub lenses: Vec<LensSprite>,
    /// Mandara patch 41: glass panes, and what they are made of (kept here,
    /// so that a frame with panes allocates nothing once warm).
    pub panes: Vec<PaneSprite>,
    pane_params: Vec<PaneParams>,
    pane_shapes: Vec<PaneShape<ScaledPixels>>,
    /// Mandara patch: per-frame parent-linked GPU scroll edge-fade table (empty when no
    /// scroll fades are active in the frame).
    edge_fades: Vec<EdgeFadeEntry>,
    sort_keys: Vec<(u64, u32)>,
    /// Mandara patch 25: quads, shadows and pictures outside their mask are
    /// kept too, so that the places of live ones don't depend on how far they
    /// reach just now.
    pub(crate) keep_clipped: bool,
    animations: Vec<SpriteAnimation>,
}

#[expect(missing_docs)]
impl Scene {
    pub fn clear(&mut self) {
        self.paint_operations.clear();
        self.primitive_bounds.clear();
        self.layer_stack.clear();
        self.paths.clear();
        self.shadows.clear();
        self.quads.clear();
        self.underlines.clear();
        self.monochrome_sprites.clear();
        self.subpixel_sprites.clear();
        self.polychrome_sprites.clear();
        self.surfaces.clear();
        self.transitions.clear();
        self.lenses.clear();
        self.panes.clear();
        self.pane_params.clear();
        self.pane_shapes.clear();
        self.edge_fades.clear();
        self.animations.clear();
    }

    /// Inserts a sprite that [`Self::advance_animations`] keeps moving. The
    /// sprite's color is taken as its color before the animation's alpha.
    pub(crate) fn insert_animated_sprite(
        &mut self,
        mut sprite: MonochromeSprite,
        mut animation: SpriteAnimation,
    ) {
        sprite.animation = SpriteAnimationId(self.animations.len() as u32);
        animation.base_color = sprite.color;
        if self.try_insert_primitive(sprite.into(), Some(animation.resting)) {
            self.animations.push(animation);
        }
    }

    /// Mandara patch 41: inserts a pane over `bounds`, made of `shapes`.
    pub fn insert_pane(
        &mut self,
        bounds: Bounds<ScaledPixels>,
        content_mask: ContentMask<ScaledPixels>,
        mut params: PaneParams,
        shapes: impl IntoIterator<Item = PaneShape<ScaledPixels>>,
    ) {
        let pane = PaneSprite {
            order: 0,
            index: self.pane_params.len() as u32,
            bounds,
            content_mask,
        };
        if !self.try_insert_primitive(pane.into(), None) {
            return;
        }
        let start = self.pane_shapes.len();
        self.pane_shapes.extend(shapes.into_iter().take(PANE_MAX_SHAPES));
        params.shapes = (start as u32, self.pane_shapes.len() as u32);
        self.pane_params.push(params);
    }

    /// Mandara patch 41: what `pane` is made of.
    pub fn pane(&self, pane: &PaneSprite) -> Option<(&PaneParams, &[PaneShape<ScaledPixels>])> {
        let params = self.pane_params.get(pane.index as usize)?;
        let (start, end) = params.shapes;
        Some((params, self.pane_shapes.get(start as usize..end as usize)?))
    }

    /// How long the window may wait between presents of this scene while only
    /// its animations need a frame: `None` when nothing in it animates, and
    /// zero when an animation wants every frame.
    pub(crate) fn animation_frame_interval(&self) -> Option<Duration> {
        self.animations
            .iter()
            .map(|animation| {
                animation
                    .transformation
                    .min_frame_interval()
                    .unwrap_or_default()
            })
            .min()
    }

    /// Moves every animated sprite to its pose at `elapsed` time on the app's
    /// synced animation clock, without the scene being rebuilt.
    pub(crate) fn advance_animations(&mut self, elapsed: Duration) {
        for animation in &self.animations {
            let Some(sprite) = self.monochrome_sprites.get_mut(animation.sprite_index) else {
                continue;
            };
            let pose = animation.transformation.at(elapsed);
            sprite.transformation = animation
                .resting
                .compose(pose.into_matrix(animation.center, animation.scale_factor));
            sprite.color = animation.base_color.opacity(pose.alpha_factor());
        }
    }

    pub fn len(&self) -> usize {
        self.paint_operations.len()
    }

    /// Mandara patch: frees the spare room a larger frame left behind.
    pub fn shrink_to_fit(&mut self) {
        self.paint_operations.shrink_to_fit();
        self.primitive_bounds.shrink_to_fit();
        self.layer_stack.shrink_to_fit();
        self.paths.shrink_to_fit();
        self.shadows.shrink_to_fit();
        self.quads.shrink_to_fit();
        self.underlines.shrink_to_fit();
        self.monochrome_sprites.shrink_to_fit();
        self.subpixel_sprites.shrink_to_fit();
        self.polychrome_sprites.shrink_to_fit();
        self.surfaces.shrink_to_fit();
        self.transitions.shrink_to_fit();
        self.lenses.shrink_to_fit();
        self.panes.shrink_to_fit();
        self.pane_params.shrink_to_fit();
        self.pane_shapes.shrink_to_fit();
        self.edge_fades.shrink_to_fit();
        self.sort_keys = Vec::new();
        self.animations.shrink_to_fit();
    }

    pub fn push_layer(&mut self, bounds: Bounds<ScaledPixels>) {
        let order = self.primitive_bounds.insert(bounds);
        self.layer_stack.push((order, bounds, false));
        self.paint_operations
            .push(PaintOperation::StartLayer(bounds));
    }

    pub fn pop_layer(&mut self) {
        // Mandara patch 16: a layer a turned sprite raised covers its bounds
        // at the order it ended at, so what is painted after it over them
        // goes over all of it (once, here, not at every raise).
        if let Some((order, bounds, true)) = self.layer_stack.pop() {
            self.primitive_bounds.insert_with_order(bounds, order);
        }
        self.paint_operations.push(PaintOperation::EndLayer);
    }

    /// Mandara patch: returns the per-frame scroll edge-fade uniform table (empty when
    /// no fades were interned in this frame).
    pub fn edge_fades(&self) -> &[EdgeFadeEntry] {
        &self.edge_fades
    }

    /// Mandara patch: interns a single device-pixel edge-fade band chained onto `parent`,
    /// deduplicating identical `(band, parent)` entries and saturating gracefully at
    /// [`MAX_EDGE_FADES`].
    pub fn intern_edge_fade_entry(
        &mut self,
        band: EdgeFadeBand<ScaledPixels>,
        parent: EdgeFadeId,
    ) -> EdgeFadeId {
        if band.is_empty() {
            return parent;
        }
        let raw = band.to_raw();
        let raw_bits = raw.map(f32::to_bits);
        for (index, entry) in self.edge_fades.iter().enumerate().skip(1) {
            if entry.band.map(f32::to_bits) == raw_bits && entry.meta[0] == parent.0 {
                return EdgeFadeId(index as u32);
            }
        }
        if self.edge_fades.is_empty() {
            self.edge_fades.push(EdgeFadeEntry::default());
        }
        if self.edge_fades.len() >= MAX_EDGE_FADES {
            return parent;
        }
        let id = EdgeFadeId(self.edge_fades.len() as u32);
        self.edge_fades.push(EdgeFadeEntry {
            band: raw,
            meta: [parent.0, 0, 0, 0],
        });
        id
    }

    /// Mandara patch: interns an ordered outermost-to-innermost slice of device-pixel
    /// edge-fade bands into a parent-linked chain, returning [`EdgeFadeId::NONE`] when
    /// empty (with zero allocations).
    pub fn intern_edge_fade_chain(&mut self, chain: &[EdgeFadeBand<ScaledPixels>]) -> EdgeFadeId {
        let mut id = EdgeFadeId::NONE;
        for band in chain {
            id = self.intern_edge_fade_entry(*band, id);
        }
        id
    }

    /// Mandara patch: remaps a fade id from `prev_scene` into `self` during [`Self::replay`]
    /// and live quad updates (`window/live.rs`).
    pub(crate) fn remap_edge_fade_id(
        &mut self,
        old_id: EdgeFadeId,
        prev_scene: &Scene,
    ) -> EdgeFadeId {
        if old_id == EdgeFadeId::NONE {
            return EdgeFadeId::NONE;
        }
        let mut bands = SmallVec::<[EdgeFadeBand<ScaledPixels>; 4]>::new();
        let mut cursor = old_id.0 as usize;
        for _ in 0..MAX_EDGE_FADES {
            if cursor == 0 || cursor >= prev_scene.edge_fades.len() {
                break;
            }
            let entry = prev_scene.edge_fades[cursor];
            bands.push(EdgeFadeBand {
                start_pos: ScaledPixels(entry.band[0]),
                start_len: ScaledPixels(entry.band[1]),
                end_pos: ScaledPixels(entry.band[2]),
                end_len: ScaledPixels(entry.band[3]),
            });
            cursor = entry.meta[0] as usize;
        }
        bands.reverse();
        self.intern_edge_fade_chain(&bands)
    }

    pub fn insert_primitive(&mut self, primitive: impl Into<Primitive>) {
        self.try_insert_primitive(primitive.into(), None);
    }

    /// Mandara patch: stamps `fade_id` into the primitive's padding slot and inserts it.
    pub fn insert_primitive_with_edge_fade(
        &mut self,
        primitive: impl Into<Primitive>,
        fade_id: EdgeFadeId,
    ) {
        let mut primitive = primitive.into();
        primitive.set_edge_fade_id(fade_id);
        self.try_insert_primitive(primitive, None);
    }

    /// Mandara patch 43: a few boxes around all the scene draws, in device
    /// pixels. What they leave out stays as clear as the surface was. Read
    /// from the primitives as they are now: some move without being inserted
    /// again.
    pub fn drawn_areas(&self) -> DrawnAreas {
        let mut areas = DrawnAreas::default();
        let mut add = |bounds: Bounds<ScaledPixels>, mask: &ContentMask<ScaledPixels>, reach: f32| {
            let mask = &mask.bounds;
            let (left, top) = ((bounds.left().0 - reach).max(mask.left().0), (bounds.top().0 - reach).max(mask.top().0));
            let (right, bottom) = ((bounds.right().0 + reach).min(mask.right().0), (bounds.bottom().0 + reach).min(mask.bottom().0));
            if left < right && top < bottom {
                areas.add([left, top, right, bottom]);
            }
        };
        self.quads.iter().filter(|it| !it.background.is_transparent() || it.border_color.a > 0.0).for_each(|it| add(it.bounds, &it.content_mask, 0.0));
        // (An inset shadow's own bounds are the hole in it.)
        self.shadows.iter().for_each(|it| if it.inset == 0 { add(it.bounds, &it.content_mask, it.blur_radius.0 * SHADOW_REACH) } else { add(it.element_bounds, &it.content_mask, 0.0) });
        self.paths.iter().for_each(|it| add(it.bounds, &it.content_mask, 0.0));
        self.underlines.iter().for_each(|it| add(it.bounds, &it.content_mask, 0.0));
        self.monochrome_sprites.iter().for_each(|it| add(turned_hull(it.bounds, &it.transformation, TURNED_SPRITE_MARGIN), &it.content_mask, 0.0));
        self.subpixel_sprites.iter().for_each(|it| add(turned_hull(it.bounds, &it.transformation, TURNED_SPRITE_MARGIN), &it.content_mask, 0.0));
        self.polychrome_sprites.iter().for_each(|it| add(it.drawn_bounds(), &it.content_mask, 0.0));
        self.surfaces.iter().for_each(|it| add(it.bounds, &it.content_mask, 0.0));
        self.transitions.iter().for_each(|it| add(it.bounds, &it.content_mask, 0.0));
        self.lenses.iter().for_each(|it| add(it.bounds, &it.content_mask, 0.0));
        self.panes.iter().for_each(|it| add(it.bounds, &it.content_mask, 0.0));
        areas
    }

    /// Returns whether the primitive was kept, rather than clipped away. An
    /// animated sprite is placed by its bounds under `resting` instead of its
    /// pose of the moment, which may be a scale of zero.
    fn try_insert_primitive(
        &mut self,
        mut primitive: Primitive,
        resting: Option<TransformationMatrix>,
    ) -> bool {
        // Mandara patch 16: a turned image, glyph or icon is culled and
        // ordered by where it is drawn, not by its upright bounds.
        let (bounds, turned) = match &primitive {
            Primitive::PolychromeSprite(sprite) => (sprite.drawn_bounds(), sprite.transformation != TransformationMatrix::unit()),
            Primitive::MonochromeSprite(sprite) => {
                let transformation = resting.unwrap_or(sprite.transformation);
                (turned_hull(sprite.bounds, &transformation, 0.0), transformation != TransformationMatrix::unit())
            }
            Primitive::SubpixelSprite(sprite) => (turned_hull(sprite.bounds, &sprite.transformation, 0.0), sprite.transformation != TransformationMatrix::unit()),
            other => (*other.bounds(), false),
        };
        let clipped_bounds = bounds.intersect(&primitive.content_mask().bounds);

        if clipped_bounds.is_empty() && !(self.keep_clipped && matches!(primitive, Primitive::Quad(_) | Primitive::Shadow(_) | Primitive::MonochromeSprite(_) | Primitive::PolychromeSprite(_))) {
            return false;
        }

        let order = match self.layer_stack.last() {
            Some(&(order, layer, _)) if turned && !covers(&layer, &clipped_bounds) => {
                // Mandara patch 16: a layer is ordered by its upright bounds;
                // a turned sprite in it can reach past them, over content
                // painted before the layer that may even share its order
                // (and would draw over the sprite: kinds draw in a fixed
                // order within one). So the sprite is ordered over all that
                // lies under its footprint, and the layer goes on at that
                // order: what it paints later (upright or not) keeps its
                // place over the sprite, as within any layer. The footprint
                // joins the order tree at that order (one insert, as any
                // primitive outside a layer costs), and the layer's bounds
                // do at the order it ends at when it is popped, so a later
                // primitive over either is ordered over both. Upright
                // primitives in a layer no sprite turned out of keep the
                // layer's order and coverage, as upstream.
                let under = self.primitive_bounds.max_order_under(&clipped_bounds);
                if under >= order {
                    let raised = under + 1;
                    if let Some(top) = self.layer_stack.last_mut() {
                        top.0 = raised;
                        top.2 = true;
                    }
                    self.primitive_bounds.insert_with_order(clipped_bounds, raised);
                    raised
                } else {
                    self.primitive_bounds.insert_with_order(clipped_bounds, order);
                    order
                }
            }
            Some(&(order, _, _)) => order,
            None => self.primitive_bounds.insert(clipped_bounds),
        };
        match &mut primitive {
            Primitive::Shadow(shadow) => {
                shadow.order = order;
                self.shadows.push(*shadow);
            }
            Primitive::Quad(quad) => {
                quad.order = order;
                self.quads.push(*quad);
            }
            Primitive::Path(path) => {
                path.order = order;
                path.id = PathId(self.paths.len());
                self.paths.push(path.clone());
            }
            Primitive::Underline(underline) => {
                underline.order = order;
                self.underlines.push(*underline);
            }
            Primitive::MonochromeSprite(sprite) => {
                sprite.order = order;
                self.monochrome_sprites.push(*sprite);
            }
            Primitive::SubpixelSprite(sprite) => {
                sprite.order = order;
                self.subpixel_sprites.push(*sprite);
            }
            Primitive::PolychromeSprite(sprite) => {
                sprite.order = order;
                self.polychrome_sprites.push(*sprite);
            }
            Primitive::Surface(surface) => {
                surface.order = order;
                self.surfaces.push(surface.clone());
            }
            Primitive::Transition(transition) => {
                transition.order = order;
                self.transitions.push(**transition);
            }
            Primitive::Lens(lens) => {
                lens.order = order;
                self.lenses.push(*lens);
            }
            Primitive::Pane(pane) => {
                pane.order = order;
                self.panes.push(*pane);
            }
        }
        self.paint_operations
            .push(PaintOperation::Primitive(primitive));
        true
    }

    pub fn replay(&mut self, range: Range<usize>, prev_scene: &Scene) {
        for operation in &prev_scene.paint_operations[range] {
            match operation {
                PaintOperation::Primitive(primitive) => {
                    // Mandara patch: remap any scroll edge-fade chain into this scene's table.
                    let mut primitive = primitive.clone();
                    let old_fade_id = primitive.edge_fade_id();
                    if old_fade_id != EdgeFadeId::NONE {
                        let new_fade_id = self.remap_edge_fade_id(old_fade_id, prev_scene);
                        primitive.set_edge_fade_id(new_fade_id);
                    }
                    // Animation ids index the scene they were inserted into.
                    if let Primitive::MonochromeSprite(sprite) = primitive
                        && let Some(animation) =
                            prev_scene.animations.get(sprite.animation.0 as usize)
                    {
                        self.insert_animated_sprite(sprite, *animation);
                    } else if let Primitive::Pane(pane) = primitive {
                        // Mandara patch 41: so do panes their shapes.
                        if let Some((params, shapes)) = prev_scene.pane(&pane) {
                            self.insert_pane(pane.bounds, pane.content_mask, *params, shapes.iter().copied());
                        }
                    } else {
                        self.insert_primitive(primitive);
                    }
                }
                PaintOperation::StartLayer(bounds) => self.push_layer(*bounds),
                PaintOperation::EndLayer => self.pop_layer(),
            }
        }
    }

    pub fn finish(&mut self) {
        // Mandara patch 32: kept between frames, so sorting allocates nothing.
        let keys = &mut self.sort_keys;
        sort_in_place(&mut self.shadows, keys, |shadow| (shadow.order, 0));
        sort_in_place(&mut self.quads, keys, |quad| (quad.order, 0));
        self.paths.sort_by_key(|path| path.order);
        sort_in_place(&mut self.underlines, keys, |underline| (underline.order, 0));
        sort_in_place(&mut self.monochrome_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        sort_in_place(&mut self.subpixel_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        sort_in_place(&mut self.polychrome_sprites, keys, |sprite| {
            (sprite.order, sprite.tile.texture_id.index)
        });
        self.surfaces.sort_by_key(|surface| surface.order);
        self.transitions.sort_by_key(|transition| transition.order);
        sort_in_place(&mut self.lenses, keys, |lens| (lens.order, 0));
        sort_in_place(&mut self.panes, keys, |pane| (pane.order, 0));

        // Sorting moved the sprites, so animations learn where theirs ended up.
        if !self.animations.is_empty() {
            for (index, sprite) in self.monochrome_sprites.iter().enumerate() {
                if let Some(animation) = self.animations.get_mut(sprite.animation.0 as usize) {
                    animation.sprite_index = index;
                }
            }
        }
    }

    #[cfg_attr(
        all(
            any(target_os = "linux", target_os = "freebsd"),
            not(any(feature = "x11", feature = "wayland"))
        ),
        allow(dead_code)
    )]
    pub fn batches(&self) -> impl Iterator<Item = PrimitiveBatch> + '_ {
        BatchIterator {
            shadows_start: 0,
            shadows_iter: self.shadows.iter().peekable(),
            quads_start: 0,
            quads_iter: self.quads.iter().peekable(),
            paths_start: 0,
            paths_iter: self.paths.iter().peekable(),
            underlines_start: 0,
            underlines_iter: self.underlines.iter().peekable(),
            monochrome_sprites_start: 0,
            monochrome_sprites_iter: self.monochrome_sprites.iter().peekable(),
            subpixel_sprites_start: 0,
            subpixel_sprites_iter: self.subpixel_sprites.iter().peekable(),
            polychrome_sprites_start: 0,
            polychrome_sprites_iter: self.polychrome_sprites.iter().peekable(),
            surfaces_start: 0,
            surfaces_iter: self.surfaces.iter().peekable(),
            transitions_start: 0,
            transitions_iter: self.transitions.iter().peekable(),
            lenses_start: 0,
            lenses_iter: self.lenses.iter().peekable(),
            panes_start: 0,
            panes_iter: self.panes.iter().peekable(),
        }
    }
}

/// Sorts small `(key, index)` pairs instead of the primitives themselves, then moves each
/// primitive into place once. Primitives are large, so a comparison sort that shuffles them
/// directly spends most of its time copying. Ties keep insertion order, as `sort_by_key`
/// does, because the index is part of what is sorted.
fn sort_in_place<T: Copy>(
    primitives: &mut [T],
    keys: &mut Vec<(u64, u32)>,
    key: impl Fn(&T) -> (u32, u32),
) {
    if primitives.is_sorted_by_key(&key) {
        return;
    }
    keys.clear();
    keys.extend(primitives.iter().enumerate().map(|(index, primitive)| {
        let (major, minor) = key(primitive);
        ((major as u64) << 32 | minor as u64, index as u32)
    }));
    keys.sort_unstable();

    // `keys[target].1` is the source index for `target`. Follow each cycle of that
    // permutation, marking visited slots by pointing them at themselves.
    for start in 0..primitives.len() {
        if keys[start].1 as usize == start {
            continue;
        }
        let displaced = primitives[start];
        let mut target = start;
        loop {
            let source = keys[target].1 as usize;
            keys[target].1 = target as u32;
            if source == start {
                primitives[target] = displaced;
                break;
            }
            primitives[target] = primitives[source];
            target = source;
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
pub(crate) enum PrimitiveKind {
    Shadow,
    #[default]
    Quad,
    Path,
    Underline,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite,
    Surface,
    Transition,
    Pane,
    // Last: a lens shows everything else of its order.
    Lens,
}

pub(crate) enum PaintOperation {
    Primitive(Primitive),
    StartLayer(Bounds<ScaledPixels>),
    EndLayer,
}

#[derive(Clone)]
#[expect(missing_docs)]
pub enum Primitive {
    Shadow(Shadow),
    Quad(Quad),
    Path(Path<ScaledPixels>),
    Underline(Underline),
    MonochromeSprite(MonochromeSprite),
    SubpixelSprite(SubpixelSprite),
    PolychromeSprite(PolychromeSprite),
    Surface(PaintSurface),
    /// Mandara patch 14: boxed, as the sprite (about 270 bytes) is larger than
    /// every other variant and would grow each primitive of the frame.
    Transition(Box<TransitionSprite>),
    /// Mandara patch 41.
    Lens(LensSprite),
    /// Mandara patch 41: only its place; the scene keeps the rest.
    Pane(PaneSprite),
}

#[expect(missing_docs)]
impl Primitive {
    pub fn bounds(&self) -> &Bounds<ScaledPixels> {
        match self {
            // Mandara patch 32: an inset shadow covers the element, also when its
            // spread leaves no hole (then `bounds` is empty).
            Primitive::Shadow(shadow) if shadow.inset != 0 => &shadow.element_bounds,
            Primitive::Shadow(shadow) => &shadow.bounds,
            Primitive::Quad(quad) => &quad.bounds,
            Primitive::Path(path) => &path.bounds,
            Primitive::Underline(underline) => &underline.bounds,
            Primitive::MonochromeSprite(sprite) => &sprite.bounds,
            Primitive::SubpixelSprite(sprite) => &sprite.bounds,
            Primitive::PolychromeSprite(sprite) => &sprite.bounds,
            Primitive::Surface(surface) => &surface.bounds,
            Primitive::Transition(transition) => &transition.bounds,
            Primitive::Lens(lens) => &lens.bounds,
            Primitive::Pane(pane) => &pane.bounds,
        }
    }

    pub fn content_mask(&self) -> &ContentMask<ScaledPixels> {
        match self {
            Primitive::Shadow(shadow) => &shadow.content_mask,
            Primitive::Quad(quad) => &quad.content_mask,
            Primitive::Path(path) => &path.content_mask,
            Primitive::Underline(underline) => &underline.content_mask,
            Primitive::MonochromeSprite(sprite) => &sprite.content_mask,
            Primitive::SubpixelSprite(sprite) => &sprite.content_mask,
            Primitive::PolychromeSprite(sprite) => &sprite.content_mask,
            Primitive::Surface(surface) => &surface.content_mask,
            Primitive::Transition(transition) => &transition.content_mask,
            Primitive::Lens(lens) => &lens.content_mask,
            Primitive::Pane(pane) => &pane.content_mask,
        }
    }

    /// Mandara patch: returns the packed scroll edge-fade table id for this primitive.
    pub fn edge_fade_id(&self) -> EdgeFadeId {
        match self {
            Primitive::Shadow(shadow) => EdgeFadeId(shadow.pad),
            Primitive::Quad(quad) => EdgeFadeId(quad.background.edge_fade_id()),
            Primitive::Path(path) => path.edge_fade_id,
            Primitive::Underline(underline) => EdgeFadeId(underline.pad),
            Primitive::MonochromeSprite(sprite) => EdgeFadeId(sprite.tile.padding),
            Primitive::SubpixelSprite(sprite) => EdgeFadeId(sprite.tile.padding),
            Primitive::PolychromeSprite(sprite) => EdgeFadeId(sprite.pad),
            Primitive::Lens(lens) => EdgeFadeId(lens.fade),
            Primitive::Surface(_) | Primitive::Transition(_) | Primitive::Pane(_) => EdgeFadeId::NONE,
        }
    }

    /// Mandara patch: packs `fade_id` into this primitive's existing alignment padding slot.
    pub fn set_edge_fade_id(&mut self, fade_id: EdgeFadeId) {
        match self {
            Primitive::Shadow(shadow) => shadow.pad = fade_id.0,
            Primitive::Quad(quad) => quad.background.set_edge_fade_id(fade_id.0),
            Primitive::Path(path) => path.edge_fade_id = fade_id,
            Primitive::Underline(underline) => underline.pad = fade_id.0,
            Primitive::MonochromeSprite(sprite) => sprite.tile.padding = fade_id.0,
            Primitive::SubpixelSprite(sprite) => sprite.tile.padding = fade_id.0,
            Primitive::PolychromeSprite(sprite) => sprite.pad = fade_id.0,
            Primitive::Lens(lens) => lens.fade = fade_id.0,
            Primitive::Surface(_) | Primitive::Transition(_) | Primitive::Pane(_) => {}
        }
    }
}

#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
struct BatchIterator<'a> {
    shadows_start: usize,
    shadows_iter: Peekable<slice::Iter<'a, Shadow>>,
    quads_start: usize,
    quads_iter: Peekable<slice::Iter<'a, Quad>>,
    paths_start: usize,
    paths_iter: Peekable<slice::Iter<'a, Path<ScaledPixels>>>,
    underlines_start: usize,
    underlines_iter: Peekable<slice::Iter<'a, Underline>>,
    monochrome_sprites_start: usize,
    monochrome_sprites_iter: Peekable<slice::Iter<'a, MonochromeSprite>>,
    subpixel_sprites_start: usize,
    subpixel_sprites_iter: Peekable<slice::Iter<'a, SubpixelSprite>>,
    polychrome_sprites_start: usize,
    polychrome_sprites_iter: Peekable<slice::Iter<'a, PolychromeSprite>>,
    surfaces_start: usize,
    surfaces_iter: Peekable<slice::Iter<'a, PaintSurface>>,
    transitions_start: usize,
    transitions_iter: Peekable<slice::Iter<'a, TransitionSprite>>,
    lenses_start: usize,
    lenses_iter: Peekable<slice::Iter<'a, LensSprite>>,
    panes_start: usize,
    panes_iter: Peekable<slice::Iter<'a, PaneSprite>>,
}

impl<'a> Iterator for BatchIterator<'a> {
    type Item = PrimitiveBatch;

    fn next(&mut self) -> Option<Self::Item> {
        let mut orders_and_kinds = [
            (
                self.shadows_iter.peek().map(|s| s.order),
                PrimitiveKind::Shadow,
            ),
            (self.quads_iter.peek().map(|q| q.order), PrimitiveKind::Quad),
            (self.paths_iter.peek().map(|q| q.order), PrimitiveKind::Path),
            (
                self.underlines_iter.peek().map(|u| u.order),
                PrimitiveKind::Underline,
            ),
            (
                self.monochrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::MonochromeSprite,
            ),
            (
                self.subpixel_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::SubpixelSprite,
            ),
            (
                self.polychrome_sprites_iter.peek().map(|s| s.order),
                PrimitiveKind::PolychromeSprite,
            ),
            (
                self.surfaces_iter.peek().map(|s| s.order),
                PrimitiveKind::Surface,
            ),
            (
                self.transitions_iter.peek().map(|t| t.order),
                PrimitiveKind::Transition,
            ),
            (self.panes_iter.peek().map(|l| l.order), PrimitiveKind::Pane),
            (self.lenses_iter.peek().map(|l| l.order), PrimitiveKind::Lens),
        ];
        orders_and_kinds.sort_by_key(|(order, kind)| (order.unwrap_or(u32::MAX), *kind));

        let first = orders_and_kinds[0];
        let second = orders_and_kinds[1];
        let (batch_kind, max_order_and_kind) = if first.0.is_some() {
            (first.1, (second.0.unwrap_or(u32::MAX), second.1))
        } else {
            return None;
        };

        match batch_kind {
            PrimitiveKind::Shadow => {
                let shadows_start = self.shadows_start;
                let mut shadows_end = shadows_start + 1;
                self.shadows_iter.next();
                while self
                    .shadows_iter
                    .next_if(|shadow| (shadow.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    shadows_end += 1;
                }
                self.shadows_start = shadows_end;
                Some(PrimitiveBatch::Shadows(shadows_start..shadows_end))
            }
            PrimitiveKind::Quad => {
                let quads_start = self.quads_start;
                let mut quads_end = quads_start + 1;
                self.quads_iter.next();
                while self
                    .quads_iter
                    .next_if(|quad| (quad.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    quads_end += 1;
                }
                self.quads_start = quads_end;
                Some(PrimitiveBatch::Quads(quads_start..quads_end))
            }
            PrimitiveKind::Path => {
                let paths_start = self.paths_start;
                let mut paths_end = paths_start + 1;
                self.paths_iter.next();
                while self
                    .paths_iter
                    .next_if(|path| (path.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    paths_end += 1;
                }
                self.paths_start = paths_end;
                Some(PrimitiveBatch::Paths(paths_start..paths_end))
            }
            PrimitiveKind::Underline => {
                let underlines_start = self.underlines_start;
                let mut underlines_end = underlines_start + 1;
                self.underlines_iter.next();
                while self
                    .underlines_iter
                    .next_if(|underline| (underline.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    underlines_end += 1;
                }
                self.underlines_start = underlines_end;
                Some(PrimitiveBatch::Underlines(underlines_start..underlines_end))
            }
            PrimitiveKind::MonochromeSprite => {
                let texture_id = self.monochrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.monochrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.monochrome_sprites_iter.next();
                while self
                    .monochrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.monochrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::SubpixelSprite => {
                let texture_id = self.subpixel_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.subpixel_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.subpixel_sprites_iter.next();
                while self
                    .subpixel_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.subpixel_sprites_start = sprites_end;
                Some(PrimitiveBatch::SubpixelSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::PolychromeSprite => {
                let texture_id = self.polychrome_sprites_iter.peek().unwrap().tile.texture_id;
                let sprites_start = self.polychrome_sprites_start;
                let mut sprites_end = sprites_start + 1;
                self.polychrome_sprites_iter.next();
                while self
                    .polychrome_sprites_iter
                    .next_if(|sprite| {
                        (sprite.order, batch_kind) < max_order_and_kind
                            && sprite.tile.texture_id == texture_id
                    })
                    .is_some()
                {
                    sprites_end += 1;
                }
                self.polychrome_sprites_start = sprites_end;
                Some(PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    range: sprites_start..sprites_end,
                })
            }
            PrimitiveKind::Surface => {
                let surfaces_start = self.surfaces_start;
                let mut surfaces_end = surfaces_start + 1;
                self.surfaces_iter.next();
                while self
                    .surfaces_iter
                    .next_if(|surface| (surface.order, batch_kind) < max_order_and_kind)
                    .is_some()
                {
                    surfaces_end += 1;
                }
                self.surfaces_start = surfaces_end;
                Some(PrimitiveBatch::Surfaces(surfaces_start..surfaces_end))
            }
            // Each transition samples its own textures: one per batch.
            PrimitiveKind::Transition => {
                let start = self.transitions_start;
                self.transitions_iter.next();
                self.transitions_start = start + 1;
                Some(PrimitiveBatch::Transitions(start..start + 1))
            }
            // One order per batch: a lens over another shows it bent.
            PrimitiveKind::Lens => {
                let start = self.lenses_start;
                let order = self.lenses_iter.next().map(|lens| lens.order);
                let mut end = start + 1;
                while self.lenses_iter.next_if(|lens| Some(lens.order) == order).is_some() {
                    end += 1;
                }
                self.lenses_start = end;
                Some(PrimitiveBatch::Lenses(start..end))
            }
            // Each pane has uniforms of its own: one per batch.
            PrimitiveKind::Pane => {
                let start = self.panes_start;
                self.panes_iter.next();
                self.panes_start = start + 1;
                Some(PrimitiveBatch::Panes(start..start + 1))
            }
        }
    }
}

#[derive(Debug)]
#[cfg_attr(
    all(
        any(target_os = "linux", target_os = "freebsd"),
        not(any(feature = "x11", feature = "wayland"))
    ),
    allow(dead_code)
)]
#[allow(missing_docs)]
pub enum PrimitiveBatch {
    Shadows(Range<usize>),
    Quads(Range<usize>),
    Paths(Range<usize>),
    Underlines(Range<usize>),
    MonochromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    SubpixelSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    PolychromeSprites {
        texture_id: AtlasTextureId,
        range: Range<usize>,
    },
    Surfaces(Range<usize>),
    /// Mandara patch 7: always a single [`TransitionSprite`].
    Transitions(Range<usize>),
    /// Mandara patch 41: lenses of one order, so none covers another.
    Lenses(Range<usize>),
    /// Mandara patch 41: always a single [`PaneSprite`].
    Panes(Range<usize>),
}

impl PrimitiveBatch {
    #[expect(missing_docs)]
    pub fn label(&self) -> String {
        match self {
            Self::Shadows(range) => format!("shadows ({})", range.len()),
            Self::Quads(range) => format!("quads ({})", range.len()),
            Self::Paths(range) => format!("paths ({})", range.len()),
            Self::Underlines(range) => format!("underlines ({})", range.len()),
            Self::MonochromeSprites { texture_id, range } => {
                format!(
                    "monochrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::SubpixelSprites { texture_id, range } => {
                format!(
                    "subpixel sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::PolychromeSprites { texture_id, range } => {
                format!(
                    "polychrome sprites ({}) on atlas {}",
                    range.len(),
                    texture_id.index
                )
            }
            Self::Surfaces(range) => format!("surfaces ({})", range.len()),
            Self::Transitions(range) => format!("transitions ({})", range.len()),
            Self::Lenses(range) => format!("lenses ({})", range.len()),
            Self::Panes(range) => format!("panes ({})", range.len()),
        }
    }
}

#[derive(Default, Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Quad {
    pub order: DrawOrder,
    pub border_style: BorderStyle,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub background: Background,
    pub border_color: Hsla,
    pub corner_radii: Corners<ScaledPixels>,
    pub border_widths: Edges<ScaledPixels>,
}

impl From<Quad> for Primitive {
    fn from(quad: Quad) -> Self {
        Primitive::Quad(quad)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Underline {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub thickness: ScaledPixels,
    pub wavy: PaddedBool32,
}

impl From<Underline> for Primitive {
    fn from(underline: Underline) -> Self {
        Primitive::Underline(underline)
    }
}

#[derive(Debug, Copy, Clone)]
#[repr(C)]
#[expect(missing_docs)]
pub struct Shadow {
    pub order: DrawOrder,
    pub blur_radius: ScaledPixels,
    pub bounds: Bounds<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub element_bounds: Bounds<ScaledPixels>,
    pub element_corner_radii: Corners<ScaledPixels>,
    /// 0 = drop shadow (rendered outside the element), 1 = inset shadow (rendered inside).
    pub inset: u32,
    pub pad: u32, // align to 8 bytes
}

impl From<Shadow> for Primitive {
    fn from(shadow: Shadow) -> Self {
        Primitive::Shadow(shadow)
    }
}

/// The style of a border.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[repr(C)]
pub enum BorderStyle {
    /// A solid border.
    #[default]
    Solid = 0,
    /// A dashed border.
    Dashed = 1,
}

/// A data type representing a 2 dimensional transformation that can be applied to an element.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct TransformationMatrix {
    /// 2x2 matrix containing rotation and scale,
    /// stored row-major
    pub rotation_scale: [[f32; 2]; 2],
    /// translation vector
    pub translation: [f32; 2],
}

impl Eq for TransformationMatrix {}

impl TransformationMatrix {
    /// The unit matrix, has no effect.
    pub fn unit() -> Self {
        Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [0.0, 0.0],
        }
    }

    /// Move the origin by a given point
    pub fn translate(mut self, point: Point<ScaledPixels>) -> Self {
        self.compose(Self {
            rotation_scale: [[1.0, 0.0], [0.0, 1.0]],
            translation: [point.x.0, point.y.0],
        })
    }

    /// Clockwise rotation in radians around the origin
    pub fn rotate(self, angle: Radians) -> Self {
        self.compose(Self {
            rotation_scale: [
                [angle.0.cos(), -angle.0.sin()],
                [angle.0.sin(), angle.0.cos()],
            ],
            translation: [0.0, 0.0],
        })
    }

    /// Scale around the origin
    pub fn scale(self, size: Size<f32>) -> Self {
        self.compose(Self {
            rotation_scale: [[size.width, 0.0], [0.0, size.height]],
            translation: [0.0, 0.0],
        })
    }

    /// Perform matrix multiplication with another transformation
    /// to produce a new transformation that is the result of
    /// applying both transformations: first, `other`, then `self`.
    #[inline]
    pub fn compose(self, other: TransformationMatrix) -> TransformationMatrix {
        if other == Self::unit() {
            return self;
        }
        // Perform matrix multiplication
        TransformationMatrix {
            rotation_scale: [
                [
                    self.rotation_scale[0][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][0],
                    self.rotation_scale[0][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[0][1] * other.rotation_scale[1][1],
                ],
                [
                    self.rotation_scale[1][0] * other.rotation_scale[0][0]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][0],
                    self.rotation_scale[1][0] * other.rotation_scale[0][1]
                        + self.rotation_scale[1][1] * other.rotation_scale[1][1],
                ],
            ],
            translation: [
                self.translation[0]
                    + self.rotation_scale[0][0] * other.translation[0]
                    + self.rotation_scale[0][1] * other.translation[1],
                self.translation[1]
                    + self.rotation_scale[1][0] * other.translation[0]
                    + self.rotation_scale[1][1] * other.translation[1],
            ],
        }
    }

    /// Apply transformation to a point, mainly useful for debugging
    pub fn apply(&self, point: Point<Pixels>) -> Point<Pixels> {
        let input = [point.x.0, point.y.0];
        let mut output = self.translation;
        for (i, output_cell) in output.iter_mut().enumerate() {
            for (k, input_cell) in input.iter().enumerate() {
                *output_cell += self.rotation_scale[i][k] * *input_cell;
            }
        }
        Point::new(output[0].into(), output[1].into())
    }
}

impl Default for TransformationMatrix {
    fn default() -> Self {
        Self::unit()
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct MonochromeSprite {
    pub order: DrawOrder,
    pub animation: SpriteAnimationId,
    pub tile: AtlasTile,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub transformation: TransformationMatrix,
}

/// Refers to an animation of the scene a sprite is inserted into.
///
/// A single `u32` so it fits the sprite's existing padding and leaves the
/// instance layout unchanged on every backend; renderers ignore it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct SpriteAnimationId(u32);

impl SpriteAnimationId {
    /// No animation.
    pub const NONE: Self = Self(u32::MAX);
}

impl Default for SpriteAnimationId {
    fn default() -> Self {
        Self::NONE
    }
}

/// A [`TimedTransformation`] the window applies to a sprite right before
/// every present, so the scene can be presented again without being redrawn.
#[derive(Copy, Clone, Debug)]
pub(crate) struct SpriteAnimation {
    transformation: TimedTransformation,
    /// Mandara patch 16: the turn of the window's [`crate::SpriteGeometry`],
    /// applied after the animation's own.
    pub(crate) resting: TransformationMatrix,
    center: Point<Pixels>,
    scale_factor: f32,
    base_color: Hsla,
    sprite_index: usize,
}

impl SpriteAnimation {
    pub(crate) fn new(
        transformation: TimedTransformation,
        center: Point<Pixels>,
        scale_factor: f32,
    ) -> Self {
        Self {
            transformation,
            resting: TransformationMatrix::unit(),
            center,
            scale_factor,
            base_color: Hsla::default(),
            sprite_index: usize::MAX,
        }
    }
}

impl From<MonochromeSprite> for Primitive {
    fn from(sprite: MonochromeSprite) -> Self {
        Primitive::MonochromeSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct SubpixelSprite {
    pub order: DrawOrder,
    pub pad: u32, // align to 8 bytes
    pub tile: AtlasTile,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub color: Hsla,
    pub transformation: TransformationMatrix,
}

impl From<SubpixelSprite> for Primitive {
    fn from(sprite: SubpixelSprite) -> Self {
        Primitive::SubpixelSprite(sprite)
    }
}

#[derive(Copy, Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PolychromeSprite {
    pub order: DrawOrder,
    pub pad: u32,
    pub tile: AtlasTile,
    pub grayscale: PaddedBool32,
    pub opacity: f32,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    pub corner_radii: Corners<ScaledPixels>,
    /// Mandara patch 16: where the image is drawn, like a monochrome
    /// sprite's (the unit matrix leaves it in place). `bounds` and the
    /// rounded corners are the image's own, before the transformation.
    pub transformation: TransformationMatrix,
    /// Mandara patch 16: the image is cut along these lines (in the
    /// transformed frame); the default planes keep all of it.
    pub clip_planes: [ClipPlane; 2],
}

/// Mandara patch 43: the boxes of [`Scene::drawn_areas`], each left, top,
/// right, bottom. They may overlap.
#[derive(Clone, Copy, Debug, Default)]
pub struct DrawnAreas {
    boxes: [[f32; 4]; Self::MOST],
    len: usize,
}

impl DrawnAreas {
    /// The most boxes there are.
    pub const MOST: usize = 4;
    /// A box grows by this many clear pixels before another is begun.
    const SLACK: f32 = 65536.0;

    /// The boxes.
    pub fn boxes(&self) -> &[[f32; 4]] {
        &self.boxes[..self.len]
    }

    /// Around all of `boxes`.
    pub fn of(boxes: &[[f32; 4]]) -> Self {
        let mut areas = Self::default();
        boxes.iter().for_each(|it| areas.add(*it));
        areas
    }

    /// Takes `it` in with as few clear pixels as a handful of boxes allow.
    fn add(&mut self, it: [f32; 4]) {
        let size = |b: &[f32; 4]| (b[2] - b[0]) * (b[3] - b[1]);
        let mut best: Option<(f32, usize, [f32; 4])> = None;
        for (i, b) in self.boxes[..self.len].iter().enumerate() {
            let both = [b[0].min(it[0]), b[1].min(it[1]), b[2].max(it[2]), b[3].max(it[3])];
            if both == *b {
                return;
            }
            let grown = size(&both) - size(b);
            if best.is_none_or(|(least, ..)| grown < least) {
                best = Some((grown, i, both));
            }
        }
        match best {
            Some((grown, i, both)) if self.len == Self::MOST || grown <= size(&it) + Self::SLACK => self.boxes[i] = both,
            _ => {
                self.boxes[self.len] = it;
                self.len += 1;
            }
        }
    }
}

/// Mandara patch 43: how far `gpui_wgpu` draws a shadow past its bounds, in
/// blur radii.
const SHADOW_REACH: f32 = 3.0;

/// Mandara patch 16: how far past its edges `gpui_wgpu` draws a turned
/// image, in device pixels, so the edges fade (its patch 22).
pub const TURNED_SPRITE_MARGIN: f32 = 1.0;

impl PolychromeSprite {
    /// Mandara patch 16: the device-pixel box the sprite covers on screen:
    /// its bounds when upright, else the axis-aligned hull of its turned
    /// corners, widened by [`TURNED_SPRITE_MARGIN`].
    pub fn drawn_bounds(&self) -> Bounds<ScaledPixels> {
        turned_hull(self.bounds, &self.transformation, TURNED_SPRITE_MARGIN)
    }
}

/// Whether `outer` contains all of `inner`.
fn covers(outer: &Bounds<ScaledPixels>, inner: &Bounds<ScaledPixels>) -> bool {
    inner.left() >= outer.left() && inner.top() >= outer.top() && inner.right() <= outer.right() && inner.bottom() <= outer.bottom()
}

/// Mandara patch 16: the device-pixel box a sprite with `bounds` covers once
/// `transformation` places it: `bounds` exactly under the unit matrix, else
/// the axis-aligned hull of the transformed corners widened by `pad` (the
/// margin the renderer draws past a turned sprite's edges, if any).
pub(crate) fn turned_hull(bounds: Bounds<ScaledPixels>, transformation: &TransformationMatrix, pad: f32) -> Bounds<ScaledPixels> {
    if *transformation == TransformationMatrix::unit() {
        return bounds;
    }
    let m = transformation;
    let (o, s) = (bounds.origin, bounds.size);
    let corners = [(o.x.0, o.y.0), (o.x.0 + s.width.0, o.y.0), (o.x.0, o.y.0 + s.height.0), (o.x.0 + s.width.0, o.y.0 + s.height.0)];
    let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for (x, y) in corners {
        for i in 0..2 {
            let v = m.rotation_scale[i][0] * x + m.rotation_scale[i][1] * y + m.translation[i];
            lo[i] = lo[i].min(v);
            hi[i] = hi[i].max(v);
        }
    }
    Bounds {
        origin: Point { x: ScaledPixels(lo[0] - pad), y: ScaledPixels(lo[1] - pad) },
        size: Size { width: ScaledPixels(hi[0] - lo[0] + 2.0 * pad), height: ScaledPixels(hi[1] - lo[1] + 2.0 * pad) },
    }
}

/// Mandara patch 16: a straight cut through an image, in device pixels. A
/// pixel at `p` is kept where `normal · p + offset ≥ 0`, fading over one
/// pixel across the line. The default keeps every pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct ClipPlane {
    /// The unit normal, pointing to the side that is kept.
    pub normal: [f32; 2],
    /// Signed distance of the origin from the line, along `normal`.
    pub offset: f32,
    /// Keeps the struct a multiple of 8 bytes for the GPU.
    pub pad: f32,
}

impl Default for ClipPlane {
    fn default() -> Self {
        Self { normal: [0.0, 0.0], offset: 1.0, pad: 0.0 }
    }
}

impl ClipPlane {
    /// The line through `point` keeping the side `normal` points to (any
    /// length; a zero normal keeps everything).
    pub fn through(point: Point<ScaledPixels>, normal: [f32; 2]) -> Self {
        let length = normal[0].hypot(normal[1]);
        if !length.is_normal() {
            return Self::default();
        }
        let normal = [normal[0] / length, normal[1] / length];
        Self { normal, offset: -(normal[0] * point.x.0 + normal[1] * point.y.0), pad: 0.0 }
    }

    /// Signed distance of `point` from the line (positive on the kept side).
    pub fn distance(&self, point: Point<ScaledPixels>) -> f32 {
        self.normal[0] * point.x.0 + self.normal[1] * point.y.0 + self.offset
    }
}

impl From<PolychromeSprite> for Primitive {
    fn from(sprite: PolychromeSprite) -> Self {
        Primitive::PolychromeSprite(sprite)
    }
}

#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub struct PaintSurface {
    pub order: DrawOrder,
    pub bounds: Bounds<ScaledPixels>,
    pub content_mask: ContentMask<ScaledPixels>,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub image_buffer: objc2_core_foundation::CFRetained<objc2_core_video::CVPixelBuffer>,
}

impl From<PaintSurface> for Primitive {
    fn from(surface: PaintSurface) -> Self {
        Primitive::Surface(surface)
    }
}

/// Mandara patch 7: a per-pixel transition from one full-size image to
/// another over `bounds` (a wallpaper change). The renderer evaluates
/// [`TransitionParams::kind`] in one fragment shader that samples `from`,
/// `to` and the optional `aux` image (subject mask and distance fields), so
/// nothing is tiled and no seam can open between pieces.
#[derive(Copy, Clone, Debug)]
#[repr(C)]
pub struct TransitionSprite {
    /// Draw order, set by the scene.
    pub order: DrawOrder,
    /// Keeps `bounds` 8-byte aligned, as the shader's struct is.
    pub pad: u32,
    /// Where the transition is drawn (the whole surface, usually).
    pub bounds: Bounds<ScaledPixels>,
    /// Clip of the primitive.
    pub content_mask: ContentMask<ScaledPixels>,
    /// The outgoing image, stretched over `bounds`.
    pub from: AtlasTile,
    /// The incoming image, stretched over `bounds`.
    pub to: AtlasTile,
    /// Optional helper image (`TRANSITION_FLAG_AUX`); `to` again without one.
    pub aux: AtlasTile,
    /// What to draw.
    pub params: TransitionParams,
}

impl From<TransitionSprite> for Primitive {
    fn from(transition: TransitionSprite) -> Self {
        Primitive::Transition(Box::new(transition))
    }
}

static GLASS_CONTROLS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Mandara patch 41: whether windows opened from now on may show glass that
/// bends what is under it. Their surface is set up for that at once; any
/// other is set up again, which waits for the GPU, when it first does.
pub fn set_glass_controls(shown: bool) {
    GLASS_CONTROLS.store(shown, std::sync::atomic::Ordering::Relaxed);
}

/// See [`set_glass_controls`].
pub fn glass_controls() -> bool {
    GLASS_CONTROLS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Mandara patch 41: how a piece of glass bends, lights and softens what is
/// under it. Lengths in `P`; everything else 0 to 1 unless it says so.
#[derive(Copy, Clone, Debug, PartialEq)]
#[repr(C)]
pub struct LensOptics<P: Clone + Debug + Default + PartialEq> {
    /// How wide the sloping rim is.
    pub edge: P,
    /// How far the rim bends what is under it, inwards.
    pub bend: P,
    /// How far its two drops reach out to join.
    pub merge: P,
    /// How soft what is under it gets (a Gaussian's sigma).
    pub blur: P,
    /// How much further red bends than green, and blue less.
    pub dispersion: f32,
    /// Light along the rim.
    pub light: f32,
    /// Shade on the slope turned away from the light.
    pub shade: f32,
    /// The brightness it gives what is under it.
    pub band: GlassBand,
    /// How many times larger the middle shows it (1: as it is).
    pub magnify: f32,
}

impl LensOptics<crate::Pixels> {
    fn scale(&self, factor: f32) -> LensOptics<ScaledPixels> {
        LensOptics {
            edge: self.edge.scale(factor),
            bend: self.bend.scale(factor),
            merge: self.merge.scale(factor),
            blur: self.blur.scale(factor),
            dispersion: self.dispersion,
            light: self.light,
            shade: self.shade,
            band: self.band,
            magnify: self.magnify,
        }
    }
}

/// Mandara patch 41: a piece of glass for [`crate::Window::paint_lens`].
#[derive(Copy, Clone, Debug)]
pub struct Lens {
    /// Where it is.
    pub bounds: Bounds<crate::Pixels>,
    /// How its corners are rounded.
    pub corner_radii: Corners<crate::Pixels>,
    /// A second, evenly rounded drop that it joins while they are close.
    pub drop: Option<(Bounds<crate::Pixels>, crate::Pixels)>,
    /// The glass's own colour, and how much of what is under it that covers.
    pub tint: crate::Hsla,
    /// How it bends and lights.
    pub optics: LensOptics<crate::Pixels>,
    /// Sit on whole device pixels (glass at rest); moving glass doesn't.
    pub snap: bool,
}

/// Mandara patch 41: a [`Lens`] in a scene, in device pixels. Plain data the
/// size of a quad, so a frame with glass allocates nothing once warm.
#[derive(Copy, Clone, Debug)]
#[repr(C)]
pub struct LensSprite {
    /// Draw order, set by the scene.
    pub order: DrawOrder,
    /// [`EdgeFadeId`] of the scroll fade it is in.
    pub fade: u32,
    /// Around all it covers: both drops and the fillet between them, or the
    /// body alone.
    pub bounds: Bounds<ScaledPixels>,
    /// Clip of the primitive.
    pub content_mask: ContentMask<ScaledPixels>,
    /// The glass.
    pub body: Bounds<ScaledPixels>,
    /// Its corners.
    pub corner_radii: Corners<ScaledPixels>,
    /// The second drop (empty: none) and its corners.
    pub drop: Bounds<ScaledPixels>,
    /// See [`Self::drop`].
    pub drop_radius: ScaledPixels,
    /// 0 to 1.
    pub opacity: f32,
    /// Straight sRGB, and how much it covers, 0 to 255.
    pub tint: [u8; 4],
    /// How it bends and lights.
    pub optics: LensOptics<ScaledPixels>,
    /// Device pixels per logical pixel.
    pub scale: f32,
}

/// How far the fillet between two drops may lie beside both, for each pixel
/// of its radius.
const FILLET: f32 = 0.3;

impl LensSprite {
    /// Whether it shows anything of what is under it differently. Glass that
    /// doesn't is only colour and light: nothing is copied for it.
    pub fn bends(&self) -> bool {
        let o = &self.optics;
        o.bend.0 != 0.0 || o.blur.0 > 0.0 || o.magnify != 1.0 || o.band != GlassBand::CLEAR
    }

    /// `lens` at `scale`, clipped to `content_mask`.
    pub fn new(lens: &Lens, content_mask: ContentMask<ScaledPixels>, opacity: f32, scale: f32) -> Self {
        let place = |bounds: &Bounds<crate::Pixels>| {
            let at = |v: crate::Pixels| if lens.snap { crate::util::round_to_device_pixel(v.0, scale) } else { v.0 * scale };
            Bounds::from_corners(
                point(ScaledPixels(at(bounds.left())), ScaledPixels(at(bounds.top()))),
                point(ScaledPixels(at(bounds.right())), ScaledPixels(at(bounds.bottom()))),
            )
        };
        let body = place(&lens.bounds);
        let (drop, drop_radius) = lens.drop.map_or_else(Default::default, |(bounds, radius)| (place(&bounds), radius.scale(scale)));
        let rgba = lens.tint.to_rgb();
        Self {
            order: 0,
            fade: 0,
            bounds: if drop.is_empty() { body } else { body.union(&drop).dilate(ScaledPixels(1. + FILLET * lens.optics.merge.scale(scale).0.max(0.))) },
            content_mask,
            body,
            corner_radii: lens.corner_radii.scale(scale),
            drop,
            drop_radius,
            opacity: opacity.clamp(0., 1.),
            tint: [rgba.r, rgba.g, rgba.b, rgba.a].map(|v| (v * 255.).round() as u8),
            optics: lens.optics.scale(scale),
            scale,
        }
    }
}

impl From<LensSprite> for Primitive {
    fn from(lens: LensSprite) -> Self {
        Primitive::Lens(lens)
    }
}

/// Mandara patch 41: most shapes one pane joins; further ones are left out.
pub const PANE_MAX_SHAPES: usize = 16;

/// Mandara patch 41: how many sizes a pane's picture has, each half the one
/// before.
pub const PANE_LEVELS: usize = 7;

/// Mandara patch 41: where size `level` of a picture of `size` px lies in the
/// one image that holds them all: x, y, width, height. The picture itself is
/// at its left, the smaller sizes in a column beside it, top down.
pub const fn pane_level(size: [u32; 2], level: usize) -> [u32; 4] {
    const fn side(side: u32, level: usize) -> u32 {
        let small = side >> level;
        if small == 0 { 1 } else { small }
    }
    let (mut y, mut above) = (0, 1);
    while above < level {
        y += side(size[1], above);
        above += 1;
    }
    [if level == 0 { 0 } else { size[0] }, y, side(size[0], level), side(size[1], level)]
}

/// Mandara patch 41: the size of that image.
pub const fn pane_image_size(size: [u32; 2]) -> [u32; 2] {
    let last = pane_level(size, PANE_LEVELS - 1);
    let (beside, height) = (pane_level(size, 1)[2], last[1] + last[3]);
    [size[0] + beside, if height > size[1] { height } else { size[1] }]
}

/// Mandara patch 41: how dark and how bright glass shows what is behind it, so
/// that labels stay readable on it. Anything between stays as it is.
#[derive(Copy, Clone, Debug, PartialEq)]
#[repr(C)]
pub struct GlassBand {
    /// The darkest there is, 0 to 1.
    pub low: f32,
    /// The brightest there is, 0 to 1.
    pub high: f32,
    /// How sharply it bends there: at least 1, unless nothing is held.
    pub shoulder: f32,
    /// The strength of colours (1: as they are).
    pub colour: f32,
}

impl GlassBand {
    /// Everything as it is.
    pub const CLEAR: Self = Self { low: 0., high: 1., shoulder: 0., colour: 1. };
}

/// Mandara patch 41: one rounded rectangle of a pane.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PaneShape<P: Clone + std::fmt::Debug + Default + PartialEq> {
    /// Where it is.
    pub bounds: Bounds<P>,
    /// How its corners are rounded.
    pub corner_radii: Corners<P>,
    /// The glass's own colour: straight sRGB, and how much of the picture it
    /// covers.
    pub tint: [f32; 4],
    /// 0 to 1.
    pub opacity: f32,
}

/// Mandara patch 41: what a pane shows and how it bends it. Lengths are in
/// device pixels. [`crate::Window::paint_pane`] fills it in.
#[derive(Copy, Clone, Debug)]
pub struct PaneParams {
    /// Its shapes among the scene's, set by the scene.
    pub shapes: (u32, u32),
    /// The picture behind it with its smaller sizes ([`pane_level`]).
    pub picture: AtlasTile,
    /// The picture's own size in there, px.
    pub size: [u32; 2],
    /// Where the picture lies in the window; it may reach past it.
    pub area: Bounds<ScaledPixels>,
    /// The colour beside the picture; with alpha 0 its edge goes on.
    pub outside: [f32; 4],
    /// How wide the sloping rim is.
    pub edge: ScaledPixels,
    /// How far the rim bends the picture.
    pub bend: ScaledPixels,
    /// How far shapes reach out to join one another.
    pub merge: ScaledPixels,
    /// How much further red bends than green, and blue less (0 to 1).
    pub dispersion: f32,
    /// Light on the rim, 0 to 1.
    pub light: f32,
    /// Shade in the slope, 0 to 1.
    pub shade: f32,
    /// How much of the picture's haze covers it clear, 0 to 1.
    pub haze: f32,
    /// Which of the picture's sizes the clear one and the haze are taken
    /// from; between two, from both.
    pub levels: [f32; 2],
    /// The brightness it gives the picture.
    pub band: GlassBand,
    /// Device pixels per logical pixel.
    pub scale: f32,
}

/// Mandara patch 41: a pane of glass over a picture (the wallpaper behind a
/// panel). Its rim bends the picture and catches the light; its shapes join
/// like drops. The scene keeps its parameters and shapes.
#[derive(Copy, Clone, Debug)]
#[repr(C)]
pub struct PaneSprite {
    /// Draw order, set by the scene.
    pub order: DrawOrder,
    /// Its parameters among the scene's.
    pub index: u32,
    /// Around all of its shapes and the fillets between them.
    pub bounds: Bounds<ScaledPixels>,
    /// Clip of the primitive.
    pub content_mask: ContentMask<ScaledPixels>,
}

impl From<PaneSprite> for Primitive {
    fn from(pane: PaneSprite) -> Self {
        Primitive::Pane(pane)
    }
}

/// [`TransitionParams::kind`]: a crossfade.
pub const TRANSITION_KIND_FADE: u32 = 0;
/// A soft edge sweeping across in the reading direction.
pub const TRANSITION_KIND_WIPE: u32 = 1;
/// A rounded window opening from the centre.
pub const TRANSITION_KIND_GROW: u32 = 2;
/// A radial wave from [`TransitionParams::origin`], refracting both images.
pub const TRANSITION_KIND_RIPPLE: u32 = 3;
/// A noise-edged wave front with foam, rising from the bottom.
pub const TRANSITION_KIND_TIDE: u32 = 4;
/// The old image rips along a jagged seam; both halves peel away.
pub const TRANSITION_KIND_TEAR: u32 = 5;
/// Displaced scan bands and a brief channel split, settling on the new image.
pub const TRANSITION_KIND_GLITCH: u32 = 6;
/// Voronoi shards of the old image burst from the origin and fall.
pub const TRANSITION_KIND_SHATTER: u32 = 7;
/// A noise-threshold burn with a glowing edge.
pub const TRANSITION_KIND_DISSOLVE: u32 = 8;
/// Line art of the new image draws itself, then the image fills in.
pub const TRANSITION_KIND_SKETCH: u32 = 9;
/// Most shards a Shatter breaks into (`TransitionParams::grid`).
pub const TRANSITION_MAX_SHARDS: u32 = 128;

/// The aux image is bound (`TransitionParams::flags`).
pub const TRANSITION_FLAG_AUX: u32 = 1;
/// The aux image's red channel is a subject mask.
pub const TRANSITION_FLAG_SUBJECT: u32 = 1 << 1;
/// Right-to-left reading direction (wipes start on the right).
pub const TRANSITION_FLAG_RTL: u32 = 1 << 2;
/// Sketch: a soft halo under the lines.
pub const TRANSITION_FLAG_GLOW: u32 = 1 << 3;

/// Mandara patch 7: what a [`TransitionSprite`] draws. Plain data: the
/// renderer turns it into its shader's uniforms.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct TransitionParams {
    /// Which transition (`TRANSITION_KIND_*`).
    pub kind: u32,
    /// `TRANSITION_FLAG_*` bits.
    pub flags: u32,
    /// Linear progress, 0 (all `from`) to 1 (all `to`); each kind eases it.
    pub progress: f32,
    /// Seconds since the transition started (for stepped effects).
    pub time: f32,
    /// Where it starts, as a fraction of `bounds`.
    pub origin: [f32; 2],
    /// A second point (the pointer, for a drawing order), fraction of `bounds`.
    pub focus: [f32; 2],
    /// Varies seams, cells and noise per transition.
    pub seed: u32,
    /// Motion intensity, 0..1: scales displacement and piece counts.
    pub intensity: f32,
    /// Device pixels per logical pixel.
    pub scale: f32,
    /// Line thickness, device pixels.
    pub line_width: f32,
    /// Line colour (sRGB, straight alpha).
    pub line: [f32; 4],
    /// Glow / burning edge colour (sRGB, alpha = strength).
    pub glow: [f32; 4],
    /// Wash over the old image (sRGB, alpha = strength).
    pub wash: [f32; 4],
    /// Sketch: share of the progress spent drawing.
    pub draw_share: f32,
    /// Sketch: fill style (0 fade, 1 bleed, 2 along the strokes).
    pub fill_style: u32,
    /// Sketch: drawing order (0 subject, 1 top down, 2 centre, 3 focus).
    pub draw_order: u32,
    /// Shatter: shard columns and rows (at most [`TRANSITION_MAX_SHARDS`]).
    pub grid: [u32; 2],
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[expect(missing_docs)]
pub struct PathId(pub usize);

/// A line made up of a series of vertices and control points.
#[derive(Clone, Debug)]
#[expect(missing_docs)]
pub struct Path<P: Clone + Debug + Default + PartialEq> {
    pub id: PathId,
    pub order: DrawOrder,
    pub bounds: Bounds<P>,
    pub content_mask: ContentMask<P>,
    pub vertices: Vec<PathVertex<P>>,
    pub color: Background,
    /// Mandara patch: CPU-only scroll edge-fade table id, stamped into
    /// `PathRasterizationVertex.color`'s padding word on upload.
    pub edge_fade_id: EdgeFadeId,
    start: Point<P>,
    current: Point<P>,
    contour_count: usize,
}

impl Path<Pixels> {
    /// Create a new path with the given starting point.
    pub fn new(start: Point<Pixels>) -> Self {
        Self {
            id: PathId(0),
            order: DrawOrder::default(),
            vertices: Vec::new(),
            start,
            current: start,
            bounds: Bounds {
                origin: start,
                size: Default::default(),
            },
            content_mask: Default::default(),
            color: Default::default(),
            edge_fade_id: EdgeFadeId::NONE,
            contour_count: 0,
        }
    }

    /// Scale this path by the given factor.
    pub fn scale(&self, factor: f32) -> Path<ScaledPixels> {
        Path {
            id: self.id,
            order: self.order,
            bounds: self.bounds.scale(factor),
            content_mask: self.content_mask.scale(factor),
            vertices: self
                .vertices
                .iter()
                .map(|vertex| vertex.scale(factor))
                .collect(),
            start: self.start.map(|start| start.scale(factor)),
            current: self.current.scale(factor),
            contour_count: self.contour_count,
            color: self.color,
            edge_fade_id: self.edge_fade_id,
        }
    }

    /// Move the start, current point to the given point.
    pub fn move_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        self.start = to;
        self.current = to;
    }

    /// Draw a straight line from the current point to the given point.
    pub fn line_to(&mut self, to: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }
        self.current = to;
    }

    /// Draw a curve from the current point to the given point, using the given control point.
    pub fn curve_to(&mut self, to: Point<Pixels>, ctrl: Point<Pixels>) {
        self.contour_count += 1;
        if self.contour_count > 1 {
            self.push_triangle(
                (self.start, self.current, to),
                (point(0., 1.), point(0., 1.), point(0., 1.)),
            );
        }

        self.push_triangle(
            (self.current, ctrl, to),
            (point(0., 0.), point(0.5, 0.), point(1., 1.)),
        );
        self.current = to;
    }

    /// Push a triangle to the Path.
    pub fn push_triangle(
        &mut self,
        xy: (Point<Pixels>, Point<Pixels>, Point<Pixels>),
        st: (Point<f32>, Point<f32>, Point<f32>),
    ) {
        self.bounds = self
            .bounds
            .union(&Bounds {
                origin: xy.0,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.1,
                size: Default::default(),
            })
            .union(&Bounds {
                origin: xy.2,
                size: Default::default(),
            });

        self.vertices.push(PathVertex {
            xy_position: xy.0,
            st_position: st.0,
            content_mask: Default::default(),
        });
        self.vertices.push(PathVertex {
            xy_position: xy.1,
            st_position: st.1,
            content_mask: Default::default(),
        });
        self.vertices.push(PathVertex {
            xy_position: xy.2,
            st_position: st.2,
            content_mask: Default::default(),
        });
    }
}

impl<T> Path<T>
where
    T: Clone + Debug + Default + PartialEq + PartialOrd + Add<T, Output = T> + Sub<Output = T>,
{
    #[allow(unused)]
    #[expect(missing_docs)]
    pub fn clipped_bounds(&self) -> Bounds<T> {
        self.bounds.intersect(&self.content_mask.bounds)
    }
}

impl From<Path<ScaledPixels>> for Primitive {
    fn from(path: Path<ScaledPixels>) -> Self {
        Primitive::Path(path)
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
#[expect(missing_docs)]
pub struct PathVertex<P: Clone + Debug + Default + PartialEq> {
    pub xy_position: Point<P>,
    pub st_position: Point<f32>,
    pub content_mask: ContentMask<P>,
}

#[expect(missing_docs)]
impl PathVertex<Pixels> {
    pub fn scale(&self, factor: f32) -> PathVertex<ScaledPixels> {
        PathVertex {
            xy_position: self.xy_position.scale(factor),
            st_position: self.st_position,
            content_mask: self.content_mask.scale(factor),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AtlasTextureKind, TileId, size};

    /// Mandara patch 43: shadows reach out by their blur, masks cut, turned
    /// sprites count where they are drawn, and an empty scene covers nothing.
    #[test]
    fn a_scene_knows_what_it_covers() {
        let bounds = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(y)),
            size: size(ScaledPixels(w), ScaledPixels(h)),
        };
        let content_mask = ContentMask { bounds: bounds(0., 0., 4000., 2000.), ..Default::default() };
        let quad = |at| Quad {
            order: 0,
            border_style: BorderStyle::default(),
            bounds: at,
            content_mask: content_mask.clone(),
            background: Background::default(),
            border_color: Hsla::default(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        };
        let filled = |at| Quad { background: Hsla::black().into(), ..quad(at) };
        let mut scene = Scene::default();
        assert!(scene.drawn_areas().boxes().is_empty());
        scene.insert_primitive(quad(bounds(0., 0., 4000., 2000.)));
        assert!(scene.drawn_areas().boxes().is_empty(), "nothing to see");
        scene.insert_primitive(filled(bounds(100., 100., 50., 50.)));
        assert_eq!(scene.drawn_areas().boxes(), [[100., 100., 150., 150.]]);
        scene.insert_primitive(filled(bounds(300., 110., 10000., 10.)));
        assert_eq!(scene.drawn_areas().boxes(), [[100., 100., 150., 150.], [300., 110., 4000., 120.]], "cut at the mask");
        let shadow = |inset, at| Shadow {
            order: 0,
            blur_radius: ScaledPixels(20.),
            bounds: at,
            corner_radii: Corners::default(),
            content_mask: content_mask.clone(),
            color: Hsla::default(),
            element_bounds: bounds(100., 100., 50., 50.),
            element_corner_radii: Corners::default(),
            inset,
            pad: 0,
        };
        let mut inner = Scene::default();
        inner.insert_primitive(shadow(1, bounds(120., 120., 10., 10.)));
        assert_eq!(inner.drawn_areas().boxes(), [[100., 100., 150., 150.]], "all around its hole");
        scene.insert_primitive(shadow(0, bounds(100., 100., 50., 50.)));
        assert_eq!(scene.drawn_areas().boxes(), [[40., 40., 210., 210.], [300., 110., 4000., 120.]]);
        // A bar and the display's round corners leave its middle alone.
        scene.insert_primitive(filled(bounds(0., 1980., 20., 20.)));
        scene.insert_primitive(filled(bounds(3980., 1980., 20., 20.)));
        let areas = scene.drawn_areas();
        assert!(areas.boxes().iter().all(|b| b[3] <= 210. || b[1] >= 1980.), "{areas:?}");
        // Moved after it was inserted, as live shapes are.
        scene.quads[1].bounds = bounds(0., 1000., 10., 10.);
        assert!(scene.drawn_areas().boxes().iter().any(|b| b[1] <= 1000. && b[3] >= 1010.));
    }

    /// Mandara patch 43: however much is drawn, the boxes stay few and hold it.
    #[test]
    fn a_few_boxes_hold_everything() {
        let mut areas = DrawnAreas::default();
        let drawn: Vec<[f32; 4]> = (0..60).map(|i| { let (x, y) = ((i * 773 % 3800) as f32, (i * 419 % 2100) as f32); [x, y, x + 40., y + 30.] }).collect();
        for (i, it) in drawn.iter().enumerate() {
            areas.add(*it);
            assert!(areas.boxes().len() <= DrawnAreas::MOST);
            for it in &drawn[..=i] {
                assert!(areas.boxes().iter().any(|b| b[0] <= it[0] && b[1] <= it[1] && b[2] >= it[2] && b[3] >= it[3]), "{it:?} in {areas:?}");
            }
        }
    }

    /// Mandara patch 41: a picture's sizes never overlap and fill their image.
    #[test]
    fn the_sizes_of_a_picture_lie_beside_one_another() {
        for size in [[1280, 720], [640, 361], [33, 900], [1, 1]] {
            let whole = pane_image_size(size);
            let levels: Vec<_> = (0..PANE_LEVELS).map(|level| pane_level(size, level)).collect();
            assert_eq!(levels[0], [0, 0, size[0], size[1]]);
            for (i, a) in levels.iter().enumerate() {
                assert!(a[0] + a[2] <= whole[0] && a[1] + a[3] <= whole[1], "{size:?} {a:?} in {whole:?}");
                for b in &levels[..i] {
                    assert!((0..2).any(|k| a[k] >= b[k] + b[k + 2] || b[k] >= a[k] + a[k + 2]), "{a:?} {b:?}");
                }
            }
        }
    }

    /// Mandara patch 41: a pane keeps its parameters and shapes, on its own
    /// and replayed into the next frame's scene; one clipped away leaves
    /// nothing behind.
    #[test]
    fn panes_carry_their_shapes_from_frame_to_frame() {
        let bounds = |x: f32, w: f32| Bounds {
            origin: point(ScaledPixels(x), ScaledPixels(0.)),
            size: size(ScaledPixels(w), ScaledPixels(10.)),
        };
        let shape = |x: f32| PaneShape {
            bounds: bounds(x, 10.),
            corner_radii: Corners::default(),
            tint: [0.; 4],
            opacity: 1.,
        };
        let picture = AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: AtlasTextureKind::Polychrome,
            },
            tile_id: TileId(0),
            padding: 0,
            bounds: Default::default(),
        };
        let params = |bend: f32| PaneParams {
            shapes: (0, 0),
            picture,
            size: [100, 10],
            area: bounds(0., 100.),
            outside: [0.; 4],
            edge: ScaledPixels(4.),
            bend: ScaledPixels(bend),
            merge: ScaledPixels(0.),
            dispersion: 0.,
            light: 0.,
            shade: 0.,
            haze: 0.,
            levels: [0., 0.],
            band: GlassBand::CLEAR,
            scale: 1.,
        };
        let mask = ContentMask::rect(bounds(0., 100.));
        let mut first = Scene::default();
        first.insert_pane(bounds(200., 10.), mask, params(9.), [shape(200.)]);
        assert!(first.pane_params.is_empty() && first.pane_shapes.is_empty(), "clipped away");
        first.insert_pane(bounds(0., 10.), mask, params(1.), [shape(0.)]);
        first.insert_pane(bounds(20., 40.), mask, params(2.), (0..PANE_MAX_SHAPES + 4).map(|i| shape(20. + i as f32)));
        // Only the second, into a scene that already has one of its own.
        let mut next = Scene::default();
        next.insert_pane(bounds(0., 10.), mask, params(3.), [shape(1.), shape(2.)]);
        next.replay(1..2, &first);
        next.finish();
        let bends: Vec<_> = next.panes.iter().map(|pane| next.pane(pane).map(|(p, s)| (p.bend.0, s.len()))).collect();
        assert_eq!(bends, [Some((3., 2)), Some((2., PANE_MAX_SHAPES))]);
        assert!(next.batches().all(|batch| matches!(batch, PrimitiveBatch::Panes(range) if range.len() == 1)));
        next.clear();
        assert!(next.panes.is_empty() && next.pane_params.is_empty() && next.pane_shapes.is_empty());
    }

    /// Mandara patch 16: a cut keeps the side its normal points to, and a
    /// sprite geometry turns clockwise around its origin in device pixels.
    #[test]
    fn clip_planes_and_sprite_turns() {
        let p = |x: f32, y: f32| Point { x: ScaledPixels(x), y: ScaledPixels(y) };
        let plane = ClipPlane::through(p(10.0, 0.0), [3.0, 0.0]);
        assert_eq!(plane.normal, [1.0, 0.0], "normalised");
        assert!((plane.distance(p(14.0, 7.0)) - 4.0).abs() < 1e-5 && plane.distance(p(6.0, 0.0)) < 0.0);
        assert_eq!(ClipPlane::through(p(1.0, 1.0), [0.0, 0.0]), ClipPlane::default(), "a zero normal keeps everything");
        assert!(ClipPlane::default().distance(p(-1e6, 1e6)) > 0.0);

        let geometry = crate::SpriteGeometry::rotated(crate::Radians(std::f32::consts::FRAC_PI_2), crate::point(crate::px(1.0), crate::px(0.0)));
        let turned = geometry.transformation(2.0).apply(crate::point(crate::px(4.0), crate::px(0.0)));
        assert!((turned.x.0 - 2.0).abs() < 1e-5 && (turned.y.0 - 2.0).abs() < 1e-5, "{turned:?}");
        assert_eq!(crate::SpriteGeometry::default().clip, [None; 2]);
    }

    /// Mandara patch 16: a turned image is culled and ordered by its turned
    /// footprint. A 40 × 8 bar turned a quarter around its centre stands
    /// upright; a quad painted later where only the turned bar reaches is
    /// drawn over it, and a bar whose upright box is outside the mask but
    /// whose turn reaches into it is kept.
    #[test]
    fn turned_sprites_are_ordered_and_culled_by_their_turned_footprint() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: Point { x: ScaledPixels(x), y: ScaledPixels(y) }, size: Size { width: ScaledPixels(w), height: ScaledPixels(h) } };
        let tile = transition_sprite().from;
        let turn = |cx: f32, cy: f32| {
            TransformationMatrix::unit()
                .translate(Point { x: ScaledPixels(cx), y: ScaledPixels(cy) })
                .rotate(Radians(std::f32::consts::FRAC_PI_2))
                .translate(Point { x: ScaledPixels(-cx), y: ScaledPixels(-cy) })
        };
        let sprite = |bounds, mask, transformation| PolychromeSprite {
            order: 0,
            pad: 0,
            tile,
            grayscale: false.into(),
            opacity: 1.0,
            bounds,
            content_mask: ContentMask::rect(mask),
            corner_radii: Corners::default(),
            transformation,
            clip_planes: Default::default(),
        };
        let quad = |bounds| Quad {
            order: 0,
            border_style: BorderStyle::default(),
            bounds,
            content_mask: ContentMask::rect(rect(0.0, 0.0, 64.0, 64.0)),
            background: crate::red().into(),
            border_color: Hsla::default(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        };
        let screen = rect(0.0, 0.0, 64.0, 64.0);
        let bar = rect(12.0, 28.0, 40.0, 8.0);

        // The turned bar spans x 28–36, y 12–52 (plus the drawing margin).
        let hull = sprite(bar, screen, turn(32.0, 32.0)).drawn_bounds();
        let m = TURNED_SPRITE_MARGIN;
        assert!((hull.origin.x.0 - (28.0 - m)).abs() < 1e-4 && (hull.origin.y.0 - (12.0 - m)).abs() < 1e-4, "{hull:?}");
        assert!((hull.size.width.0 - (8.0 + 2.0 * m)).abs() < 1e-4 && (hull.size.height.0 - (40.0 + 2.0 * m)).abs() < 1e-4, "{hull:?}");
        assert_eq!(sprite(bar, screen, TransformationMatrix::unit()).drawn_bounds(), bar, "upright sprites keep their bounds exactly");

        // A quad over the turned bar's top end, which the upright bar (y
        // 28–36) does not reach, is drawn after it.
        let mut scene = Scene::default();
        scene.insert_primitive(sprite(bar, screen, turn(32.0, 32.0)));
        scene.insert_primitive(quad(rect(30.0, 14.0, 4.0, 4.0)));
        scene.finish();
        let (sprite_order, quad_order) = (scene.polychrome_sprites[0].order, scene.quads[0].order);
        assert!(quad_order > sprite_order, "the later quad goes over the turned sprite ({quad_order} vs {sprite_order})");

        // Upright, the same quad does not overlap the bar: no new layer.
        let mut scene = Scene::default();
        scene.insert_primitive(sprite(bar, screen, TransformationMatrix::unit()));
        scene.insert_primitive(quad(rect(30.0, 14.0, 4.0, 4.0)));
        scene.finish();
        assert_eq!(scene.quads[0].order, scene.polychrome_sprites[0].order, "unchanged for upright sprites");

        // Outside the mask upright (x 12–52, y 0–8 against a mask from y
        // 10), inside it once turned around (32, 4): kept.
        let low_mask = rect(0.0, 10.0, 64.0, 54.0);
        let mut scene = Scene::default();
        scene.insert_primitive(sprite(rect(12.0, 0.0, 40.0, 8.0), low_mask, TransformationMatrix::unit()));
        assert!(scene.polychrome_sprites.is_empty(), "upright and outside: culled");
        scene.insert_primitive(sprite(rect(12.0, 0.0, 40.0, 8.0), low_mask, turn(32.0, 4.0)));
        assert_eq!(scene.polychrome_sprites.len(), 1, "turned into the mask: kept");
    }

    /// Mandara patch 16: glyphs and icons turned by a sprite geometry (or an
    /// SVG's own transformation) are culled and ordered by their turned
    /// footprint too, with no drawing margin; upright ones keep their
    /// bounds exactly.
    #[test]
    fn turned_glyphs_and_icons_are_culled_and_ordered_by_their_turned_footprint() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: Point { x: ScaledPixels(x), y: ScaledPixels(y) }, size: Size { width: ScaledPixels(w), height: ScaledPixels(h) } };
        let tile = transition_sprite().from;
        let turn = |cx: f32, cy: f32| {
            TransformationMatrix::unit()
                .translate(Point { x: ScaledPixels(cx), y: ScaledPixels(cy) })
                .rotate(Radians(std::f32::consts::FRAC_PI_2))
                .translate(Point { x: ScaledPixels(-cx), y: ScaledPixels(-cy) })
        };
        let mono = |bounds, mask, transformation| MonochromeSprite { order: 0, animation: SpriteAnimationId::NONE, tile, bounds, content_mask: ContentMask::rect(mask), color: Hsla::default(), transformation };
        let subpixel = |bounds, mask, transformation| SubpixelSprite { order: 0, pad: 0, tile, bounds, content_mask: ContentMask::rect(mask), color: Hsla::default(), transformation };
        let quad = |bounds| Quad {
            order: 0,
            border_style: BorderStyle::default(),
            bounds,
            content_mask: ContentMask::rect(rect(0.0, 0.0, 64.0, 64.0)),
            background: crate::red().into(),
            border_color: Hsla::default(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        };
        let screen = rect(0.0, 0.0, 64.0, 64.0);
        let bar = rect(12.0, 0.0, 40.0, 8.0);

        // Upright, the bar (y 0–8) is outside a mask from y 10; turned a
        // quarter around (32, 4) it reaches down to y 24: kept, both kinds.
        let low_mask = rect(0.0, 10.0, 64.0, 54.0);
        let hull = turned_hull(bar, &turn(32.0, 4.0), 0.0);
        assert!((hull.origin.x.0 - 28.0).abs() < 1e-4 && (hull.origin.y.0 + 16.0).abs() < 1e-4, "{hull:?}");
        assert!((hull.size.width.0 - 8.0).abs() < 1e-4 && (hull.size.height.0 - 40.0).abs() < 1e-4, "no margin: {hull:?}");
        let mut scene = Scene::default();
        scene.insert_primitive(mono(bar, low_mask, TransformationMatrix::unit()));
        scene.insert_primitive(subpixel(bar, low_mask, TransformationMatrix::unit()));
        assert!(scene.monochrome_sprites.is_empty() && scene.subpixel_sprites.is_empty(), "upright and outside: culled");
        scene.insert_primitive(mono(bar, low_mask, turn(32.0, 4.0)));
        scene.insert_primitive(subpixel(bar, low_mask, turn(32.0, 4.0)));
        assert_eq!((scene.monochrome_sprites.len(), scene.subpixel_sprites.len()), (1, 1), "turned into the mask: kept");

        // A quad painted later over the turned bar's lower end (y 14–18),
        // which the upright bar does not reach, goes over it.
        let mut scene = Scene::default();
        scene.insert_primitive(mono(bar, screen, turn(32.0, 4.0)));
        scene.insert_primitive(quad(rect(30.0, 14.0, 4.0, 4.0)));
        scene.finish();
        assert!(scene.quads[0].order > scene.monochrome_sprites[0].order, "the later quad goes over the turned icon");

        // Upright, the same quad does not overlap the bar: no new layer.
        let mut scene = Scene::default();
        scene.insert_primitive(mono(bar, screen, TransformationMatrix::unit()));
        scene.insert_primitive(quad(rect(30.0, 14.0, 4.0, 4.0)));
        scene.finish();
        assert_eq!(scene.quads[0].order, scene.monochrome_sprites[0].order, "unchanged for upright icons");
        assert_eq!(turned_hull(bar, &TransformationMatrix::unit(), 0.0), bar, "upright sprites keep their bounds exactly");
    }

    /// A layer (a line of text) is ordered by its upright bounds. A glyph
    /// turned past them still orders later primitives over its footprint;
    /// upright glyphs leave the layer's coverage as it was.
    #[test]
    fn a_layer_covers_its_turned_sprites() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: Point { x: ScaledPixels(x), y: ScaledPixels(y) }, size: Size { width: ScaledPixels(w), height: ScaledPixels(h) } };
        let tile = transition_sprite().from;
        let screen = rect(0.0, 0.0, 64.0, 64.0);
        let turn = TransformationMatrix::unit()
            .translate(Point { x: ScaledPixels(32.0), y: ScaledPixels(32.0) })
            .rotate(Radians(std::f32::consts::FRAC_PI_2))
            .translate(Point { x: ScaledPixels(-32.0), y: ScaledPixels(-32.0) });
        let mono = |transformation| MonochromeSprite { order: 0, animation: SpriteAnimationId::NONE, tile, bounds: rect(12.0, 28.0, 40.0, 8.0), content_mask: ContentMask::rect(screen), color: Hsla::default(), transformation };
        let quad = |bounds| Quad {
            order: 0,
            border_style: BorderStyle::default(),
            bounds,
            content_mask: ContentMask::rect(screen),
            background: crate::red().into(),
            border_color: Hsla::default(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        };
        let paint = |transformation| {
            let mut scene = Scene::default();
            // A backdrop under everything: the layer is ordered over it.
            scene.insert_primitive(quad(screen));
            scene.push_layer(rect(12.0, 28.0, 40.0, 8.0));
            scene.insert_primitive(mono(transformation));
            scene.pop_layer();
            // Painted later over the turned glyph's top end (y 14–18), which
            // the upright layer does not reach.
            scene.insert_primitive(quad(rect(30.0, 14.0, 4.0, 4.0)));
            scene.finish();
            scene
        };
        let scene = paint(turn);
        let glyph = scene.monochrome_sprites[0].order;
        assert!(scene.quads[1].order > glyph, "the later quad goes over the turned glyph: {} vs {glyph}", scene.quads[1].order);
        let scene = paint(TransformationMatrix::unit());
        let glyph = scene.monochrome_sprites[0].order;
        assert!(scene.quads[1].order <= glyph, "upright, the layer's coverage is unchanged: nothing pushes the quad up");

        // Painted before the line, over the turned glyph's bottom end
        // (y 46–50) only, and ordered over the backdrop and the line's
        // upright box: the turned glyph still goes over it, and the line's
        // upright glyphs keep the layer's order.
        let mut scene = Scene::default();
        scene.insert_primitive(quad(screen));
        scene.insert_primitive(quad(rect(30.0, 46.0, 4.0, 4.0)));
        scene.insert_primitive(quad(rect(30.0, 46.0, 4.0, 4.0)));
        scene.push_layer(rect(12.0, 28.0, 40.0, 8.0));
        let layer = scene.layer_stack.last().unwrap().0;
        scene.insert_primitive(mono(TransformationMatrix::unit()));
        scene.insert_primitive(mono(turn));
        scene.pop_layer();
        scene.finish();
        let card = scene.quads.iter().map(|q| q.order).max().unwrap();
        assert!(card > layer, "the card is ordered over the line's upright box");
        let orders: Vec<_> = scene.monochrome_sprites.iter().map(|s| s.order).collect();
        assert!(orders.contains(&layer) && orders.iter().any(|&o| o > card), "upright at the layer, turned over the card: {orders:?} (layer {layer}, card {card})");
    }

    /// A layer and an image painted before it share an order when their
    /// bounds don't meet; a glyph turned out of the layer onto the image
    /// still goes over it (images draw after glyphs within one order), and
    /// what the layer paints after the glyph stays over the glyph.
    #[test]
    fn a_turned_sprite_goes_over_earlier_content_sharing_its_order() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Bounds { origin: Point { x: ScaledPixels(x), y: ScaledPixels(y) }, size: Size { width: ScaledPixels(w), height: ScaledPixels(h) } };
        let tile = transition_sprite().from;
        let screen = rect(0.0, 0.0, 64.0, 64.0);
        let turn = TransformationMatrix::unit()
            .translate(Point { x: ScaledPixels(32.0), y: ScaledPixels(32.0) })
            .rotate(Radians(std::f32::consts::FRAC_PI_2))
            .translate(Point { x: ScaledPixels(-32.0), y: ScaledPixels(-32.0) });
        let mono = |bounds, transformation| MonochromeSprite { order: 0, animation: SpriteAnimationId::NONE, tile, bounds, content_mask: ContentMask::rect(screen), color: Hsla::default(), transformation };
        let image = |bounds| PolychromeSprite { order: 0, pad: 0, tile, grayscale: false.into(), opacity: 1.0, bounds, content_mask: ContentMask::rect(screen), corner_radii: Corners::default(), transformation: TransformationMatrix::unit(), clip_planes: Default::default() };
        let line = rect(12.0, 28.0, 40.0, 8.0);
        let mut scene = Scene::default();
        // The image (y 8–16) is clear of the line (y 28–36): both order 1.
        scene.insert_primitive(image(rect(28.0, 8.0, 8.0, 8.0)));
        scene.push_layer(line);
        let layer = scene.layer_stack.last().unwrap().0;
        scene.insert_primitive(mono(line, TransformationMatrix::unit()));
        // Turned a quarter around (32, 32), the glyph runs over the image.
        scene.insert_primitive(mono(line, turn));
        // Painted later in the line, over the turned glyph: an upright
        // glyph and an image.
        scene.insert_primitive(mono(rect(30.0, 30.0, 4.0, 4.0), TransformationMatrix::unit()));
        scene.insert_primitive(image(rect(30.0, 30.0, 4.0, 4.0)));
        scene.pop_layer();
        // Painted after the line over its upright part only (clear of the
        // turned glyph): over all of the line, at the order it ended at.
        scene.insert_primitive(mono(rect(14.0, 29.0, 2.0, 2.0), TransformationMatrix::unit()));
        scene.finish();
        let after = scene.monochrome_sprites[3].order;
        assert!(after > scene.polychrome_sprites[1].order, "after the line, over its upright part: {after}");
        let earlier = scene.polychrome_sprites[0].order;
        assert_eq!(earlier, layer, "the image and the layer share an order");
        let [upright, turned, later] = [0, 1, 2].map(|i| scene.monochrome_sprites[i].order);
        assert_eq!(upright, layer, "a glyph painted before any turn keeps the layer's order");
        assert!(turned > earlier, "the turned glyph goes over the earlier image");
        assert!(later >= turned && scene.polychrome_sprites[1].order >= turned, "what the line paints later stays over it");
        // Draw order: image, upright glyph, then the turned glyph with what
        // followed it, the later image last.
        let kinds: Vec<_> = scene.batches().map(|batch| match batch {
            PrimitiveBatch::MonochromeSprites { range, .. } => ("mono", range.len()),
            PrimitiveBatch::PolychromeSprites { range, .. } => ("poly", range.len()),
            _ => ("other", 0),
        }).collect();
        assert_eq!(kinds, [("mono", 1), ("poly", 1), ("mono", 2), ("poly", 1), ("mono", 1)], "{kinds:?}");
    }

    fn transition_sprite() -> TransitionSprite {
        let tile = AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: AtlasTextureKind::Polychrome,
            },
            tile_id: TileId(0),
            padding: 0,
            bounds: Bounds::default(),
        };
        let bounds = Bounds {
            origin: Point::default(),
            size: Size {
                width: ScaledPixels(10.0),
                height: ScaledPixels(10.0),
            },
        };
        TransitionSprite {
            order: 0,
            pad: 0,
            bounds,
            content_mask: ContentMask { bounds, corner_radii: Default::default() },
            from: tile,
            to: tile,
            aux: tile,
            params: TransitionParams::default(),
        }
    }

    fn lens_at(x: f32, drop: Option<f32>) -> LensSprite {
        let at = |x: f32| Bounds {
            origin: point(crate::px(x), crate::px(0.)),
            size: crate::size(crate::px(10.), crate::px(10.)),
        };
        let lens = Lens {
            bounds: at(x),
            corner_radii: Corners::all(crate::px(5.)),
            drop: drop.map(|x| (at(x), crate::px(5.))),
            tint: crate::white().opacity(0.2),
            optics: LensOptics {
                edge: crate::px(4.),
                bend: crate::px(3.),
                merge: crate::px(6.),
                blur: crate::px(0.),
                dispersion: 0.,
                light: 1.,
                shade: 0.,
                band: GlassBand::CLEAR,
                magnify: 1.,
            },
            snap: true,
        };
        let mask = ContentMask::rect(Bounds {
            origin: Point::default(),
            size: crate::size(ScaledPixels(400.), ScaledPixels(40.)),
        });
        LensSprite::new(&lens, mask, 1., 1.5)
    }

    /// Mandara patch 41: lenses side by side are one batch; one over another
    /// comes after it, and after whatever lies between them.
    #[test]
    fn lenses_beside_one_another_share_a_batch() {
        let mut scene = Scene::default();
        scene.insert_primitive(lens_at(0., None));
        scene.insert_primitive(lens_at(20., Some(34.)));
        scene.insert_primitive(lens_at(4., None));
        scene.finish();
        let batches: Vec<_> = scene.batches().map(|batch| format!("{batch:?}")).collect();
        assert_eq!(batches, ["Lenses(0..2)", "Lenses(2..3)"]);
        let wide = scene.lenses.iter().find(|lens| !lens.drop.is_empty()).unwrap();
        // (Both drops and the room their fillet may take beside them.)
        let room = 1. + FILLET * 9.;
        assert_eq!((wide.bounds.left(), wide.bounds.right()), (ScaledPixels(30. - room), ScaledPixels(66. + room)));
        assert!(size_of::<Primitive>() <= size_of::<Quad>() + 8);
    }

    /// Mandara patch 14: the transition sprite is boxed in `Primitive`, so a
    /// primitive is no bigger than the biggest of the others, instead of
    /// every primitive of every frame paying for the one rarely drawn.
    ///
    /// Mandara patch 41: nor do panes, whose parameters the scene keeps.
    #[test]
    fn a_transition_does_not_grow_every_primitive() {
        let others = [
            size_of::<Shadow>(),
            size_of::<Quad>(),
            size_of::<Path<ScaledPixels>>(),
            size_of::<Underline>(),
            size_of::<MonochromeSprite>(),
            size_of::<SubpixelSprite>(),
            size_of::<PolychromeSprite>(),
            size_of::<PaintSurface>(),
            size_of::<PaneSprite>(),
        ];
        // Mandara patch 41: a lens is no bigger either.
        assert!(size_of::<LensSprite>() <= size_of::<Quad>());
        let largest = others.into_iter().max().unwrap();
        assert!(size_of::<TransitionSprite>() > largest, "the premise of boxing it");
        assert!(
            size_of::<Primitive>() <= largest + 16,
            "Primitive is {} bytes, its largest other variant {largest}",
            size_of::<Primitive>()
        );
    }

    #[test]
    fn transitions_keep_their_draw_order_through_a_replay() {
        let mut scene = Scene::default();
        scene.insert_primitive(transition_sprite());
        scene.insert_primitive(transition_sprite());
        assert_eq!(scene.transitions.len(), 2);
        assert!(scene.transitions[0].order < scene.transitions[1].order);

        let mut replayed = Scene::default();
        replayed.replay(0..scene.paint_operations.len(), &scene);
        assert_eq!(replayed.transitions.len(), 2);
        assert!(replayed.transitions[0].order < replayed.transitions[1].order);
    }

    /// Mandara patch 32: an animated sprite is placed by where it rests, not by
    /// its pose when painted (here nothing at all), and moves within the turn
    /// of the window it is painted in, also after the scene is replayed.
    #[test]
    fn an_animated_sprite_rests_in_the_windows_turn() {
        let bounds = Bounds::new(point(ScaledPixels(10.), ScaledPixels(20.)), crate::size(ScaledPixels(8.), ScaledPixels(8.)));
        let turn = TransformationMatrix::unit().rotate(crate::radians(std::f32::consts::FRAC_PI_2));
        let screen = Bounds::new(point(ScaledPixels(-100.), ScaledPixels(-100.)), crate::size(ScaledPixels(200.), ScaledPixels(200.)));
        let grow = crate::TimedTransformation::new(Duration::from_secs(1))
            .from(crate::Transformation::scale(crate::size(0., 0.)))
            .to(crate::Transformation::default());
        let mut animation = SpriteAnimation::new(grow, point(crate::px(14.), crate::px(24.)), 1.);
        animation.resting = turn;
        let sprite = MonochromeSprite {
            order: 0,
            animation: SpriteAnimationId::NONE,
            tile: AtlasTile {
                texture_id: AtlasTextureId { index: 0, kind: crate::AtlasTextureKind::Monochrome },
                tile_id: crate::TileId(0),
                padding: 0,
                bounds: Bounds::default(),
            },
            bounds,
            content_mask: ContentMask::rect(screen),
            color: Hsla::default(),
            transformation: TransformationMatrix::unit().scale(crate::size(0., 0.)),
        };
        let mut painted = Scene::default();
        painted.insert_animated_sprite(sprite, animation);
        let mut replayed = Scene::default();
        replayed.replay(0..painted.len(), &painted);
        for scene in [&mut painted, &mut replayed] {
            scene.finish();
            scene.advance_animations(Duration::from_millis(999_999) / 1000);
            let moved = &scene.monochrome_sprites[0].transformation;
            for (a, b) in moved.rotation_scale.as_flattened().iter().zip(turn.rotation_scale.as_flattened()) {
                assert!((a - b).abs() < 0.01, "{moved:?}");
            }
        }
    }

    #[test]
    fn edge_fade_table_interns_deduplicates_chains_and_saturates() {
        let mut scene = Scene::default();
        assert_eq!(scene.intern_edge_fade_chain(&[]), EdgeFadeId::NONE);
        assert!(scene.edge_fades().is_empty(), "empty chain must not allocate");

        let outer = EdgeFadeBand::vertical(
            ScaledPixels(0.0),
            ScaledPixels(16.0),
            ScaledPixels(200.0),
            ScaledPixels(16.0),
        );
        let inner = EdgeFadeBand::horizontal(
            ScaledPixels(10.0),
            ScaledPixels(12.0),
            ScaledPixels(190.0),
            ScaledPixels(12.0),
        );

        let id1 = scene.intern_edge_fade_chain(&[outer]);
        let id1_dup = scene.intern_edge_fade_chain(&[outer]);
        assert_eq!(id1, EdgeFadeId(1));
        assert_eq!(id1, id1_dup);
        assert_eq!(scene.edge_fades().len(), 2);

        let chain_ab = scene.intern_edge_fade_chain(&[outer, inner]);
        let chain_ab_dup = scene.intern_edge_fade_chain(&[outer, inner]);
        assert_eq!(chain_ab, chain_ab_dup);
        assert_eq!(scene.edge_fades()[chain_ab.0 as usize].meta[0], id1.0);
        assert_eq!(scene.edge_fades()[id1.0 as usize].meta[0], 0);

        // Background equality ignores the packed edge-fade pad slot.
        let mut bg_a = Background::from(crate::red());
        let mut bg_b = Background::from(crate::red());
        bg_a.set_edge_fade_id(chain_ab.0);
        bg_b.set_edge_fade_id(0);
        assert_eq!(bg_a, bg_b);
        assert_eq!(bg_a.edge_fade_id(), chain_ab.0);

        // Saturate past MAX_EDGE_FADES without panicking.
        let mut last = EdgeFadeId::NONE;
        for i in 0..(MAX_EDGE_FADES + 16) {
            let b = EdgeFadeBand::vertical(
                ScaledPixels(i as f32),
                ScaledPixels(10.0),
                ScaledPixels(100.0 + i as f32),
                ScaledPixels(10.0),
            );
            last = scene.intern_edge_fade_entry(b, EdgeFadeId::NONE);
        }
        assert_eq!(scene.edge_fades().len(), MAX_EDGE_FADES);
        assert_eq!(last, EdgeFadeId::NONE, "overflowing root returns parent NONE");

        scene.clear();
        assert!(scene.edge_fades().is_empty());
    }

    #[test]
    fn scene_replay_remaps_edge_fade_ids_across_scenes() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: Point {
                x: ScaledPixels(x),
                y: ScaledPixels(y),
            },
            size: Size {
                width: ScaledPixels(w),
                height: ScaledPixels(h),
            },
        };
        let screen = rect(0.0, 0.0, 200.0, 200.0);
        let tile = AtlasTile {
            texture_id: AtlasTextureId {
                index: 0,
                kind: AtlasTextureKind::Monochrome,
            },
            tile_id: TileId(1),
            padding: 0,
            bounds: Bounds::default(),
        };

        let decoy = EdgeFadeBand::vertical(
            ScaledPixels(5.0),
            ScaledPixels(5.0),
            ScaledPixels(50.0),
            ScaledPixels(5.0),
        );
        let outer = EdgeFadeBand::vertical(
            ScaledPixels(10.0),
            ScaledPixels(20.0),
            ScaledPixels(190.0),
            ScaledPixels(20.0),
        );
        let inner = EdgeFadeBand::horizontal(
            ScaledPixels(15.0),
            ScaledPixels(12.0),
            ScaledPixels(185.0),
            ScaledPixels(12.0),
        );

        let mut prev = Scene::default();
        let _decoy_id = prev.intern_edge_fade_chain(&[decoy]);
        let prev_chain_id = prev.intern_edge_fade_chain(&[outer, inner]);
        assert_eq!(prev_chain_id, EdgeFadeId(3));

        let replay_start = prev.len();
        prev.insert_primitive_with_edge_fade(
            Quad {
                order: 0,
                border_style: BorderStyle::Solid,
                bounds: rect(20.0, 20.0, 40.0, 40.0),
                content_mask: ContentMask::rect(screen),
                background: crate::red().into(),
                border_color: Hsla::default(),
                corner_radii: Corners::default(),
                border_widths: Edges::default(),
            },
            prev_chain_id,
        );
        prev.insert_primitive_with_edge_fade(
            Shadow {
                order: 0,
                blur_radius: ScaledPixels(4.0),
                bounds: rect(20.0, 20.0, 40.0, 40.0),
                corner_radii: Corners::default(),
                content_mask: ContentMask::rect(screen),
                color: crate::black(),
                element_bounds: rect(20.0, 20.0, 40.0, 40.0),
                element_corner_radii: Corners::default(),
                inset: 0,
                pad: 0,
            },
            prev_chain_id,
        );
        prev.insert_primitive_with_edge_fade(
            Underline {
                order: 0,
                pad: 0,
                bounds: rect(20.0, 20.0, 40.0, 2.0),
                content_mask: ContentMask::rect(screen),
                color: crate::blue(),
                thickness: ScaledPixels(2.0),
                wavy: false.into(),
            },
            prev_chain_id,
        );
        let mut path = Path::new(point(crate::px(20.0), crate::px(20.0)));
        path.line_to(point(crate::px(60.0), crate::px(20.0)));
        path.line_to(point(crate::px(60.0), crate::px(60.0)));
        path.content_mask = ContentMask::rect(Bounds {
            origin: point(crate::px(0.0), crate::px(0.0)),
            size: crate::size(crate::px(200.0), crate::px(200.0)),
        });
        prev.insert_primitive_with_edge_fade(path.scale(1.0), prev_chain_id);
        prev.insert_primitive_with_edge_fade(
            MonochromeSprite {
                order: 0,
                animation: SpriteAnimationId::NONE,
                tile,
                bounds: rect(20.0, 20.0, 16.0, 16.0),
                content_mask: ContentMask::rect(screen),
                color: crate::white(),
                transformation: TransformationMatrix::unit(),
            },
            prev_chain_id,
        );
        let mut anim_sprite = MonochromeSprite {
            order: 0,
            animation: SpriteAnimationId::NONE,
            tile,
            bounds: rect(40.0, 20.0, 16.0, 16.0),
            content_mask: ContentMask::rect(screen),
            color: crate::white(),
            transformation: TransformationMatrix::unit(),
        };
        anim_sprite.tile.padding = prev_chain_id.0;
        let anim = SpriteAnimation::new(
            crate::TimedTransformation::new(Duration::from_secs(1)),
            point(crate::px(48.0), crate::px(28.0)),
            1.0,
        );
        prev.insert_animated_sprite(anim_sprite, anim);
        prev.insert_primitive_with_edge_fade(
            SubpixelSprite {
                order: 0,
                pad: 0,
                tile,
                bounds: rect(20.0, 20.0, 16.0, 16.0),
                content_mask: ContentMask::rect(screen),
                color: crate::white(),
                transformation: TransformationMatrix::unit(),
            },
            prev_chain_id,
        );
        prev.insert_primitive_with_edge_fade(
            PolychromeSprite {
                order: 0,
                pad: 0,
                tile,
                grayscale: false.into(),
                opacity: 1.0,
                bounds: rect(20.0, 20.0, 16.0, 16.0),
                content_mask: ContentMask::rect(screen),
                corner_radii: Corners::default(),
                transformation: TransformationMatrix::unit(),
                clip_planes: Default::default(),
            },
            prev_chain_id,
        );
        prev.insert_primitive(Quad {
            order: 0,
            border_style: BorderStyle::Solid,
            bounds: rect(100.0, 100.0, 20.0, 20.0),
            content_mask: ContentMask::rect(screen),
            background: crate::green().into(),
            border_color: Hsla::default(),
            corner_radii: Corners::default(),
            border_widths: Edges::default(),
        });
        let replay_end = prev.len();

        // Replay into a fresh scene that already has two unrelated fades, shifting indices.
        let mut next = Scene::default();
        let other_a = EdgeFadeBand::vertical(
            ScaledPixels(1.0),
            ScaledPixels(2.0),
            ScaledPixels(30.0),
            ScaledPixels(2.0),
        );
        let other_b = EdgeFadeBand::vertical(
            ScaledPixels(2.0),
            ScaledPixels(3.0),
            ScaledPixels(40.0),
            ScaledPixels(3.0),
        );
        next.intern_edge_fade_chain(&[other_a, other_b]);
        next.replay(replay_start..replay_end, &prev);

        // New chain lives at indices 3 (outer) -> 4 (inner), different from prev's 2 -> 3.
        let expected_id = EdgeFadeId(4);
        assert_eq!(next.edge_fades()[3].band, outer.to_raw());
        assert_eq!(next.edge_fades()[3].meta[0], 0);
        assert_eq!(next.edge_fades()[4].band, inner.to_raw());
        assert_eq!(next.edge_fades()[4].meta[0], 3);

        assert_eq!(next.quads[0].background.edge_fade_id(), expected_id.0);
        assert_eq!(next.quads[1].background.edge_fade_id(), EdgeFadeId::NONE.0);
        assert_eq!(next.shadows[0].pad, expected_id.0);
        assert_eq!(next.underlines[0].pad, expected_id.0);
        assert_eq!(next.paths[0].edge_fade_id, expected_id);
        assert_eq!(next.monochrome_sprites[0].tile.padding, expected_id.0);
        assert_eq!(next.monochrome_sprites[1].tile.padding, expected_id.0);
        assert_eq!(next.monochrome_sprites[1].animation, SpriteAnimationId(0));
        assert_eq!(next.subpixel_sprites[0].tile.padding, expected_id.0);
        assert_eq!(next.polychrome_sprites[0].pad, expected_id.0);
    }
}
