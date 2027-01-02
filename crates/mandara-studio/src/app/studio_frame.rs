//! Window chrome and navigation geometry for independent Studio Looks.

mod glass;
mod titlebar;
use glass::{Fills, Glass};
use titlebar::header_fill;
pub(super) use titlebar::{capabilities, title_surface, titlebar};

use gpui::{AnyElement, Div, IntoElement as _, ParentElement, Styled, canvas, div, prelude::FluentBuilder as _, px};
use mandara_config::{
    ShellConfig,
    studio::{FrameDesign, StudioFrame},
};
use mandara_core::ToGpui as _;
use mandara_ui::glass::legible_on;
use mandara_theme::MandaraPalette;
use mandara_ui::{
    bidi::Bidi as _,
    components::{
        CardStyle, SurfaceCorners, cut,
        surfaces::{CardSurface as _, Fill, Surface as _, corners, shaped},
    },
    style::ClipRounded as _,
};

use crate::tokens::*;

/// The chassis's corner reach and title accent use the existing card geometry.
const CHASSIS_RADIUS_SCALE: f32 = 6.0;
/// The ground that shows round Material's sheet.
const SHEET_EDGE_PX: f32 = 8.0;

/// The width Material's sheet leaves beside itself, in a window without a
/// frame of its own.
pub(super) fn sheet_edge() -> f32 {
    mandara_ui::m3::or(0.0, SHEET_EDGE_PX)
}

/// A paper window alternates generous and tight corners.
const PAPER_SMALL_CORNER: f32 = 6.0;

pub(super) fn frame(config: &ShellConfig) -> Option<StudioFrame> {
    config.studio.as_deref().map(|s| s.frame.bounded())
}

pub(super) fn sidebar_width(frame: Option<&StudioFrame>, rail: bool) -> f32 {
    if rail {
        RAIL_W_PX
    } else {
        frame.map_or(NAV_W_PX, |f| f.sidebar_width)
    }
}

/// The sidebar; `titled` when the window has a title bar of its own.
pub(super) fn sidebar(mut el: Div, frame: Option<&StudioFrame>, titled: bool, p: &MandaraPalette) -> Div {
    let Some(f) = frame else {
        return el.bg(p.surface_container_low.hsla());
    };
    el = el
        .m(px(f.sidebar_inset))
        .with_corners(nav_corners(f, titled))
        .bg(sidebar_fill(f, p));
    match f.design {
        FrameDesign::Chassis => el
            .border_b(px(f.border))
            .border_color(p.primary.with_alpha(ALPHA_35).hsla()),
        FrameDesign::Console => el
            .border(px(f.border))
            .border_color(p.primary.with_alpha(ALPHA_35).hsla()),
        FrameDesign::Comic => el.border(px(f.border)).border_color(p.on_surface.hsla()),
        FrameDesign::Terminal => {
            let el = if mandara_ui::bidi::rtl() {
                el.border_l(px(f.border))
            } else {
                el.border_r(px(f.border))
            };
            el.border_color(p.outline.hsla())
        }
        FrameDesign::Editorial => el.border_b(px(f.border)).border_color(p.outline.hsla()),
        _ => el,
    }
}

/// The sidebar's fill at its own opacity: the window's fill leaves its
/// place free ([`Glass`]), so neither shows through the other.
fn sidebar_fill(f: &StudioFrame, p: &MandaraPalette) -> gpui::Hsla {
    let tone = match f.design {
        FrameDesign::Glass => p.surface_base.hsla().blend(
            p.surface_container_high
                .with_alpha(FrameDesign::GLASS_SIDEBAR)
                .hsla(),
        ),
        FrameDesign::Editorial => p.surface_base.hsla(),
        _ => p.surface_container_low.hsla(),
    };
    gpui::Hsla {
        // (On glass the tone itself lets it through.)
        a: f.sidebar_opacity * tone.a,
        ..tone
    }
}

