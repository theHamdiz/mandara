//! How one bar item is drawn when its `[bar_overrides.<id>]` says so.

use gpui::{AnyElement, IntoElement, SharedString, Styled, px};
use mandara_config::ShellConfig;
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};

const OUTLINE_ALPHA: f32 = 0.5;
const DEFAULT_RADIUS: f32 = 12.0;

/// An override with its colours resolved against the palette.
#[derive(Clone)]
pub struct OwnLook {
    fill: Option<Color>,
    capsule_opacity: Option<f32>,
    outline: Option<bool>,
    outline_color: Option<Color>,
    outline_width: Option<f32>,
    radius: Option<f32>,
    plain_outline: Color,
    pub font: Option<SharedString>,
    pub text: Option<Color>,
    pub text_scale: f32,
    pub weight: Option<u16>,
    pub opacity: f32,
    pub nudge: f32,
}

/// A palette role by name, or a `#rrggbb` colour.
pub fn colour(value: &str, p: &MandaraPalette) -> Option<Color> {
    Some(match value {
        "primary" => p.primary,
        "secondary" => p.secondary,
        "tertiary" => p.tertiary,
        "text" => p.on_surface,
        "surface" => p.surface_container_high,
        "urgent" => p.urgent_coral,
        "success" => p.success_emerald,
        "warning" => p.warning_amber,
        hex => Color::from_hex(hex).ok()?,
    })
}

/// Every override on `bar`, by item id.
pub fn all(
    cfg: &ShellConfig,
    bar: &mandara_config::BarConfig,
    p: &MandaraPalette,
) -> Vec<(String, OwnLook)> {
    cfg.bar_overrides
        .iter()
        .map(|(id, o)| {
            let preset = o.fill.map(|fill| {
                let mut bar = bar.clone();
                bar.capsule_fill = fill;
                super::capsule_colors(&bar, p).0
            });
            let look = OwnLook {
                fill: colour(&o.color, p).or(preset),
                capsule_opacity: o.capsule_opacity.map(|a| a.clamp(0.0, 1.0)),
                outline: o.outline,
                outline_color: colour(&o.outline_color, p),
                outline_width: o.outline_width.map(|w| w.clamp(0.5, 6.0)),
                radius: o.radius.map(|r| r.clamp(0.0, 40.0)),
                plain_outline: p.outline.with_alpha(OUTLINE_ALPHA),
                font: (!o.font.is_empty()).then(|| o.font.clone().into()),
                text: colour(&o.text_color, p),
                text_scale: o.text_scale.clamp(0.6, 1.8),
                weight: o.weight.map(|w| w.clamp(100, 900)),
                opacity: o.opacity.clamp(0.2, 1.0),
                nudge: o.nudge.clamp(-8.0, 8.0),
            };
            (id.clone(), look)
        })
        .collect()
}

/// The item's capsule, starting from the bar's fill and outline.
pub(super) fn tile(
    placed: &crate::bar::items::Placed,
    fill: Color,
    under: Color,
    edge: Option<Color>,
    own: &OwnLook,
) -> AnyElement {
    let mut color = own.fill.unwrap_or(fill);
    if let Some(alpha) = own.capsule_opacity {
        color = color.with_alpha(alpha);
    }
    color = color.with_alpha(color.alpha() * own.opacity);
    let custom = own.outline_color.is_some() || own.outline_width.is_some();
    let drawn = own.outline_color.or(edge).unwrap_or(own.plain_outline);
    let edge = match own.outline {
        Some(false) => None,
        Some(true) => Some(drawn),
        None if custom => Some(drawn),
        None => edge,
    };
    // Without its own corners or width the capsule keeps the bar's shape.
    if own.radius.is_none() && own.outline_width.is_none() {
        return super::item_tile(placed, color, under, edge);
    }
    let mut tile = super::place(placed.bounds)
        .rounded(px(own.radius.unwrap_or(DEFAULT_RADIUS)))
        .bg(color.hsla());
    if let Some(edge) = edge {
        let width = px(own.outline_width.unwrap_or(1.0));
        let widths = &mut tile.style().border_widths;
        widths.top = Some(width.into());
        widths.bottom = Some(width.into());
        widths.left = Some(width.into());
        widths.right = Some(width.into());
        tile = tile.border_color(edge.hsla());
    }
    tile.into_any_element()
}
