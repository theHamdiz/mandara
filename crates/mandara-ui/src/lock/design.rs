//! Software counterparts of the login presets. Authentication and password
//! painting stay in the common locker; only composition and trim differ.

use super::{
    L, LockScreen,
    paint::{self, Font},
};
use mandara_config::desktop::LockDesign;
use mandara_core::session_lock::SurfaceInfo;
use std::time::Instant;
use tiny_skia::PixmapMut;

/// Below 3:2 the paired compositions stack to keep credentials readable.
pub(super) const SPLIT_ASPECT: f32 = 1.5;
/// Shared inset and panel height at the reference resolution.
const INSET: f32 = 120.0;
const PANEL_HEIGHT: f32 = 270.0;
pub(super) const PANEL_PAD: f32 = 32.0;
/// The editorial baseline, matching Meridian's login screen.
const HORIZON: f32 = 0.618;
/// Hairline grid pitch and opacity; decoration is static, with no timer.
const GRID: f32 = 120.0;
const GRID_ALPHA: f32 = 0.028;
/// The halo diameter relative to the login clock size.
const HALO_RATIO: f32 = 4.0;
/// Thin text used below the preset clocks, in reference pixels.
const DATE_SIZE: f32 = 15.0;
/// From the date to the line under it (of [`DATE_SIZE`]): the letters of an
/// Arabic date reach far down.
const DATE_LINE: f32 = 2.4;
/// Between that line and the Chrome Halo's ring.
const INFO_PAD: f32 = 14.0;

#[derive(Copy, Clone)]
pub(super) struct Layout {
    pub cx: f32,
    pub top: f32,
    pub name_x: f32,
    pub field_y: f32,
    pub card_width: f32,
    pub field_width: f32,
}

/// Outer margin around the password field (and its right-edge minimum padding).
const FIELD_MARGIN_MIN: f32 = 48.0;
const FIELD_WIDTH_MIN: f32 = 160.0;

/// Computes consistent `(card_width, field_width)` in physical pixels for preset
/// designs so the scaled password field never overflows its backing card.
pub(super) fn card_and_field_width(
    design: LockDesign,
    w: f32,
    s: f32,
    unit: f32,
    cfg_field_width: f32,
) -> Option<(f32, f32)> {
    let tokens = design.tokens()?;
    let base_field = ((tokens.card_width - PANEL_PAD * 2.0) * unit)
        .min(w - PANEL_PAD * unit * 2.0)
        .max(unit);
    let width_scale = cfg_field_width / mandara_config::desktop::defaults::LOCK_FIELD_W_PX;
    let desired_field = (base_field * width_scale)
        .min(w - FIELD_MARGIN_MIN * s)
        .max(FIELD_WIDTH_MIN * s);
    let card_w = (tokens.card_width * unit)
        .max(desired_field + PANEL_PAD * 2.0 * unit)
        .min(w - PANEL_PAD * unit);
    let field_w = if design == LockDesign::Meridian {
        desired_field.min(w / 2.0)
    } else {
        desired_field.min((card_w - PANEL_PAD * 2.0 * unit).max(unit))
    };
    Some((card_w, field_w))
}

#[cfg(test)]
pub(super) fn layout(
    design: LockDesign,
    w: f32,
    h: f32,
    unit: f32,
    rtl: bool,
    avatar: bool,
) -> Option<Layout> {
    layout_for(design, w, h, 1.0, unit, rtl, avatar, mandara_config::desktop::defaults::LOCK_FIELD_W_PX)
}

pub(super) fn layout_for(
    design: LockDesign,
    w: f32,
    h: f32,
    s: f32,
    unit: f32,
    rtl: bool,
    avatar: bool,
    cfg_field_width: f32,
) -> Option<Layout> {
    let tokens = design.tokens()?;
    let (card_width, field_width) = card_and_field_width(design, w, s, unit, cfg_field_width)?;
    let wide = w >= h * SPLIT_ASPECT;
    let side = if rtl { -1.0 } else { 1.0 };
    let half = card_width / 2.0;
    let offset = (w / 2.0 - INSET * unit - half).max(0.0);
    let cx = w / 2.0
        + match design {
            LockDesign::Ghostline if wide => -offset * side,
            LockDesign::ChromeHalo if wide => offset * side,
            _ => 0.0,
        };
    let avatar_size = if avatar { tokens.avatar } else { 0.0 };
    let top = h / 2.0 - avatar_size * unit / 2.0;
    if design == LockDesign::Meridian {
        let baseline = h * HORIZON;
        Some(Layout {
            cx: if wide {
                w / 2.0 + offset * side
            } else {
                w / 2.0
            },
            name_x: if wide {
                w / 2.0 - offset * side
            } else {
                w / 2.0
            },
            top: baseline - (if wide { tokens.name } else { tokens.name * 2.0 }) * unit,
            field_y: baseline - tokens.field_height * unit,
            card_width,
            field_width,
        })
    } else {
        Some(Layout {
            cx,
            top,
            name_x: cx,
            field_y: h / 2.0 + (INSET - tokens.avatar + avatar_size) * unit,
            card_width,
            field_width,
        })
    }
}