/// The sidebar's corners as [`sidebar`] draws them: its own when it floats,
/// the window's when it stands in the window's corners.
fn nav_corners(f: &StudioFrame, titled: bool) -> gpui::Corners<gpui::Pixels> {
    let rtl = mandara_ui::bidi::rtl();
    match f.design {
        FrameDesign::Chassis | FrameDesign::Console => sidebar_corners(f, rtl),
        _ if f.inset + f.sidebar_inset <= 0.0 => {
            let window = px((f.radius - f.border).max(0.0));
            let top = if titled && !title_beside_nav(f) { px(0.0) } else { window };
            flush_corners(top, window, rtl)
        }
        _ => gpui::Corners::all(px(f.nav_radius)),
    }
}

/// The corners of a sidebar along the window's start side.
fn flush_corners(top: gpui::Pixels, bottom: gpui::Pixels, rtl: bool) -> gpui::Corners<gpui::Pixels> {
    let mut corners = gpui::Corners::all(px(0.0));
    if rtl {
        (corners.top_right, corners.bottom_right) = (top, bottom);
    } else {
        (corners.top_left, corners.bottom_left) = (top, bottom);
    }
    corners
}

/// Mandara's own window: the sidebar runs its full height and the title bar
/// belongs to the pages beside it.
fn title_beside_nav(f: &StudioFrame) -> bool {
    f.design == FrameDesign::Classic
}

fn alternating_corners(large: f32, small: f32, rtl: bool) -> gpui::Corners<gpui::Pixels> {
    let (start, end) = if rtl {
        (px(small), px(large))
    } else {
        (px(large), px(small))
    };
    gpui::Corners {
        top_left: start,
        top_right: end,
        bottom_left: end,
        bottom_right: start,
    }
}

fn sidebar_corners(frame: &StudioFrame, rtl: bool) -> gpui::Corners<gpui::Pixels> {
    let reach =
        (frame.radius * CHASSIS_RADIUS_SCALE).min(mandara_config::studio::ranges::RADIUS.max);
    if frame.design == FrameDesign::Console {
        return alternating_corners(reach, frame.nav_radius, rtl);
    }
    let mut corners = gpui::Corners::all(px(frame.nav_radius));
    if rtl {
        corners.bottom_left = px(reach);
    } else {
        corners.bottom_right = px(reach);
    }
    corners
}

/// The default keeps the original window; selected Looks own the entire frame.
pub(super) fn window(
    frame: Option<&StudioFrame>,
    nav: AnyElement,
    content: AnyElement,
    title: Option<AnyElement>,
    p: &MandaraPalette,
    blur: &mandara_core::BlurRegistry,
    behind: Option<&mandara_ui::glass::Behind>,
) -> Div {
    window_with(frame, nav, content, title, p, Err(blur), behind)
}

pub(super) fn preview(
    frame: &StudioFrame,
    nav: AnyElement,
    content: AnyElement,
    title: AnyElement,
    p: &MandaraPalette,
    ink: mandara_config::desktop::InkStyle,
) -> Div {
    window_with(Some(frame), nav, content, Some(title), p, Ok(ink), None)
}

