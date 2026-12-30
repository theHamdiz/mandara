//! The lock screen's Material You design (`lock.design = "material-you"`).
//!
//! Material 3 Expressive on the software canvas: colours made from the
//! wallpaper (Material's tonal scheme from its leading colour, picked when
//! the wallpaper is decoded), a big stacked clock whose variable weight
//! grows from thin as the screen appears, the weather, the track and the
//! notification count as tonal chips, and one tonal card holding the
//! scalloped avatar, the name and a filled password field with a tonal
//! button beside it. The avatar turns a little with each keystroke and
//! morphs into a circle while the password is checked; the button squares
//! off at the same time and shows Material's loading indicator. Corner
//! sizes are Material's (32 px cards, 16 px fields, 8 px chips) and the
//! springs are its expressive motion tokens; with reduced motion every
//! spring snaps.
//!
//! The Mandara design keeps its own painter in `mod.rs`; nothing here runs
//! for it.

use std::time::Instant;

use mandara_core::password_symbols::Symbol;
use mandara_core::session_lock::{DamageRect, SurfaceInfo};
use mandara_core::{SpringConfig, avatar_shape};
use mandara_i18n::t;
use mandara_theme::{Color, MandaraPalette};
use tiny_skia::PixmapMut;

use super::cache;
use super::paint::{self, Font};
use super::{L, LockScreen, Note, Phase, initials, scan};
use crate::components::motion::Feel;
use crate::components::tonal::Tonal;
use crate::components::{ButtonDesign, InputDesign, buttons, inputs};

/// Each keystroke turns the avatar this far (radians).
pub(super) const SPIN_PER_KEY: f32 = std::f32::consts::PI / 12.0;
/// How far toward a circle the avatar morphs while checking.
pub(super) const MORPH_CHECKING: f32 = 0.6;

// Layout, logical px on a 1080 px tall screen (scaled like the Mandara
// design's, `login_layout`).
const DATE_TOP: f32 = 64.0;
const DATE_SIZE: f32 = 20.0;
const CLOCK_TOP: f32 = 96.0;
const CLOCK_SIZE: f32 = 132.0;
/// Stacked lines, as a share of the digits' size.
const CLOCK_LINE: f32 = 0.98;
/// The clock's weight: thin as the screen appears, regular once shown,
/// in steps (each weight is shaped once).
const CLOCK_WEIGHT: (f32, f32) = (250.0, 500.0);
const WEIGHT_STEP: f32 = 50.0;
const CHIP_H: f32 = 32.0;
const CHIP_TEXT: f32 = 13.0;
const CHIP_PAD: f32 = 12.0;
const CHIP_GAP: f32 = 8.0;
const CHIP_RADIUS: f32 = 8.0;
/// The info chips' tonal surface over the wallpaper.
const CHIP_ALPHA: f32 = 0.85;
const CARD_CENTER: f32 = 170.0;
const CARD_W: f32 = 400.0;
const CARD_PAD: f32 = 28.0;
const CARD_RADIUS: f32 = 32.0;
const CARD_ALPHA: f32 = 0.92;
const AVATAR: f32 = 104.0;
/// A picture inside the scalloped shape, share of its size.
const AVATAR_INNER: f32 = 0.84;
const NAME_SIZE: f32 = 20.0;
const NAME_LINE: f32 = 26.0;
const GAP: f32 = 12.0;
const FIELD_GAP: f32 = 20.0;
const FIELD_H: f32 = 56.0;
const FIELD_RADIUS: f32 = 16.0;
const FIELD_PAD: f32 = 16.0;
const FIELD_ALPHA: f32 = 0.96;
/// The password symbols' text size in the field.
const SYMBOL_TEXT: f32 = 20.0;
const BUTTON_GAP: f32 = 8.0;
/// Glyph radius as a share of Material You's Expressive icon button size.
const BUTTON_GLYPH_RATIO: f32 = 0.22;
/// Idle padlock scale relative to the Expressive button's glyph radius.
const BUTTON_PADLOCK_SCALE: f32 = 1.1;
const LABEL_SIZE: f32 = 11.5;
const SUPPORT_H: f32 = 24.0;
const SUPPORT_SIZE: f32 = 12.5;
const FOOT_MARGIN: f32 = 28.0;
/// Minimum vertical clearance kept between the info chips, the card, and the footer.
const CARD_CLEARANCE: f32 = 12.0;
/// The tinted hours' lightness on dark themes (a light tone of the
/// accent) and its ceiling on light themes.
const TINT_LIGHTNESS: (f32, f32) = (0.84, 0.45);
/// The loading indicator turns this fast (radians per second) and breathes
/// at this rate.
const LOADER_TURN: f32 = 4.0;
const LOADER_BREATH: f32 = 3.0;
/// The indicator's smallest size while it breathes, share of its largest.
const LOADER_REST: f32 = 0.8;

/// The share of the wallpaper (from the top) whose lightness sets the
/// extra scrim.
pub(super) const LUMA_SHARE: f32 = 0.5;

