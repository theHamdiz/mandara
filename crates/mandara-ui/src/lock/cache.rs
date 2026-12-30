//! Settled static-scene cache and dynamic dirty-rect helpers for the software
//! lock screen.
//!
//! While the lock screen is settled (`reveal == 1.0`, `exit == 0.0`), every
//! static element on the focused output (background, passive widgets, clock
//! and glow, date, info line, preset trim/card, static avatar and footer) is
//! rendered once into an un-tinted RGBA [`Pixmap`]. Subsequent animation
//! frames (biometric scanning, typing, wrong-password shake, status messages,
//! Caps Lock) blit only the union of the current and previous dynamic bounds
//! plus any double-buffer `repair` rectangle from the cache, paint the
//! dynamic controls on top, and apply software-brightness dimming only inside
//! that rectangle.
//!
//! Memory discipline:
//! - Only the currently focused output holds a cached static [`Pixmap`] (at
//!   most one full-surface cache in memory across any number of monitors).
//! - Unfocused outputs retain only lightweight metadata so
//!   [`LockApp::surface_needs_redraw`] can skip them completely during auth
//!   animations without allocating a second 4K buffer.
//! - Leaving the settled state (reveal/exit) drops cached pixmaps immediately.

use std::hash::{Hash as _, Hasher as _};

use mandara_core::session_lock::{DamageRect, SurfaceInfo};
use mandara_theme::MandaraPalette;
use tiny_skia::{Pixmap, PixmapMut};

use super::{Fonts, look};

/// Maximum distinct output cache entries kept before LRU eviction (guards
/// against unbounded growth across repeated monitor hotplugs or resizes).
pub(super) const MAX_OUTPUT_SCENES: usize = 8;

/// Bytes per pixel in `tiny-skia` premultiplied RGBA buffers.
const BYTES_PER_PIXEL: usize = 4;
/// Sample width (bytes) hashed from the start, middle and end of a pixmap to
/// detect asset replacement without hashing tens of megabytes per frame.
const SIGNATURE_SAMPLE_BYTES: usize = 16;

/// Per-output settled cache slot stored in [`super::LockScreen::output_scenes`].
///
/// Keyed by `(output, logical_width, logical_height)` and bounded to
/// [`MAX_OUTPUT_SCENES`] entries so lookups borrow `&str` with zero allocations.
pub(super) struct OutputSceneEntry {
    pub output: String,
    pub logical_width: u32,
    pub logical_height: u32,
    pub scene: OutputScene,
}

impl OutputSceneEntry {
    pub(super) fn matches_surface(&self, info: &SurfaceInfo) -> bool {
        self.output == info.output && self.logical_width == info.width && self.logical_height == info.height
    }
}

/// Fast content signature for optional assets (`wallpaper`, `avatar`) so both
/// normal loads and direct field mutations in tests invalidate cached scenes.
pub(super) fn pixmap_signature(pm: Option<&Pixmap>) -> Option<u64> {
    let pm = pm?;
    let data = pm.data();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    pm.width().hash(&mut hasher);
    pm.height().hash(&mut hasher);
    data.len().hash(&mut hasher);
    if !data.is_empty() {
        let head_end = data.len().min(SIGNATURE_SAMPLE_BYTES);
        data[..head_end].hash(&mut hasher);
        let mid_start = data.len() / 2;
        let mid_end = (mid_start + SIGNATURE_SAMPLE_BYTES).min(data.len());
        data[mid_start..mid_end].hash(&mut hasher);
        let tail_start = data.len().saturating_sub(SIGNATURE_SAMPLE_BYTES);
        data[tail_start..].hash(&mut hasher);
    }
    Some(hasher.finish())
}

/// Borrowed view of every static input that affects the settled scene layer,
/// used to validate cache hits with zero heap allocations.
pub(super) struct StaticSceneInput<'a> {
    pub width: u32,
    pub height: u32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub scale_bits: u32,
    pub focused: bool,
    pub demo: bool,
    pub rtl: bool,
    pub clock_24h: bool,
    pub lang: mandara_i18n::Lang,
    pub palette: &'a MandaraPalette,
    pub fonts: &'a Fonts,
    pub user_display: &'a str,
    pub look: &'a look::LockLook,
    pub wallpaper_sig: Option<u64>,
    pub wallpaper_luma_bits: Option<u32>,
    pub avatar_sig: Option<u64>,
    pub widgets_rev: u64,
    pub time_text: &'a str,
    pub ampm: Option<&'a str>,
    pub date_text: Option<&'a str>,
    pub keyboard_layout: &'a str,
    pub battery: Option<(u8, bool)>,
}