fn window_with(
    frame: Option<&StudioFrame>,
    nav: AnyElement,
    content: AnyElement,
    title: Option<AnyElement>,
    p: &MandaraPalette,
    // A preview's own ink, or where the real window's glass is registered.
    ink: Result<mandara_config::desktop::InkStyle, &mandara_core::BlurRegistry>,
    // The wallpaper, of which a window of liquid glass is made.
    behind: Option<&mandara_ui::glass::Behind>,
) -> Div {
    let Some(f) = frame else {
        // Material: the pages are a sheet with round corners, on the ground
        // the navigation stands on.
        if mandara_ui::m3::on() {
            let sheet = div()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .row()
                .flex_col()
                .rounded(mandara_ui::m3::corner(mandara_ui::m3::CORNER_XL))
                .clip_rounded()
                .bg(p.surface_base.hsla())
                .pt(px(SPACE_16_PX))
                .child(content);
            let titled = title.is_some();
            let column = div().flex_1().min_w(px(0.0)).h_full().row().flex_col().pad_end(px(SHEET_EDGE_PX)).pb(px(SHEET_EDGE_PX)).when(!titled, |el| el.pt(px(SHEET_EDGE_PX)));
            return div().size_full().relative().row().bg(p.surface_container_low.hsla()).child(nav).child(column.children(title).child(sheet));
        }
        return div()
            .size_full()
            .relative()
            .row()
            .map(|el| match behind {
                Some(behind) => el.child(behind.body(0.0)),
                None => el.bg(p.surface_base.hsla()),
            })
            .child(nav)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .row()
                    .flex_col()
                    .children(title)
                    .child(content),
            );
    };
    let family = match f.design {
        FrameDesign::Chassis => SurfaceCorners::Cut,
        FrameDesign::Console => SurfaceCorners::Asymmetric,
        _ => SurfaceCorners::Rounded,
    };
    let radius = if f.design == FrameDesign::Chassis {
        (f.radius * CHASSIS_RADIUS_SCALE).min(mandara_config::studio::ranges::RADIUS.max)
    } else {
        f.radius
    };
    let fill = if f.design == FrameDesign::Glass {
        Fill(
            p.surface_base.with_alpha(f.opacity),
            Some(p.surface_container_low.fade(f.opacity)),
        )
    } else {
        Fill(p.surface_base.with_alpha(f.opacity), None)
    };
    let corner = shaped(family, radius);
    // (A cut window keeps its fill: glass has round corners.)
    let behind = behind.filter(|_| corner.is_none());
    let fill = if behind.is_some() { Fill(p.surface_base.with_alpha(0.0), None) } else { fill };
    let header = title.as_ref().and_then(|_| header_fill(f, p));
    let glass = Glass::new(
        f,
        Fills { window: fill, header },
        title.is_some(),
        match (corner, f.design) {
            (None, FrameDesign::Editorial) => {
                alternating_corners(f.radius, PAPER_SMALL_CORNER, mandara_ui::bidi::rtl())
            }
            _ => corners(family, radius, mandara_ui::bidi::rtl()),
        },
        corner,
        ink.err().filter(|_| behind.is_none()),
        if ink.is_ok() { 0.0 } else { f.sidebar_inset },
    );
    let fill_under = if behind.is_some() { p.surface_base } else { fill.0 };
    // The glass draws the fill around a see-through sidebar or a header itself.
    let fill = if glass.draws_fill() {
        Fill(p.surface_base.with_alpha(0.0), None)
    } else {
        fill
    };
    let surface = div()
        .size_full()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0))
        .row()
        .flex_col()
        .children(behind.map(|behind| behind.body((radius - f.border).max(0.0))))
        .children(glass.layer());
    let rim = if f.design == FrameDesign::Glass {
        mandara_core::material::glass_rim_width(
            p.specular_rim_light,
            p.specular_rim_shadow,
            f.border,
        )
    } else {
        Vec::new()
    };
    let mut surface = if let Ok(ink) = ink {
        let mut surface = surface.clipped_card_geometry_as(family, radius, fill, rim, p);
        if let Some(texture) = mandara_ui::plugins::panel_fx::ink_texture_as(ink.texture, p) {
            surface = surface.relative().child(texture);
        }
        if ink.shadow > 0.0 {
            surface = surface.shadow(mandara_ui::plugins::panel_fx::ink_shadow(
                p, ink.shadow, 1.0,
            ));
        }
        surface
    } else {
        surface.clipped_card_surface_as(family, CardStyle::Tonal, radius, fill, rim, p)
    };
    let outline = match f.design {
        FrameDesign::Comic => p.on_surface,
        FrameDesign::Chassis | FrameDesign::Console => p.primary.with_alpha(ALPHA_35),
        _ => p.outline.with_alpha(ALPHA_35),
    };
    if let Some(corner) = corner {
        let ink = cut::Ink::solid(None, Some((outline, f.border)));
        // The outline follows the chassis silhouette, outside its child mask.
        surface = surface.p(px(f.border)).child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    window.with_outer_content_mask(|window| {
                        cut::paint_shape(window, bounds, corner, ink)
                    });
                },
            )
            .absolute()
            .inset_0(),
        );
    } else {
        surface = surface.border(px(f.border)).border_color(outline.hsla());
    }
    if f.design == FrameDesign::Editorial {
        surface = surface
            .with_corners(alternating_corners(
                f.radius,
                PAPER_SMALL_CORNER,
                mandara_ui::bidi::rtl(),
            ))
            .clip_rounded();
    }
    // Each part's text is kept readable at that part's own opacity.
    let pages = fill_under.hsla();
    let nav = legible_on(behind, sidebar_fill(f, p), nav);
    let content = legible_on(behind, pages, content);
    let title = title.map(|title| glass.watch_title(legible_on(behind, header.map_or(pages, |c| c.hsla()), title)));
    let (title, content) = if title_beside_nav(f) {
        let column = div().flex_1().min_w(px(0.0)).h_full().row().flex_col();
        (None, column.children(title).child(content).into_any_element())
    } else {
        (title, content)
    };
    // The inset is room inside the window, around the sidebar and the pages:
    // the title bar runs from edge to edge. Under a header it is kept there
    // too; a plain title is its own room.
    let body = glass
        .watch(div().flex_1().min_h(px(0.0)).row(), usize::from(nav_at_end(f)))
        .px(px(f.inset))
        .pb(px(f.inset))
        .when(title.is_none() || header.is_some(), |el| el.pt(px(f.inset)));
    let body = if nav_at_end(f) {
        body.child(content).child(nav)
    } else {
        body.child(nav).child(content)
    };
    // The frame fills the native window; transparent outer padding becomes a
    // second rectangle under compositor effects.
    surface.children(title).child(body)
}