/// The extra scrim over a wallpaper this light (none for a dark one).
pub(super) fn extra_scrim(luma: Option<f32>) -> f32 {
    luma.map_or(0.0, crate::components::tonal::scrim_for_luma)
}

/// How light (sRGB luma) every part of the backdrop must be under Meridian's
/// dark text, which has no card behind it, and the strongest wash.
const PAPER_LUMA: f32 = 0.85;
const PAPER_WASH_MAX: f32 = 0.9;
/// Points looked at across and down: the backdrop is blurred, so a few
/// find its darkest part.
const PAPER_SAMPLES: (u32, u32) = (24, 14);

/// The wash of `paper` (alpha) that keeps dark text readable over the
/// darkest part of `backdrop`: none over a light one.
pub(super) fn paper_wash(backdrop: &tiny_skia::Pixmap, paper: Color) -> f32 {
    let luma = |r: f32, g: f32, b: f32| 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let (across, down) = PAPER_SAMPLES;
    let at = |i: u32, n: u32, size: u32| ((2 * i + 1) * size / (2 * n)).min(size - 1);
    let darkest = (0..down)
        .flat_map(|y| (0..across).map(move |x| (x, y)))
        .filter_map(|(x, y)| backdrop.pixel(at(x, across, backdrop.width()), at(y, down, backdrop.height())))
        .map(|c| luma(f32::from(c.red()), f32::from(c.green()), f32::from(c.blue())) / 255.0)
        .fold(1.0, f32::min);
    let s = paper.to_srgba();
    let paper = luma(s.red, s.green, s.blue);
    if darkest >= PAPER_LUMA || paper <= darkest {
        return 0.0;
    }
    ((PAPER_LUMA - darkest) / (paper - darkest)).clamp(0.0, PAPER_WASH_MAX)
}

/// A Material motion token as a lock-screen spring.
pub(super) fn spring(feel: Feel) -> SpringConfig {
    let (ratio, stiffness) = feel.tokens();
    SpringConfig::new(stiffness, 2.0 * ratio * stiffness.sqrt(), 1.0)
}

/// The clock's weight `presence` of the way in, in steps.
pub(super) fn clock_weight(presence: f32) -> u16 {
    let w = CLOCK_WEIGHT.0 + (CLOCK_WEIGHT.1 - CLOCK_WEIGHT.0) * presence.clamp(0.0, 1.0);
    ((w / WEIGHT_STEP).round() * WEIGHT_STEP) as u16
}

/// The card's height (unscaled) with or without the avatar.
pub(super) fn card_height(avatar: bool) -> f32 {
    CARD_PAD * 2.0 + if avatar { AVATAR + GAP } else { 0.0 } + NAME_LINE + FIELD_GAP + FIELD_H + SUPPORT_H
}

/// Where the card sits on a `height`-tall screen (logical px): top and
/// bottom edges.
pub(super) fn card_span(height: f32, avatar: bool) -> (f32, f32) {
    let u = L::scale(height);
    let centre = height / 2.0 + CARD_CENTER * u;
    let h = card_height(avatar) * u;
    (centre - h / 2.0, centre + h / 2.0)
}

/// Effective logical clock font size for Material You: keeps the requested
/// `clock_scale` whenever the clock, chips, card, and footer all fit, and caps
/// only when a large clock would push the card into the footer.
pub(super) fn fitted_clock_size(height: f32, clock_scale: f32, stacked: bool, has_chips: bool, avatar: bool) -> f32 {
    let u = L::scale(height);
    let requested = CLOCK_SIZE * clock_scale * u;
    let gap = CARD_CLEARANCE * u;
    let max_card_bottom = height - (FOOT_MARGIN + CHIP_H) * u - gap;
    let max_chips_bottom = max_card_bottom - card_height(avatar) * u - gap;
    let chips_extra = if has_chips { (8.0 + CHIP_H) * u } else { 0.0 };
    let max_clock_bottom = max_chips_bottom - chips_extra;
    let line_factor = if stacked { CLOCK_LINE + 1.25 } else { 1.25 };
    let max_size = ((max_clock_bottom - CLOCK_TOP * u) / line_factor).max(CLOCK_SIZE * 0.5 * u);
    requested.min(max_size)
}

/// Card `(top, bottom)` in logical px, preserving [`card_span`] when chips fit
/// above it and nudging the card down (still clear of the footer) when a large
/// clock + info chip occupies `chips_bottom_logical`.
pub(super) fn placed_card_span(height: f32, avatar: bool, chips_bottom_logical: f32) -> (f32, f32) {
    let (default_top, default_bottom) = card_span(height, avatar);
    let h = default_bottom - default_top;
    let u = L::scale(height);
    let gap = CARD_CLEARANCE * u;
    let max_top = (height - (FOOT_MARGIN + CHIP_H) * u - gap - h).max(0.0);
    let top = default_top.max(chips_bottom_logical + gap).min(max_top);
    (top, top + h)
}