impl StaticSceneInput<'_> {
    pub(super) fn to_owned_key(&self) -> StaticSceneKey {
        StaticSceneKey {
            width: self.width,
            height: self.height,
            logical_width: self.logical_width,
            logical_height: self.logical_height,
            scale_bits: self.scale_bits,
            focused: self.focused,
            demo: self.demo,
            rtl: self.rtl,
            clock_24h: self.clock_24h,
            lang: self.lang,
            palette: self.palette.clone(),
            fonts: self.fonts.clone(),
            user_display: self.user_display.to_string(),
            look: self.look.clone(),
            wallpaper_sig: self.wallpaper_sig,
            wallpaper_luma_bits: self.wallpaper_luma_bits,
            avatar_sig: self.avatar_sig,
            widgets_rev: self.widgets_rev,
            time_text: self.time_text.to_string(),
            ampm: self.ampm.map(str::to_string),
            date_text: self.date_text.map(str::to_string),
            keyboard_layout: self.keyboard_layout.to_string(),
            battery: self.battery,
        }
    }
}

/// Owned cache key recording every static input baked into an [`OutputScene`].
#[derive(Clone, PartialEq)]
pub(super) struct StaticSceneKey {
    pub width: u32,
    pub height: u32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub scale_bits: u32,
    pub focused: bool,
    pub demo: bool,
    pub rtl: bool,
    pub clock_24h: bool,
    pub lang: mandara_i18n::Lang,
    pub palette: MandaraPalette,
    pub fonts: Fonts,
    pub user_display: String,
    pub look: look::LockLook,
    pub wallpaper_sig: Option<u64>,
    pub wallpaper_luma_bits: Option<u32>,
    pub avatar_sig: Option<u64>,
    pub widgets_rev: u64,
    pub time_text: String,
    pub ampm: Option<String>,
    pub date_text: Option<String>,
    pub keyboard_layout: String,
    pub battery: Option<(u8, bool)>,
}

impl StaticSceneKey {
    pub(super) fn matches(&self, input: &StaticSceneInput<'_>) -> bool {
        self.width == input.width
            && self.height == input.height
            && self.logical_width == input.logical_width
            && self.logical_height == input.logical_height
            && self.scale_bits == input.scale_bits
            && self.focused == input.focused
            && self.demo == input.demo
            && self.rtl == input.rtl
            && self.clock_24h == input.clock_24h
            && self.lang == input.lang
            && self.wallpaper_sig == input.wallpaper_sig
            && self.wallpaper_luma_bits == input.wallpaper_luma_bits
            && self.avatar_sig == input.avatar_sig
            && self.widgets_rev == input.widgets_rev
            && self.battery == input.battery
            && self.time_text == input.time_text
            && self.ampm.as_deref() == input.ampm
            && self.date_text.as_deref() == input.date_text
            && self.keyboard_layout == input.keyboard_layout
            && self.user_display == input.user_display
            && self.fonts == *input.fonts
            && self.palette == *input.palette
            && self.look == *input.look
    }

    /// Lightweight validation used by [`LockApp::surface_needs_redraw`] for an
    /// unfocused output without reformatting `chrono::Local::now()`.
    #[expect(clippy::too_many_arguments, reason = "borrowed static fields validated without allocating")]
    pub(super) fn matches_unfocused_meta(
        &self,
        info: &SurfaceInfo,
        demo: bool,
        rtl: bool,
        clock_24h: bool,
        lang: mandara_i18n::Lang,
        palette: &MandaraPalette,
        fonts: &Fonts,
        look: &look::LockLook,
        wallpaper_sig: Option<u64>,
        wallpaper_luma_bits: Option<u32>,
        widgets_rev: u64,
    ) -> bool {
        !self.focused
            && !info.focused
            && self.logical_width == info.width
            && self.logical_height == info.height
            && self.scale_bits == info.scale.to_bits()
            && self.demo == demo
            && self.rtl == rtl
            && self.clock_24h == clock_24h
            && self.lang == lang
            && self.wallpaper_sig == wallpaper_sig
            && self.wallpaper_luma_bits == wallpaper_luma_bits
            && self.widgets_rev == widgets_rev
            && self.fonts == *fonts
            && self.palette == *palette
            && self.look == *look
    }
}