impl LockScreen {
    /// Paints the static portion of a preset design (`MidnightCard`,
    /// `Ghostline`, `ChromeHalo`, `Meridian`): trim, clock, date, info line,
    /// backing card, avatar, greeting and footer. Returns the focused
    /// [`super::LowerLayout`] when `info.focused` so the dynamic auth pass can
    /// render the password field, badge, status and Caps Lock chip on top.
    pub(super) fn draw_design_static(
        &mut self,
        info: &SurfaceInfo,
        pm: &mut PixmapMut<'_>,
        (lift, alpha): (f32, f32),
        (time, ampm, date): (&str, Option<&str>, Option<&str>),
        battery: Option<(u8, bool)>,
    ) -> Option<super::LowerLayout> {
        let design = self.look.cfg.design;
        let tokens = design.tokens().expect("preset design");
        let p = self.palette.clone();
        let (w, h) = (pm.width() as f32, pm.height() as f32);
        let unit = L::screen_scale(info.width as f32, info.height as f32) * info.scale;
        let avatar = self.look.cfg.show_avatar && design != LockDesign::Meridian;
        let layout = layout_for(design, w, h, info.scale, unit, self.rtl, avatar, self.look.cfg.field_width()).expect("preset layout");
        let clock_size = tokens.clock * self.look.cfg.clock_scale() * unit;
        let wide = w >= h * SPLIT_ASPECT;
        let clock_x = if wide && matches!(design, LockDesign::Ghostline | LockDesign::ChromeHalo) {
            w - layout.cx
        } else {
            w / 2.0
        };
        let clock_y = if design == LockDesign::ChromeHalo && !wide {
            clock_size * HALO_RATIO / 2.0
        } else if wide && matches!(design, LockDesign::Ghostline | LockDesign::ChromeHalo) {
            h / 2.0 - clock_size / 2.0
        } else {
            L::CLOCK_TOP * unit
        };
        let display = self.fonts.display.clone();
        let font = Font {
            family: &display,
            size: clock_size,
            weight: tokens.clock_weight,
            tabular: true,
            tracking: -0.01,
        };
        let time = if let Some(ampm) = ampm {
            format!("{time} {ampm}")
        } else {
            time.to_string()
        };
        let (_, line_h) = self.text.measure(&time, &font);
        let stacked = design == LockDesign::Ghostline && wide && !self.look.custom_time;
        let clock_y = if stacked {
            clock_y - line_h / 2.0
        } else {
            clock_y
        };
        let clock_height = if stacked { line_h * 2.0 } else { line_h };
        // The radius of the Chrome Halo's ring.
        let halo = clock_size * HALO_RATIO / 2.0;
        let halo_top_y = (design == LockDesign::ChromeHalo && !wide)
            .then_some(clock_y + line_h / 2.0 - (halo + PANEL_PAD * unit / 2.0));
        match design {
            LockDesign::Ghostline => {
                let mut x = GRID * unit;
                while x < w {
                    paint::fill(
                        pm,
                        &paint::rounded_rect(x, 0.0, unit, h, 0.0),
                        &paint::solid(p.on_surface, GRID_ALPHA * alpha),
                    );
                    x += GRID * unit;
                }
                let mut y = GRID * unit;
                while y < h {
                    paint::fill(
                        pm,
                        &paint::rounded_rect(0.0, y, w, unit, 0.0),
                        &paint::solid(p.on_surface, GRID_ALPHA * alpha),
                    );
                    y += GRID * unit;
                }
                let ruler_x = clock_x + clock_size;
                for tick in 0..=24 {
                    let y = clock_y + tick as f32 * clock_height / 24.0;
                    let width = if tick % 6 == 0 {
                        PANEL_PAD
                    } else {
                        PANEL_PAD / 2.0
                    } * unit;
                    paint::fill(
                        pm,
                        &paint::rounded_rect(ruler_x, y, width, unit, 0.0),
                        &paint::solid(p.primary, alpha * 0.5),
                    );
                }
            }
            LockDesign::ChromeHalo => {
                let radius = halo;
                let cy = clock_y + line_h / 2.0;
                let ring = paint::circle(clock_x, cy, radius);
                let rim = paint::linear(
                    (clock_x - radius, cy - radius),
                    (clock_x + radius, cy + radius),
                    paint::skia(p.primary, alpha),
                    paint::skia(p.tertiary, alpha),
                );
                paint::stroke(pm, &ring, &rim, unit);
                paint::stroke(
                    pm,
                    &paint::circle(clock_x, cy, radius + PANEL_PAD * unit / 2.0),
                    &paint::solid(p.secondary, alpha * 0.25),
                    unit,
                );
            }
            LockDesign::Meridian => {
                paint::fill(
                    pm,
                    &paint::rounded_rect(0.0, h * HORIZON, w, unit, 0.0),
                    &paint::solid(p.on_surface, alpha * 0.24),
                );
            }
            _ => {}
        }
        let has_info = !self.look.info_parts().is_empty();
        let top_obstacle_y = if design != LockDesign::Meridian {
            if stacked && let Some((hours, minutes)) = time.split_once(':') {
                self.draw_clock_text(pm, hours, &font, clock_x, clock_y + lift, p.on_surface, alpha, false);
                self.draw_clock_text(pm, minutes, &font, clock_x, clock_y + line_h + lift, p.primary, alpha, true);
            } else {
                self.draw_clock_text(pm, &time, &font, clock_x, clock_y + lift, p.on_surface, alpha, false);
            }
            self.draw_date(
                pm,
                date,
                clock_x,
                clock_y + clock_height + DATE_SIZE * unit + lift,
                alpha,
                unit,
            );
            let info_y = clock_y + clock_height + DATE_SIZE * unit * (1.0 + DATE_LINE) + lift;
            // The Chrome Halo's ring is narrower down here.
            let room = if design == LockDesign::ChromeHalo {
                let (inside, below) = (halo - INFO_PAD * unit, info_y + INFO_PAD * unit - clock_y - line_h / 2.0);
                2.0 * (inside * inside - below * below).max(0.0).sqrt()
            } else {
                f32::INFINITY
            };
            self.draw_info(
                pm,
                clock_x,
                info_y,
                alpha,
                unit,
                room,
            );
            if info.focused {
                let pw = layout.card_width;
                let top = layout.top - PANEL_PAD * unit + lift * 0.6;
                let ph = (PANEL_HEIGHT - if avatar { 0.0 } else { tokens.avatar }) * unit;
                let rect = paint::rounded_rect(
                    layout.cx - pw / 2.0,
                    top,
                    pw,
                    ph,
                    tokens.card_radius * unit,
                );
                paint::fill(pm, &rect, &paint::solid(p.surface_container, alpha * 0.96));
                paint::stroke(pm, &rect, &paint::solid(p.on_surface, alpha * 0.18), unit);
                if design == LockDesign::ChromeHalo {
                    let pad = PANEL_PAD * unit / 4.0;
                    paint::stroke(
                        pm,
                        &paint::rounded_rect(
                            layout.cx - pw / 2.0 - pad,
                            top - pad,
                            pw + pad * 2.0,
                            ph + pad * 2.0,
                            tokens.card_radius * unit + pad,
                        ),
                        &paint::solid(p.primary, alpha * 0.25),
                        unit,
                    );
                }
            }
            if wide && matches!(design, LockDesign::Ghostline | LockDesign::ChromeHalo) {
                PANEL_PAD * unit
            } else {
                let text_bottom = if has_info {
                    info_y + super::INFO_TEXT * unit * 1.6
                } else if date.is_some() {
                    info_y
                } else {
                    clock_y + clock_height + lift
                };
                if design == LockDesign::ChromeHalo {
                    text_bottom.max(clock_y + line_h / 2.0 + halo + PANEL_PAD * unit / 2.0)
                } else {
                    text_bottom
                }
            }
        } else {
            let vast = Font {
                size: clock_size * HALO_RATIO,
                ..font
            };
            self.draw_clock_text(pm, &time, &vast, w / 2.0, h * HORIZON, p.on_surface, alpha * 0.075, false);
            self.draw_date(pm, date, w / 2.0, PANEL_PAD * unit, alpha, unit);
            let info_y = (PANEL_PAD + DATE_SIZE * DATE_LINE) * unit;
            self.draw_info(
                pm,
                w / 2.0,
                info_y,
                alpha,
                unit,
                f32::INFINITY,
            );
            if has_info {
                info_y + super::INFO_TEXT * unit * 1.6
            } else if date.is_some() {
                info_y
            } else {
                PANEL_PAD * unit
            }
        };
        if info.focused {
            let lower = self.lower_layout(w, h, layout.cx, lift, info.scale, unit, top_obstacle_y, halo_top_y);
            self.draw_lower_static(pm, &lower, alpha, battery);
            Some(lower)
        } else {
            None
        }
    }