/// A rectangle whose top corners are rounded by `r` (Material's filled
/// field).
fn top_rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w / 2.0).min(h).max(0.0);
    const K: f32 = 0.552_284_8;
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(x, y + h);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - r * K, x + r - r * K, y, x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + r * K, y, x + w, y + r - r * K, x + w, y + r);
    pb.line_to(x + w, y + h);
    pb.close();
    pb.finish()
}

/// A light (dark theme) or deep (light theme) tone of the accent.
fn tint(p: &MandaraPalette) -> Color {
    let l = p.primary.lightness();
    p.primary.with_lightness(if p.is_dark { l.max(TINT_LIGHTNESS.0) } else { l.min(TINT_LIGHTNESS.1) })
}

/// Settled/frame layout coordinates of the focused Material You auth card,
/// reused between the static scene pass, dynamic auth/avatar passes and
/// dirty-rect computation.
#[derive(Copy, Clone)]
pub(super) struct MaterialLayout {
    pub unit: f32,
    pub cx: f32,
    pub card_x: f32,
    pub pad: f32,
    pub avatar_y: f32,
    pub field_y: f32,
    pub fh_px: f32,
    pub inner_w: f32,
    pub field_w: f32,
    pub show_avatar: bool,
    pub pill: scan::PillLayout,
}

impl LockScreen {
    /// The Material You design over the backdrop and widgets (uncached full
    /// draw used during reveal/exit animations and reference parity checks).
    pub(super) fn draw_material(
        &mut self,
        info: &SurfaceInfo,
        pm: &mut PixmapMut<'_>,
        now: Instant,
        clock_text: (&str, Option<&str>, Option<&str>),
        battery: Option<(u8, bool)>,
    ) {
        let s = info.scale;
        let reveal = self.reveal.value().clamp(0.0, 1.2);
        let exit = self.exit.value().clamp(0.0, 1.0);
        let presence = (reveal.min(1.0) * (1.0 - exit)).clamp(0.0, 1.0);
        let alpha = if self.demo { 1.0 } else { presence };
        let lift = (1.0 - reveal) * 28.0 * s - exit * 22.0 * s;

        if let Some(layout) = self.draw_material_static(info, pm, (lift, alpha, presence), clock_text, battery) {
            let tonal = Tonal::of(&self.palette);
            self.draw_material_avatar(pm, &layout, alpha, &tonal);
            self.draw_material_auth(info, pm, now, &layout, alpha, &tonal);
            self.draw_floating_pill(pm, layout.pill, s, alpha);
        }
        if self.demo {
            paint::fade(pm, presence);
        }
    }