/// Snapshotted resting pill backdrop (`soft_shadow` + glass/solid fill + rim)
/// captured directly from the live framebuffer at `shake == 0.0` so replaying
/// it on scanning and typing frames is bit-exact with zero coordinate drift.
pub(super) struct RestingPillCache {
    pub rect: DamageRect,
    pub pixmap: Pixmap,
}

/// Snapshotted settled Material You scalloped avatar (`morph`, `spin` fixed)
/// captured directly from the live framebuffer so 120 Hz scanning frames whose
/// Wayland bounding damage rect crosses the avatar replay the settled pixels
/// via memcpy without re-tessellating the scalloped path or resampling the
/// avatar image, while still overwriting every pixel in `paint_rect` with RGBA
/// as required by `LockApp::draw_region` for `!abgr` surfaces.
pub(super) struct SettledAvatarCache {
    pub pose: (u32, u32),
    pub rect: DamageRect,
    pub pixmap: Pixmap,
}

/// Physical-pixel bounding boxes of the independently animating regions on a
/// settled focused lock surface.
///
/// Keeping `avatar` and `pill` separate from `auth` lets Material You skip
/// re-sampling its scalloped avatar once `morph`/`spin` settle, and gives the
/// standalone floating biometric pill its own first-class dynamic slot.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DynamicRegions {
    /// Password field (including shake, shadow, flash), trailing badge,
    /// status line and Caps Lock chip.
    pub auth: DamageRect,
    /// Optional animated avatar region (`EMPTY` when the avatar is baked into
    /// the static scene layer).
    pub avatar: DamageRect,
    /// Whether `avatar` changed pose since the previous frame on this output.
    pub avatar_dirty: bool,
    /// Standalone floating biometric pill region (`EMPTY` when idle/hidden).
    pub pill: DamageRect,
}

/// Result of combining [`DynamicRegions`] with the previous frame's bounds and
/// the target buffer's double-buffer `repair` rectangle.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) struct FramePlan {
    /// Region that changed relative to the previous committed frame (returned
    /// from `draw_region` for `wl_surface.damage_buffer` and sibling repair).
    pub current_damage: DamageRect,
    /// Exact region to blit from the static layer, paint dynamic controls into,
    /// and apply software-brightness dimming to.
    pub paint_rect: DamageRect,
    /// Whether the dynamic avatar pass must execute this frame.
    pub draw_avatar: bool,
    /// Whether the standalone floating biometric pill pass must execute this
    /// frame.
    pub draw_pill: bool,
}

impl DynamicRegions {
    pub(super) fn plan_frame(
        self,
        prev_auth: Option<DamageRect>,
        prev_avatar: Option<DamageRect>,
        prev_pill: Option<DamageRect>,
        repair: Option<DamageRect>,
        (width, height): (u32, u32),
    ) -> FramePlan {
        let auth = self.auth.clamp(width, height);
        let avatar = self.avatar.clamp(width, height);
        let pill = self.pill.clamp(width, height);
        let prev_auth_rect = prev_auth.map_or(DamageRect::EMPTY, |r| r.clamp(width, height));
        let prev_avatar_rect = prev_avatar.map_or(DamageRect::EMPTY, |r| r.clamp(width, height));
        let prev_pill_rect = prev_pill.map_or(DamageRect::EMPTY, |r| r.clamp(width, height));

        let avatar_changed = self.avatar_dirty || prev_avatar_rect != avatar;
        let pill_changed = !pill.is_empty() || !prev_pill_rect.is_empty();
        let mut current_damage = auth.union(prev_auth_rect);
        if avatar_changed {
            current_damage = current_damage.union(avatar).union(prev_avatar_rect);
        }
        if pill_changed {
            current_damage = current_damage.union(pill).union(prev_pill_rect);
        }
        current_damage = current_damage.clamp(width, height);

        let mut paint_rect = match repair {
            Some(r) => current_damage.union(r),
            None => current_damage,
        }
        .clamp(width, height);

        let draw_avatar = !avatar.is_empty() && (avatar_changed || paint_rect.intersects(avatar));
        if draw_avatar && !paint_rect.contains(avatar) {
            current_damage = current_damage.union(avatar).clamp(width, height);
            paint_rect = paint_rect.union(avatar).clamp(width, height);
        }

        let draw_pill = !pill.is_empty() && (pill_changed || paint_rect.intersects(pill));
        if draw_pill && !paint_rect.contains(pill) {
            current_damage = current_damage.union(pill).clamp(width, height);
            paint_rect = paint_rect.union(pill).clamp(width, height);
        }

        FramePlan { current_damage, paint_rect, draw_avatar, draw_pill }
    }
}