    pub(super) fn draw_design(
        &mut self,
        info: &SurfaceInfo,
        pm: &mut PixmapMut<'_>,
        now: Instant,
        (lift, alpha, presence): (f32, f32, f32),
        clock_text: (&str, Option<&str>, Option<&str>),
        battery: Option<(u8, bool)>,
    ) {
        if let Some(lower) = self.draw_design_static(info, pm, (lift, alpha), clock_text, battery) {
            self.draw_lower_dynamic(pm, now, &lower, alpha, None);
            self.draw_floating_pill(pm, lower.pill, info.scale, alpha);
        }
        if self.demo {
            paint::fade(pm, presence);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_the_avatar_closes_its_space_above_the_password() {
        for design in [
            LockDesign::MidnightCard,
            LockDesign::Ghostline,
            LockDesign::ChromeHalo,
        ] {
            let shown = layout(design, 1920.0, 1080.0, 1.0, false, true).unwrap();
            let hidden = layout(design, 1920.0, 1080.0, 1.0, false, false).unwrap();
            assert!(hidden.field_y < shown.field_y);
            assert_eq!(shown.cx, hidden.cx);
            assert_eq!(shown.field_width, hidden.field_width);
        }
    }

    #[test]
    fn credentials_fit_landscape_portrait_and_rtl() {
        for design in LockDesign::ALL {
            for (w, h) in [(1920.0, 1080.0), (800.0, 1280.0), (640.0, 480.0)] {
                let unit = L::screen_scale(w, h);
                if let Some(left) = layout(design, w, h, unit, false, true) {
                    let right = layout(design, w, h, unit, true, true).unwrap();
                    assert!((left.cx + right.cx - w).abs() < 0.01);
                    assert!(left.cx - left.field_width / 2.0 >= 0.0);
                    assert!(left.cx + left.field_width / 2.0 <= w);
                    assert!(left.top >= 0.0 && left.field_y >= 0.0);
                    if design == LockDesign::Meridian && w >= h * SPLIT_ASPECT {
                        assert!((left.name_x - left.cx).abs() > left.field_width);
                    } else {
                        assert!(left.field_y > left.top);
                    }
                    assert!(left.field_y + design.tokens().unwrap().field_height * unit < h);
                }
            }
        }
    }

    #[test]
    fn card_always_contains_scaled_password_field_across_card_presets() {
        for design in [
            LockDesign::MidnightCard,
            LockDesign::Ghostline,
            LockDesign::ChromeHalo,
        ] {
            for (w, h) in [(1920.0, 1080.0), (1280.0, 720.0), (640.0, 480.0)] {
                let unit = L::screen_scale(w, h);
                for field_w in [
                    mandara_config::desktop::defaults::LOCK_FIELD_W_RANGE.0,
                    mandara_config::desktop::defaults::LOCK_FIELD_W_PX,
                    520.0,
                    mandara_config::desktop::defaults::LOCK_FIELD_W_RANGE.1,
                ] {
                    let (card_w, eff_field_w) = card_and_field_width(design, w, 1.0, unit, field_w).unwrap();
                    assert!(
                        eff_field_w + PANEL_PAD * 2.0 * unit <= card_w + 0.01,
                        "{design:?} at {w}x{h} field_w={field_w}: field {eff_field_w} + padding exceeds card {card_w}"
                    );
                    assert!(card_w <= w - PANEL_PAD * unit + 0.01);
                }
            }
        }
    }
}