    /// Paints every static Material You element (date, clock, info chips, card
    /// shadow & fill, greeting and footer) without the dynamic scalloped avatar
    /// or auth field/button/support text.
    pub(super) fn draw_material_static(
        &mut self,
        info: &SurfaceInfo,
        pm: &mut PixmapMut<'_>,
        (lift, alpha, presence): (f32, f32, f32),
        (time, ampm, date): (&str, Option<&str>, Option<&str>),
        battery: Option<(u8, bool)>,
    ) -> Option<MaterialLayout> {
        let s = info.scale;
        let (fw, fh) = (pm.width() as f32, pm.height() as f32);
        let cx = fw / 2.0;
        let p = self.palette.clone();
        let tonal = Tonal::of(&p);
        let unit = L::scale(info.height as f32) * s;

        // Date over a big stacked clock: hours in a tone of the accent,
        // minutes in the text colour; the weight grows as it appears.
        if let Some(date) = date {
            let font = Font { family: &self.fonts.ui, size: DATE_SIZE * unit, weight: 500, tabular: true, tracking: 0.0 };
            self.text.draw_centered(pm, date, &font, cx, DATE_TOP * unit + lift, p.on_surface, alpha * 0.92);
        }
        let display = self.fonts.display.clone();
        let avatar = self.look.cfg.show_avatar;
        let has_chips = self.look.snapshot.weather.is_some() || self.look.snapshot.media.is_some() || self.look.snapshot.notifications > 0;
        let stacked = time.contains(':') && !self.look.custom_time;
        let logical_size = fitted_clock_size(info.height as f32, self.look.cfg.clock_scale(), stacked, has_chips, avatar);
        let size = logical_size * s;
        let clock = Font { family: &display, size, weight: clock_weight(if self.look.reduced_motion { 1.0 } else { presence }), tabular: true, tracking: -0.01 };
        let top = CLOCK_TOP * unit + lift;
        let mut bottom = top;
        match time.split_once(':') {
            Some((hours, minutes)) if !self.look.custom_time => {
                // Seconds (a custom pattern) stay on the minutes line.
                let (_, lh) = self.text.measure(hours, &clock);
                self.draw_clock_text(pm, hours, &clock, cx, top, tint(&p), alpha, false);
                let y = top + size * CLOCK_LINE;
                let (mw, _) = self.draw_clock_text(pm, minutes, &clock, cx, y, p.on_surface, alpha, true);
                if let Some(a) = ampm {
                    let small = Font { family: &self.fonts.ui, size: size * 0.2, weight: 500, tabular: false, tracking: 0.06 };
                    self.text.draw(pm, a, &small, cx + mw / 2.0 + 10.0 * s, y + lh * 0.55, p.on_surface_variant, alpha);
                }
                bottom = y + lh;
            }
            _ => {
                let (_, lh) = self.draw_clock_text(pm, time, &clock, cx, top, p.on_surface, alpha, false);
                bottom += lh;
            }
        }
        self.draw_info_chips(pm, cx, bottom, alpha, unit, &tonal);
        if !info.focused {
            return None;
        }

        // The tonal card.
        let width_scale = self.look.cfg.field_width() / mandara_config::desktop::defaults::LOCK_FIELD_W_PX;
        let card_w = (CARD_W * width_scale * unit).min(fw - 2.0 * FOOT_MARGIN * s).max(200.0 * s);
        let chips_bottom_logical = (bottom - lift) / s + if has_chips { (8.0 + CHIP_H) * L::scale(info.height as f32) } else { 0.0 };
        let (card_top_logical, _) = placed_card_span(info.height as f32, avatar, chips_bottom_logical);
        let card_h = card_height(avatar) * unit;
        let card_x = cx - card_w / 2.0;
        let card_y = card_top_logical * s + lift * 0.6;
        let card = paint::rounded_rect(card_x, card_y, card_w, card_h, CARD_RADIUS * unit);
        paint::soft_shadow(pm, card_x, card_y, card_w, card_h, CARD_RADIUS * unit, 12.0 * s, 0.22 * alpha);
        paint::fill(pm, &card, &paint::solid(p.surface_container, CARD_ALPHA * alpha));
        let pad = CARD_PAD * unit;
        let avatar_y = card_y + pad;
        let name_y = if avatar { avatar_y + (AVATAR + GAP) * unit } else { avatar_y };
        let name = Font { family: &self.fonts.ui, size: NAME_SIZE * unit, weight: 600, tabular: false, tracking: 0.0 };
        let heading = self.look.resolved_greeting(&self.user.display);
        self.text.draw_centered(pm, &heading, &name, cx, name_y, p.on_surface, alpha);
        let field_y = name_y + (NAME_LINE + FIELD_GAP) * unit;

        // Footer: battery and keyboard layout as assist chips, the demo hint.
        let foot_y = fh - (FOOT_MARGIN + CHIP_H) * unit;
        if let Some((pct, charging)) = battery {
            let label = if charging { format!("{pct}% ⚡") } else { format!("{pct}%") };
            let ink = if pct <= self.look.cfg.low_battery() && !charging { p.urgent_coral } else { p.on_surface };
            let w = self.chip_width(&label, unit);
            let x = if self.rtl { fw - FOOT_MARGIN * unit - w } else { FOOT_MARGIN * unit };
            self.draw_chip(pm, (x, foot_y), &label, None, Some(p.outline), ink, alpha, unit);
        }
        if !self.keyboard.layout.is_empty() {
            let layout = self.keyboard.layout.clone();
            let w = self.chip_width(&layout, unit);
            let x = if self.rtl { FOOT_MARGIN * unit } else { fw - FOOT_MARGIN * unit - w };
            self.draw_chip(pm, (x, foot_y), &layout, None, Some(p.outline), p.on_surface, alpha, unit);
        }
        if self.demo {
            let foot = Font { family: &self.fonts.ui, size: 12.5 * s, weight: 450, tabular: false, tracking: 0.02 };
            self.text.draw_centered(pm, t("Preview — any password unlocks · Esc closes"), &foot, cx, foot_y + 8.0 * unit, p.on_surface_variant, 0.8 * alpha);
        }

        let fh_px = FIELD_H * unit;
        let inner_w = card_w - 2.0 * pad;
        let field_w = inner_w - fh_px - BUTTON_GAP * unit;
        let pill = self.floating_pill_layout(fw, fh, lift, unit, 0.0, card_y, field_y, None);
        Some(MaterialLayout { unit, cx, card_x, pad, avatar_y, field_y, fh_px, inner_w, field_w, show_avatar: avatar, pill })
    }

    /// Paints the Material You scalloped avatar (rotates on keystrokes and
    /// morphs toward a circle while checking).
    pub(super) fn draw_material_avatar(
        &mut self,
        pm: &mut PixmapMut<'_>,
        layout: &MaterialLayout,
        alpha: f32,
        tonal: &Tonal,
    ) {
        if !layout.show_avatar {
            return;
        }
        let side = AVATAR * layout.unit;
        let (ax, ay) = (layout.cx - side / 2.0, layout.avatar_y);
        let cy = ay + side / 2.0;
        let turn = tiny_skia::Transform::from_rotate_at(self.spin.value().to_degrees(), layout.cx, cy);
        if let Some(path) = avatar_shape::skia_path(self.morph.value(), ax, ay, side) {
            pm.fill_path(&path, &paint::solid(tonal.primary_container, alpha), tiny_skia::FillRule::Winding, turn, None);
        }
        let r = side / 2.0 * AVATAR_INNER;
        match &self.avatar {
            Some(img) => paint::image_circle(pm, img, layout.cx, cy, r, alpha),
            None => {
                let mono = Font { family: &self.fonts.display, size: r * 0.82, weight: 600, tabular: false, tracking: 0.0 };
                let letters = initials(&self.user.display);
                let (_, lh) = self.text.measure(&letters, &mono);
                self.text.draw_centered(pm, &letters, &mono, layout.cx, cy - lh / 2.0, tonal.on_primary_container, alpha);
            }
        }
    }