fn nav_at_end(frame: &StudioFrame) -> bool {
    frame.design == FrameDesign::Console
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::studio::StudioLook;

    #[test]
    fn every_studio_look_clips_dialogs_to_the_window_frame() {
        use gpui::IntoElement as _;

        let palette = mandara_theme::engine::default_palette(true);
        for look in StudioLook::ALL {
            let frame = look.appearance().frame;
            let mut surface = window(
                Some(&frame),
                div().into_any_element(),
                div().into_any_element(),
                None,
                &palette,
                &mandara_core::BlurRegistry::new(),
                None,
            );
            let overflow = &surface.style().overflow;
            assert_eq!(
                (overflow.x, overflow.y),
                (Some(gpui::Overflow::Clip), Some(gpui::Overflow::Clip)),
                "{look:?}: dialogs must share the painted frame's clip, without an outer wrapper"
            );
        }
    }

    #[test]
    fn asymmetric_frames_and_navigation_mirror_without_changing_their_size() {
        for look in [StudioLook::Arcade, StudioLook::Telemetry] {
            let frame = look.appearance().frame;
            let ltr = sidebar_corners(&frame, false);
            let rtl = sidebar_corners(&frame, true);
            assert_eq!(ltr.top_left, rtl.top_right);
            assert_eq!(ltr.top_right, rtl.top_left);
            assert_eq!(ltr.bottom_left, rtl.bottom_right);
            assert_eq!(ltr.bottom_right, rtl.bottom_left);
        }
        let radius = StudioLook::Paper.appearance().frame.radius;
        let ltr = alternating_corners(radius, PAPER_SMALL_CORNER, false);
        let rtl = alternating_corners(radius, PAPER_SMALL_CORNER, true);
        assert_eq!(ltr.top_left, rtl.top_right);
        assert_eq!(ltr.bottom_right, rtl.bottom_left);
        assert_ne!(ltr.top_left, ltr.top_right);
    }

    #[test]
    fn frame_geometry_is_independent_of_desktop_looks_and_uses_the_rail() {
        let config = ShellConfig {
            studio: Some(Box::new(StudioLook::Telemetry.appearance())),
            ..Default::default()
        };
        let selected = frame(&config).unwrap();
        assert_eq!(sidebar_width(Some(&selected), true), RAIL_W_PX);
        assert_eq!(
            sidebar_width(Some(&selected), false),
            selected.sidebar_width
        );
        for look in mandara_config::looks::LOOKS {
            assert_eq!(
                frame(&look.apply(&config, Default::default())),
                Some(selected.clone())
            );
        }
        assert!(frame(&ShellConfig::default()).is_none());
        assert_eq!(flush_corners(px(1.0), px(2.0), false).bottom_left, flush_corners(px(1.0), px(2.0), true).bottom_right);
        assert!(nav_at_end(&StudioLook::Telemetry.appearance().frame));
        assert!(!nav_at_end(&StudioLook::Arcade.appearance().frame));
        assert_ne!(
            StudioLook::Telemetry.appearance().frame.design,
            StudioLook::Arcade.appearance().frame.design
        );
    }
}
