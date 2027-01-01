//! The plate behind an icon (`style.badge_shape`): at the head of panels,
//! in list rows and tiles, on the on-screen display and on notifications.
//!
//! *Classic* is drawn by each place's own code. The other shapes are an
//! opaque tonal plate ([`super::tonal`]) with the icon in its content tone,
//! painted by [`super::shapes`]. *Mixed* gives every icon a shape and a tone
//! of its own, chosen by what the icon is for ([`pick`]), so each keeps them
//! from frame to frame and from day to day.

use std::cell::RefCell;

use gpui::{Div, ParentElement as _, Styled as _, canvas, div, px};
use mandara_config::components::BadgeShape;
use mandara_theme::{Color, MandaraPalette};

use super::shapes::{self, Shape};

/// Icon size as a share of the plate.
pub const GLYPH_SHARE: f32 = 0.52;
/// Side of the plate behind a list row's icon.
pub const ROW_PX: f32 = 30.0;

/// The shapes *Mixed* picks from.
const MIXED: [Shape; 7] = [Shape::Cookie, Shape::Circle, Shape::Flower, Shape::Squircle, Shape::Sunny, Shape::Pill, Shape::Arch];

/// What an icon is for, from its name: the part before the first dash, so
/// the steps of one icon (signal strength, volume) share a plate.
fn stem(key: &str) -> &str {
    key.split('-').next().unwrap_or(key)
}

/// `(shape, tone)` of *Mixed* for `key`, the tone counting primary,
/// secondary and tertiary.
pub fn pick(key: &str) -> (Shape, usize) {
    // FNV-1a, spread once more: neighbouring names fall far apart.
    let mut h = stem(key).bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    h = (h ^ (h >> 31)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h ^= h >> 29;
    (MIXED[(h % MIXED.len() as u64) as usize], ((h >> 32) % 3) as usize)
}

/// The shape `design` draws for `key`; `None` for *Classic*.
pub fn shape(design: BadgeShape, key: &str) -> Option<Shape> {
    Some(match design {
        BadgeShape::Classic => return None,
        BadgeShape::Circle => Shape::Circle,
        BadgeShape::Squircle => Shape::Squircle,
        BadgeShape::Cookie => Shape::Cookie,
        BadgeShape::Flower => Shape::Flower,
        BadgeShape::Sunny => Shape::Sunny,
        BadgeShape::Arch => Shape::Arch,
        BadgeShape::Pill => Shape::Pill,
        BadgeShape::Mixed => pick(key).0,
    })
}

/// A plate and its icon.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Ink {
    pub plate: Color,
    pub glyph: Color,
}

/// [`super::tonal::container`], the few results seen so far kept.
pub fn container(accent: Color, is_dark: bool) -> (Color, Color) {
    thread_local! {
        static CACHE: RefCell<Vec<((Color, bool), (Color, Color))>> = const { RefCell::new(Vec::new()) };
    }
    let key = (accent, is_dark);
    CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if let Some((_, ink)) = cache.iter().find(|(k, _)| *k == key) {
            return *ink;
        }
        let ink = super::tonal::container(accent, is_dark);
        if cache.len() >= 16 {
            cache.remove(0);
        }
        cache.push((key, ink));
        ink
    })
}

/// The tones of the plate for `key`, whose accent is `accent`. *Mixed*
/// trades the theme's own accents for the key's tone; any other accent
/// means something (an alert, a full battery) and stays.
pub fn ink(design: BadgeShape, key: &str, accent: Color, palette: &MandaraPalette) -> Ink {
    let accents = [palette.primary, palette.secondary, palette.tertiary];
    let own = design == BadgeShape::Mixed && (accents.contains(&accent) || accents.iter().any(|a| crate::plugins::panel_fx::readable(*a, palette) == accent));
    let (plate, glyph) = container(if own { accents[pick(key).1] } else { accent }, palette.is_dark);
    Ink { plate, glyph }
}

/// `shape` in `plate`, `side` wide, behind `glyph` in the middle.
pub fn plate(shape: Shape, side: f32, plate: Color, glyph: impl gpui::IntoElement) -> Div {
    div()
        .relative()
        .size(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(canvas(|_, _, _| {}, move |b, _, window, cx| shapes::paint(window, b, shape, plate, cx)).absolute().top_0().left_0().size_full())
        .child(glyph)
}

/// The badge of `icon`, `side` wide, in `design`; `None` for *Classic*.
/// `key` says what it is for ([`pick`]): a stable name, never a position.
pub fn badge(design: BadgeShape, key: &str, icon: &'static str, accent: Color, side: f32, palette: &MandaraPalette) -> Option<Div> {
    let shape = shape(design, key)?;
    let ink = ink(design, key, accent, palette);
    Some(plate(shape, side, ink.plate, crate::icons::icon(icon, side * GLYPH_SHARE, ink.glyph)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_badges_are_stable_and_varied() {
        let icons = ["wifi-4", "bluetooth", "volume-high", "bell", "battery", "sun", "moon", "calendar", "music", "disk", "clock", "shield", "lock", "monitor", "keyboard", "folder"];
        let picks: Vec<_> = icons.iter().map(|i| pick(i)).collect();
        assert_eq!(picks, icons.iter().map(|i| pick(i)).collect::<Vec<_>>());
        let shapes: std::collections::HashSet<_> = picks.iter().map(|p| p.0).collect();
        let tones: std::collections::HashSet<_> = picks.iter().map(|p| p.1).collect();
        assert!(shapes.len() >= 4 && tones.len() == 3, "{picks:?}");
        // A weaker signal is the same badge.
        assert_eq!(pick("wifi-4"), pick("wifi-0"));
    }

    #[test]
    fn badges_stay_readable_and_keep_what_a_colour_says() {
        for def in mandara_theme::catalog::all() {
            for dark in [true, false] {
                let p = def.palette(dark);
                for accent in [p.primary, p.secondary, p.tertiary, p.urgent_coral, p.success_emerald, p.warning_amber] {
                    for design in BadgeShape::ALL {
                        let i = ink(design, "bell", accent, &p);
                        // Icons need 3:1; these have what text needs.
                        assert!(i.glyph.contrast_ratio(i.plate) >= 4.5, "{} {dark} {design:?}", p.name);
                        assert!(i.plate.alpha() >= 1.0, "shapes of several discs need an opaque colour");
                    }
                }
                assert_eq!(ink(BadgeShape::Mixed, "bell", p.urgent_coral, &p), ink(BadgeShape::Circle, "bell", p.urgent_coral, &p));
            }
        }
        for design in BadgeShape::ALL {
            assert_eq!(shape(design, "bell").is_none(), design == BadgeShape::Classic);
        }
    }
}