    /// Paints the dynamic Material You auth controls (password field, symbols,
    /// Expressive button with status glyph, and supporting status line).
    pub(super) fn draw_material_auth(
        &mut self,
        info: &SurfaceInfo,
        pm: &mut PixmapMut<'_>,
        now: Instant,
        layout: &MaterialLayout,
        alpha: f32,
        tonal: &Tonal,
    ) {
        let s = info.scale;
        let unit = layout.unit;
        let y = layout.field_y;
        let fh_px = layout.fh_px;
        let inner_w = layout.inner_w;
        let field_w = layout.field_w;
        let shake = self.shake.value() * s;
        let (field_x, button_x) = if self.rtl {
            (layout.card_x + layout.pad + fh_px + BUTTON_GAP * unit, layout.card_x + layout.pad)
        } else {
            (layout.card_x + layout.pad, layout.card_x + layout.pad + field_w + BUTTON_GAP * unit)
        };
        let (field_x, button_x) = (field_x + shake, button_x + shake);
        let look = inputs::look(InputDesign::Filled, true, &self.palette);
        let container = look.fill.unwrap_or(self.palette.surface_container_high);
        let flash = self.flash.value().clamp(0.0, 1.0);
        let (edge, edge_px) = look.edge.unwrap_or((self.palette.primary, inputs::EDGE_PX.1));
        let edge = if flash > 0.01 { edge.mix(self.palette.urgent_coral, flash) } else { edge };
        let error = matches!(self.note, Some(Note::Error(_)));
        let edge = if error { self.palette.urgent_coral } else { edge };
        match self.look.cfg.field_style {
            mandara_config::desktop::LockFieldStyle::Glass => {
                paint::fill(pm, &top_rounded(field_x, y, field_w, fh_px, FIELD_RADIUS * unit), &paint::solid(container, FIELD_ALPHA * alpha));
                if let Some(rect) = tiny_skia::Rect::from_xywh(field_x, y + fh_px - edge_px * s, field_w, edge_px * s) {
                    pm.fill_rect(rect, &paint::solid(edge, alpha), tiny_skia::Transform::identity(), None);
                }
            }
            mandara_config::desktop::LockFieldStyle::Solid => {
                let rect = paint::rounded_rect(field_x, y, field_w, fh_px, FIELD_RADIUS * unit);
                paint::fill(pm, &rect, &paint::solid(self.palette.surface_container_high, alpha));
                paint::stroke(pm, &rect, &paint::solid(edge, 0.7 * alpha), 1.0 * s);
            }
            mandara_config::desktop::LockFieldStyle::Outlined => {
                let rect = paint::rounded_rect(field_x, y, field_w, fh_px, FIELD_RADIUS * unit);
                paint::fill(pm, &rect, &paint::solid(container, 0.22 * alpha));
                paint::stroke(pm, &rect, &paint::solid(edge, 0.9 * alpha), 1.5 * s);
            }
            mandara_config::desktop::LockFieldStyle::Underline => {
                if let Some(rect) = tiny_skia::Rect::from_xywh(field_x, y + fh_px - edge_px * s, field_w, edge_px * s) {
                    pm.fill_rect(rect, &paint::solid(edge, alpha), tiny_skia::Transform::identity(), None);
                }
            }
        }
        let n = self.dots_visible();
        let hint_size = 15.0 * unit;
        let text_px = if self.is_secret_input() || self.phase != Phase::Idle { SYMBOL_TEXT * unit } else { hint_size };
        let field_l = field_x + FIELD_PAD * unit;
        let field_r = field_x + field_w - FIELD_PAD * unit;
        let mut row_y = y + fh_px / 2.0;
        let field_room = (field_r - field_l).max(0.0);
        {
            let Self { fonts, text, palette, active_prompt, look, rtl, phase, .. } = self;
            let raw_prompt = super::resolve_field_prompt(active_prompt.as_ref(), look);
            if n == 0 && *phase == Phase::Idle {
                let hint = Font { family: &fonts.ui, size: hint_size, weight: 400, tabular: false, tracking: 0.0 };
                let prompt = text.shortened_cow(raw_prompt, &hint, field_room);
                let (lw, lh) = text.measure(&prompt, &hint);
                let lx = if *rtl { field_r - lw } else { field_l };
                text.draw(pm, &prompt, &hint, lx, y + (fh_px - lh) / 2.0, palette.on_surface_variant, alpha);
            } else {
                let small = Font { family: &fonts.ui, size: LABEL_SIZE * unit, weight: 500, tabular: false, tracking: 0.0 };
                let prompt = text.shortened_cow(raw_prompt, &small, field_room);
                let (lw, _) = text.measure(&prompt, &small);
                let lx = if *rtl { field_r - lw } else { field_l };
                text.draw(pm, &prompt, &small, lx, y + 7.0 * unit, if error { palette.urgent_coral } else { palette.primary }, alpha);
                row_y = y + fh_px * 0.62;
            }
        }
        self.draw_field_input(pm, (field_l, field_r, row_y), text_px, alpha, now);

        let p = &self.palette;
        let busy = self.phase != Phase::Idle;
        let filled = n > 0 || busy;
        let radius = buttons::icon_radius(ButtonDesign::Expressive, fh_px, self.morph.value() / MORPH_CHECKING);
        let match_tint = self.scan.match_tint();
        let miss_pulse = self.scan.miss_pulse();
        let is_matched = self.scan.state() == scan::ScanState::Matched;
        let is_biometric_scanning = self.is_biometric_scanning();
        let ignite = scan::badge_ignite(self.scan.open());
        let (bg, ink) = if is_matched || match_tint > scan::ACTIVE_EPSILON {
            let bg = scan::mix_match_color(p.primary, p, match_tint);
            (bg, scan::match_ink(bg, p.on_primary, p, match_tint))
        } else if is_biometric_scanning {
            let bg = tonal.secondary_container.mix(p.primary, ignite);
            let preferred = tonal.on_secondary_container.mix(p.on_primary, ignite);
            (bg, scan::contrast_ink(bg, preferred, p))
        } else if filled {
            (p.primary, p.on_primary)
        } else if miss_pulse > scan::ACTIVE_EPSILON {
            let bg = scan::mix_miss_color(tonal.secondary_container, p, miss_pulse);
            (bg, scan::contrast_ink(bg, tonal.on_secondary_container, p))
        } else {
            (tonal.secondary_container, tonal.on_secondary_container)
        };
        let scan_ctx = scan::PaintCtx { palette: p, alpha, scale: s, reduced_motion: self.look.reduced_motion };
        paint::fill(pm, &paint::rounded_rect(button_x, y, fh_px, fh_px, radius), &paint::solid(bg, alpha));
        let (bx, by, br) = (button_x + fh_px / 2.0, y + fh_px / 2.0, fh_px * BUTTON_GLYPH_RATIO);
        if is_biometric_scanning {
            if ignite < 1.0 - scan::ACTIVE_EPSILON {
                super::draw_padlock(pm, bx, by, br * BUTTON_PADLOCK_SCALE, ink, alpha * (1.0 - ignite), s);
            }
            self.scan.draw_quiet_badge_dot(pm, (bx, by), br, ink, &scan_ctx);
        } else if is_matched {
            let progress = self.scan.check_progress();
            self.scan.draw_quiet_badge_dot(pm, (bx, by), br, ink, &scan_ctx);
            if progress > scan::PILL_VISIBLE_EPSILON {
                scan::draw_progressive_check(pm, (bx, by), br, progress, ink, &scan_ctx);
            }
        } else {
            match self.phase {
                Phase::Checking => {
                    let t = if self.look.reduced_motion { 0.0 } else { self.spinner_elapsed };
                    let side = br * 2.6 * (LOADER_REST + (1.0 - LOADER_REST) * ((t * LOADER_BREATH).sin() * 0.5 + 0.5));
                    if let Some(path) = Symbol::Cookie6.skia_path() {
                        let turn = tiny_skia::Transform::from_row(side, 0.0, 0.0, side, bx - side / 2.0, by - side / 2.0).post_concat(tiny_skia::Transform::from_rotate_at((t * LOADER_TURN).to_degrees(), bx, by));
                        pm.fill_path(path, &paint::solid(ink, alpha), tiny_skia::FillRule::Winding, turn, None);
                    }
                }
                Phase::Unlocking => scan::draw_progressive_check(pm, (bx, by), br, 1.0, ink, &scan_ctx),
                Phase::Idle if filled => {
                    if self.rtl {
                        draw_arrow_back(pm, bx, by, br, ink, alpha, s);
                    } else {
                        super::draw_arrow(pm, bx, by, br, ink, alpha, s);
                    }
                }
                Phase::Idle => super::draw_padlock(pm, bx, by, br * BUTTON_PADLOCK_SCALE, ink, alpha, s),
            }
        }

        // Supporting text under the field, from its start edge.
        let sy = y + fh_px + 6.0 * unit;
        let checking_label = self.checking_label();
        let Self { fonts, text, palette, note, phase, keyboard, rtl, .. } = self;
        let support = Font { family: &fonts.ui, size: SUPPORT_SIZE * unit, weight: 500, tabular: false, tracking: 0.0 };
        let line: Option<(&str, Color)> = match note {
            Some(Note::Error(m)) => Some((m.as_str(), palette.urgent_coral.with_lightness(palette.urgent_coral.lightness().max(if palette.is_dark { TINT_LIGHTNESS.0 } else { 0.0 })))),
            Some(Note::Info(m)) => Some((m.as_str(), palette.on_surface_variant)),
            None if *phase == Phase::Checking => Some((checking_label, palette.on_surface_variant)),
            None if keyboard.caps_lock => Some((t("Caps Lock is on"), palette.warning_amber)),
            None => None,
        };
        if let Some((raw, ink)) = line {
            let support_room = (inner_w - FIELD_PAD * unit).max(unit);
            let shown = text.shortened_cow(raw, &support, support_room);
            let (lw, _) = text.measure(&shown, &support);
            let lx = if *rtl { field_r - lw } else { field_l };
            text.draw(pm, &shown, &support, lx, sy, ink, alpha);
        }
    }