/// Cached settled layout geometry paired with an [`OutputScene`] so cache hits
/// compute dynamic rects and paint dynamic controls with zero re-measurement.
#[derive(Copy, Clone)]
pub(super) enum SceneLayout {
    Lower(super::LowerLayout),
    Material(super::material::MaterialLayout),
    Unfocused,
}

/// Per-output settled cache state owned by [`super::LockScreen`].
pub(super) struct OutputScene {
    pub key: StaticSceneKey,
    pub soft_alpha_bits: u32,
    pub blank: bool,
    pub stamp: Option<i64>,
    pub layout: SceneLayout,
    pub static_layer: Option<Pixmap>,
    pub resting_pill: Option<RestingPillCache>,
    pub settled_avatar: Option<SettledAvatarCache>,
    #[cfg(test)]
    pub avatar_cache_hits: u64,
    pub prev_auth_rect: Option<DamageRect>,
    pub prev_avatar_pose: Option<(u32, u32)>,
    pub prev_avatar_rect: Option<DamageRect>,
    pub prev_pill_rect: Option<DamageRect>,
    pub was_settled: bool,
    pub last_used: u64,
}

impl OutputScene {
    /// Drops heavy pixel buffers when an output becomes unfocused or leaves the
    /// settled state.
    pub(super) fn release_pixmaps(&mut self) {
        self.static_layer = None;
        self.resting_pill = None;
        self.settled_avatar = None;
    }
}

/// Cached formatted clock/date strings keyed on the wall-clock boundary and
/// formatting settings so 120 Hz frames skip `chrono` formatting.
#[derive(Clone, PartialEq)]
pub(super) struct ClockTextCache {
    pub stamp: i64,
    pub time_pattern: String,
    pub date_pattern: Option<String>,
    pub clock_24h: bool,
    pub custom_time: bool,
    pub show_date: bool,
    pub lang: mandara_i18n::Lang,
    pub time_text: String,
    pub ampm: Option<String>,
    pub date_text: Option<String>,
}

/// Copies the axis-aligned rectangle `rect` from `src` into `dst` row by row.
pub(super) fn blit_rect(dst: &mut PixmapMut<'_>, src: &Pixmap, rect: DamageRect) {
    let w = dst.width();
    let h = dst.height();
    debug_assert_eq!((w, h), (src.width(), src.height()));
    let r = rect.clamp(w, h);
    if r.is_empty() {
        return;
    }
    let stride = w as usize * BYTES_PER_PIXEL;
    let src_data = src.as_ref().data();
    let dst_data = dst.data_mut();
    if r.x == 0 && r.width == w {
        let start = r.y as usize * stride;
        let end = (r.y + r.height) as usize * stride;
        dst_data[start..end].copy_from_slice(&src_data[start..end]);
        return;
    }
    let x_off = r.x as usize * BYTES_PER_PIXEL;
    let row_bytes = r.width as usize * BYTES_PER_PIXEL;
    for y in r.y..(r.y + r.height) {
        let row_start = y as usize * stride + x_off;
        dst_data[row_start..row_start + row_bytes].copy_from_slice(&src_data[row_start..row_start + row_bytes]);
    }
}

/// Copies the intersection of `patch` (anchored at `(ox, oy)`) with `clip` into
/// `dst`.
pub(super) fn blit_patch_clipped(dst: &mut PixmapMut<'_>, patch: &Pixmap, (ox, oy): (u32, u32), clip: DamageRect) {
    let w = dst.width();
    let h = dst.height();
    let patch_rect = DamageRect { x: ox, y: oy, width: patch.width(), height: patch.height() }.clamp(w, h);
    let clip = clip.clamp(w, h);
    let x0 = patch_rect.x.max(clip.x);
    let y0 = patch_rect.y.max(clip.y);
    let x1 = patch_rect.x.saturating_add(patch_rect.width).min(clip.x.saturating_add(clip.width));
    let y1 = patch_rect.y.saturating_add(patch_rect.height).min(clip.y.saturating_add(clip.height));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let dst_stride = w as usize * BYTES_PER_PIXEL;
    let src_stride = patch.width() as usize * BYTES_PER_PIXEL;
    let copy_bytes = (x1 - x0) as usize * BYTES_PER_PIXEL;
    let src_data = patch.data();
    let dst_data = dst.data_mut();
    for y in y0..y1 {
        let dst_off = y as usize * dst_stride + x0 as usize * BYTES_PER_PIXEL;
        let src_off = (y - oy) as usize * src_stride + (x0 - ox) as usize * BYTES_PER_PIXEL;
        dst_data[dst_off..dst_off + copy_bytes].copy_from_slice(&src_data[src_off..src_off + copy_bytes]);
    }
}