    /// Computes exact dynamic bounding boxes for the settled Material You card
    /// (auth field + Expressive button + supporting text, scalloped avatar
    /// tracked independently by `(morph, spin)`, and the standalone floating
    /// biometric pill).
    pub(super) fn material_dynamic_regions(
        &self,
        info: &SurfaceInfo,
        (w, h): (u32, u32),
        layout: &MaterialLayout,
        prev_avatar_pose: Option<(u32, u32)>,
    ) -> (cache::DynamicRegions, Option<(u32, u32)>) {
        let s = info.scale;
        let unit = layout.unit;
        let shake = self.shake.value() * s;
        let (field_x, button_x) = if self.rtl {
            (layout.card_x + layout.pad + layout.fh_px + BUTTON_GAP * unit, layout.card_x + layout.pad)
        } else {
            (layout.card_x + layout.pad, layout.card_x + layout.pad + layout.field_w + BUTTON_GAP * unit)
        };
        let (field_x, button_x) = (field_x + shake, button_x + shake);
        let aa_pad = (4.0 * s.max(unit)).max(4.0);
        let mut x0 = field_x.min(button_x) - aa_pad;
        let mut x1 = (field_x + layout.field_w).max(button_x + layout.fh_px) + aa_pad;
        let y0 = layout.field_y - aa_pad;
        let mut y1 = layout.field_y + layout.fh_px + aa_pad;

        let has_support = self.note.is_some() || self.phase == Phase::Checking || self.keyboard.caps_lock;
        if has_support {
            let field_l = field_x + FIELD_PAD * unit;
            let field_r = field_x + layout.field_w - FIELD_PAD * unit;
            let support_room = (layout.inner_w - FIELD_PAD * unit).max(unit);
            let text_pad = (SUPPORT_SIZE * unit * 0.75).max(8.0 * s);
            let (sx0, sx1) = if self.rtl {
                (field_r - support_room - text_pad, field_r + text_pad)
            } else {
                (field_l - text_pad, field_l + support_room + text_pad)
            };
            x0 = x0.min(sx0);
            x1 = x1.max(sx1);
            let sy = layout.field_y + layout.fh_px + 6.0 * unit;
            y1 = y1.max(sy + SUPPORT_SIZE * unit * 2.0 + text_pad);
        }
        let auth = DamageRect::from_f32_bounds(x0, y0, x1, y1, w, h);

        let (avatar, pose, avatar_dirty) = if layout.show_avatar {
            let side = AVATAR * unit;
            let ax = layout.cx - side / 2.0;
            let ay = layout.avatar_y;
            let pad = (4.0 * s).max(4.0);
            let rect = DamageRect::from_f32_bounds(ax - pad, ay - pad, ax + side + pad, ay + side + pad, w, h);
            let pose = Some((self.morph.value().to_bits(), self.spin.value().to_bits()));
            (rect, pose, prev_avatar_pose != pose)
        } else {
            (DamageRect::EMPTY, None, false)
        };

        let pill = self.scan.pill_bounds(layout.pill, s, (w, h));
        (cache::DynamicRegions { auth, avatar, avatar_dirty, pill }, pose)
    }

    /// Weather, the track playing and the notification count as tonal
    /// chips centred under the clock.
    fn draw_info_chips(&mut self, pm: &mut PixmapMut<'_>, cx: f32, top: f32, alpha: f32, unit: f32, tonal: &Tonal) {
        let ui = self.fonts.ui.clone();
        let font = Font { family: &ui, size: CHIP_TEXT * unit, weight: 500, tabular: true, tracking: 0.0 };
        let (pad, gap) = (2.0 * CHIP_PAD * unit, CHIP_GAP * unit);
        let parts = super::info_parts(&mut self.text, &self.look, self.rtl, &font, pm.width() as f32 - 2.0 * FOOT_MARGIN * unit, pad, gap);
        let total = parts.iter().map(|(_, w)| w + gap).sum::<f32>() - gap;
        let mut x = cx - total / 2.0;
        let y = top + 8.0 * unit;
        for (text, w) in parts {
            self.draw_chip(pm, (x, y), &text, Some(tonal.surface_highest.with_alpha(CHIP_ALPHA)), None, self.palette.on_surface, alpha, unit);
            x += w + gap;
        }
    }

    fn chip_width(&mut self, text: &str, unit: f32) -> f32 {
        let font = Font { family: &self.fonts.ui, size: CHIP_TEXT * unit, weight: 500, tabular: true, tracking: 0.0 };
        self.text.measure(text, &font).0 + 2.0 * CHIP_PAD * unit
    }