/// Snapshots `rect` out of `src` into a tightly sized [`Pixmap`].
pub(super) fn snapshot_rect(src: &PixmapMut<'_>, rect: DamageRect) -> Option<Pixmap> {
    let r = rect.clamp(src.width(), src.height());
    if r.is_empty() {
        return None;
    }
    let mut out = Pixmap::new(r.width, r.height)?;
    let src_stride = src.width() as usize * BYTES_PER_PIXEL;
    let dst_stride = r.width as usize * BYTES_PER_PIXEL;
    let x_off = r.x as usize * BYTES_PER_PIXEL;
    let src_data = src.as_ref().data();
    let dst_data = out.data_mut();
    for row in 0..r.height {
        let src_off = (r.y + row) as usize * src_stride + x_off;
        let dst_off = row as usize * dst_stride;
        dst_data[dst_off..dst_off + dst_stride].copy_from_slice(&src_data[src_off..src_off + dst_stride]);
    }
    Some(out)
}

/// Multiplies the RGB channels of a premultiplied frame inside `rect` by
/// `1 - alpha`, leaving alpha and pixels outside `rect` untouched.
pub(super) fn apply_soft_tint_rect(pm: &mut PixmapMut<'_>, rect: DamageRect, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let w = pm.width();
    let h = pm.height();
    let r = rect.clamp(w, h);
    if r.is_empty() {
        return;
    }
    let k = ((1.0 - alpha.clamp(0.0, 1.0)) * 256.0) as u16;
    let stride = w as usize * BYTES_PER_PIXEL;
    let data = pm.data_mut();
    if r.x == 0 && r.width == w {
        let start = r.y as usize * stride;
        let end = (r.y + r.height) as usize * stride;
        for rgba in data[start..end].as_chunks_mut::<4>().0 {
            for channel in &mut rgba[..3] {
                *channel = ((u16::from(*channel) * k) >> 8) as u8;
            }
        }
        return;
    }
    let x_off = r.x as usize * BYTES_PER_PIXEL;
    let row_bytes = r.width as usize * BYTES_PER_PIXEL;
    for y in r.y..(r.y + r.height) {
        let row_start = y as usize * stride + x_off;
        for rgba in data[row_start..row_start + row_bytes].as_chunks_mut::<4>().0 {
            for channel in &mut rgba[..3] {
                *channel = ((u16::from(*channel) * k) >> 8) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_frame_tracks_floating_pill_lifecycle_and_idle_zero_cost() {
        let auth = DamageRect { x: 400, y: 600, width: 320, height: 80 };
        let pill = DamageRect { x: 560, y: 12, width: 120, height: 64 };
        let surface = (1280, 800);

        // 1. Idle pill adds zero damage and skips pill pass.
        let idle = DynamicRegions { auth, avatar: DamageRect::EMPTY, avatar_dirty: false, pill: DamageRect::EMPTY }
            .plan_frame(Some(auth), None, None, None, surface);
        assert_eq!(idle.current_damage, auth);
        assert_eq!(idle.paint_rect, auth);
        assert!(!idle.draw_pill);

        // 2. Active pill unions into current_damage and paint_rect and enables draw_pill.
        let active = DynamicRegions { auth, avatar: DamageRect::EMPTY, avatar_dirty: false, pill }
            .plan_frame(Some(auth), None, None, None, surface);
        assert!(active.draw_pill);
        assert!(active.current_damage.contains(pill));
        assert!(active.paint_rect.contains(pill));

        // 3. Pill closing to EMPTY repairs prev_pill_rect while skipping draw_pill.
        let closing = DynamicRegions { auth, avatar: DamageRect::EMPTY, avatar_dirty: false, pill: DamageRect::EMPTY }
            .plan_frame(Some(auth), None, Some(pill), None, surface);
        assert!(!closing.draw_pill);
        assert!(closing.current_damage.contains(pill));
        assert!(closing.paint_rect.contains(pill));
    }
}