    /// A Material chip at `(x, y)`: tonal (`fill`) or outlined.
    #[expect(clippy::too_many_arguments, reason = "a chip's place, text and three colours")]
    fn draw_chip(&mut self, pm: &mut PixmapMut<'_>, (x, y): (f32, f32), text: &str, fill: Option<Color>, outline: Option<Color>, ink: Color, alpha: f32, unit: f32) {
        let font = Font { family: &self.fonts.ui, size: CHIP_TEXT * unit, weight: 500, tabular: true, tracking: 0.0 };
        let (tw, th) = self.text.measure(text, &font);
        let (w, h) = (tw + 2.0 * CHIP_PAD * unit, CHIP_H * unit);
        let shape = paint::rounded_rect(x, y, w, h, CHIP_RADIUS * unit);
        if let Some(c) = fill {
            paint::fill(pm, &shape, &paint::solid(c, alpha));
        }
        if let Some(c) = outline {
            paint::stroke(pm, &shape, &paint::solid(c, 0.9 * alpha), unit.max(1.0));
        }
        self.text.draw(pm, text, &font, x + CHIP_PAD * unit, y + (h - th) / 2.0, ink, alpha);
    }
}

/// An arrow pointing left (the send button in right-to-left languages).
fn draw_arrow_back(pm: &mut PixmapMut<'_>, cx: f32, cy: f32, r: f32, c: Color, alpha: f32, s: f32) {
    let mut pb = tiny_skia::PathBuilder::new();
    pb.move_to(cx + r, cy);
    pb.line_to(cx - r, cy);
    pb.move_to(cx - r * 0.25, cy - r * 0.75);
    pb.line_to(cx - r, cy);
    pb.line_to(cx - r * 0.25, cy + r * 0.75);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, &paint::solid(c, alpha), &super::round_stroke(2.2 * s), tiny_skia::Transform::identity(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_wallpapers_get_a_deeper_scrim() {
        assert_eq!(extra_scrim(None), 0.0);
        assert_eq!(extra_scrim(Some(0.2)), 0.0, "dark wallpapers keep theirs");
        assert!(extra_scrim(Some(0.9)) > extra_scrim(Some(0.6)));
        assert!(extra_scrim(Some(1.0)) <= 0.6);
    }

    #[test]
    fn the_clock_grows_from_thin_in_steps() {
        assert_eq!(clock_weight(0.0), 250);
        assert_eq!(clock_weight(1.0), 500);
        assert_eq!(clock_weight(7.0), 500);
        for k in 0..=20 {
            let w = clock_weight(k as f32 / 20.0);
            assert_eq!(w % WEIGHT_STEP as u16, 0, "{w}");
        }
    }

    /// The card clears the clock and the footer on every screen size.
    #[test]
    fn the_card_fits_between_the_clock_and_the_footer() {
        for height in [600.0, 720.0, 768.0, 900.0, 1080.0, 1440.0, 1600.0, 2160.0] {
            let u = L::scale(height);
            let clock_bottom = (CLOCK_TOP + CLOCK_SIZE * (CLOCK_LINE + 1.25) + 8.0 + CHIP_H) * u;
            for avatar in [true, false] {
                let (default_top, _) = card_span(height, avatar);
                let (top, bottom) = placed_card_span(height, avatar, clock_bottom);
                assert_eq!(top, default_top, "{height}: default scale keeps exact card_span");
                assert!(top > clock_bottom, "{height}: card top {top} under the clock {clock_bottom}");
                assert!(bottom < height - (FOOT_MARGIN + CHIP_H) * u, "{height}: card bottom {bottom} above the footer");
            }
        }
    }

    #[test]
    fn card_clears_info_chips_and_footer_at_max_clock_scale() {
        for height in [600.0, 720.0, 900.0, 1080.0, 1440.0, 2160.0] {
            let u = L::scale(height);
            for avatar in [true, false] {
                for has_chips in [true, false] {
                    let clock_size = fitted_clock_size(height, 1.5, true, has_chips, avatar);
                    let chips_bottom = CLOCK_TOP * u + clock_size * (CLOCK_LINE + 1.25) + if has_chips { (8.0 + CHIP_H) * u } else { 0.0 };
                    let (top, bottom) = placed_card_span(height, avatar, chips_bottom);
                    assert!(
                        top >= chips_bottom + CARD_CLEARANCE * u - 0.01,
                        "{height} avatar={avatar} chips={has_chips}: card top {top} overlaps chips_bottom {chips_bottom}"
                    );
                    assert!(
                        bottom < height - (FOOT_MARGIN + CHIP_H) * u,
                        "{height} avatar={avatar} chips={has_chips}: card bottom {bottom} overlaps footer"
                    );
                }
            }
        }
    }
}
