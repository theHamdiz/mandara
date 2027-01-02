//! Window controls and the shared header surface for Studio and its previews.

use crate::tokens::*;
use gpui::{
    AnyElement, ClickEvent, Div, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, WindowControls, div,
    prelude::FluentBuilder as _, px,
};
use mandara_config::studio::{FrameDesign, StudioFrame};
use mandara_compositor::OwnWindow;
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tk};
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::{bidi::Bidi as _, icons::icon};

/// Traffic lights have an eight-pixel gap and non-overlapping hit targets.
const LIGHT_DIAMETER: f32 = 12.0;
const LIGHT_GLYPH: f32 = 8.0;
const LIGHT_TARGET_WIDTH: f32 = 20.0;
const LIGHTS_GROUP: &str = "studio-window-lights";
const WINDOW_BUTTONS: f32 = 3.0;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Control {
    Close,
    Minimize,
    Maximize,
}

impl Control {
    fn supported(self, capabilities: WindowControls) -> bool {
        match self {
            Self::Close => true,
            Self::Minimize => capabilities.minimize,
            Self::Maximize => capabilities.maximize,
        }
    }
    fn apply(self, window: &mut Window) {
        match self {
            Self::Close => window.remove_window(),
            Self::Minimize if asked(OwnWindow::Minimize) => {}
            Self::Maximize if asked(OwnWindow::ToggleMaximized) => {}
            Self::Minimize => window.minimize_window(),
            Self::Maximize => window.zoom_window(),
        }
    }
}

/// Has `what` done to Studio's window where that takes the compositor's IPC.
fn asked(what: OwnWindow) -> bool {
    what.request(mandara_core::STUDIO_APP_ID)
}

/// What the compositor does to this window when it is asked, in the way it
/// takes to ask it.
pub(in crate::app) fn capabilities(window: &Window) -> WindowControls {
    let mut all = window.window_controls();
    let over_ipc = OwnWindow::over_ipc();
    all.minimize |= over_ipc;
    all.maximize |= over_ipc;
    all
}

/// The controls left to right on screen. Close always sits at the
/// window's outer edge: the group mirrors with the language, so in a
/// right-to-left language the controls at the end of the title bar read
/// close, maximize, minimize from the left edge.
fn control_order(at_start: bool, rtl: bool) -> [Control; 3] {
    let reading = if at_start { [Control::Close, Control::Minimize, Control::Maximize] } else { [Control::Minimize, Control::Maximize, Control::Close] };
    if rtl {
        let [a, b, c] = reading;
        [c, b, a]
    } else {
        reading
    }
}

fn target_width(lights: bool) -> f32 {
    if lights {
        LIGHT_TARGET_WIDTH
    } else {
        DIM_30_PX
    }
}

fn header_border(frame: &StudioFrame) -> f32 {
    match frame.design {
        FrameDesign::Header
        | FrameDesign::Chassis
        | FrameDesign::Console
        | FrameDesign::Comic
        | FrameDesign::Terminal => frame.border,
        FrameDesign::Classic | FrameDesign::Glass | FrameDesign::Editorial => 0.0,
    }
}

fn control_height(frame: &StudioFrame) -> f32 {
    DIM_30_PX.min(frame.title_height - header_border(frame))
}

pub(in crate::app) fn titlebar(
    frame: Option<&StudioFrame>,
    p: &MandaraPalette,
    font: SharedString,
    capabilities: WindowControls,
    maximized: bool,
) -> AnyElement {
    let f = frame.cloned().unwrap_or_default();
    let independent = frame.is_some();
    let lights = f.design == FrameDesign::Glass;
    let button = |id: &'static str,
                  glyph: &'static str,
                  label: &'static str,
                  color: Color,
                  danger: bool,
                  control: Control| {
        let enabled = control.supported(capabilities);
        let reason = tk("Not supported by this compositor");
        div()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(SharedString::new_static(t(label)))
            .w(px(target_width(lights)))
            .h(px(control_height(&f)))
            .rounded(px(if lights || !independent {
                RADIUS_15_PX
            } else {
                f.nav_radius
            }))
            .row()
            .items_center()
            .justify_center()
            .when(enabled, |el| el.cursor_pointer().focusable().tab_index(0))
            .when(!enabled, |el| {
                el.opacity(ALPHA_40)
                    .aria_description(SharedString::new_static(t(reason)))
            })
            .tooltip(crate::app::compositor_page::tip(
                SharedString::new_static(t(if enabled { label } else { reason })),
                p,
            ))
            .focus(|s| s.bg(p.primary_container.hsla()))
            .when(!lights && enabled, |el| {
                el.hover(move |s| {
                    s.bg(if danger {
                        p.urgent_coral.with_alpha(ALPHA_25)
                    } else {
                        p.on_surface.with_alpha(ALPHA_8)
                    }
                    .hsla())
                })
            })
            .child(if lights {
                div()
                    .size(px(LIGHT_DIAMETER))
                    .rounded_full()
                    .bg(color.hsla())
                    .row()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(LIGHT_GLYPH))
                            .opacity(0.0)
                            .group_hover(LIGHTS_GROUP, |s| s.opacity(ALPHA_70))
                            .child(icon(glyph, LIGHT_GLYPH, p.on_surface)),
                    )
                    .into_any_element()
            } else {
                icon(glyph, mandara_ui::m3::or(ICON_14_PX, ICON_16_PX), p.on_surface_variant).into_any_element()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(enabled, |el| {
                el.on_click(move |_: &ClickEvent, window, _| control.apply(window))
            })
    };
    let close = button(
        "win-close",
        "window-close",
        tk("Close"),
        p.urgent_coral,
        true,
        Control::Close,
    );
    let min = button(
        "win-min",
        "window-min",
        tk("Minimize"),
        p.warning_amber,
        false,
        Control::Minimize,
    );
    let max = button(
        "win-max",
        if maximized { "window-restore" } else { "window-max" },
        if maximized { tk("Restore") } else { tk("Maximize") },
        p.success_emerald,
        false,
        Control::Maximize,
    );
    let mut controls = div()
        .ltr_row()
        .group(SharedString::new_static(LIGHTS_GROUP))
        .gap(px(if lights { 0.0 } else { SPACE_4_PX }))
        .items_center()
        .flex_none();
    let mut parts = [Some(close), Some(min), Some(max)];
    for control in control_order(f.controls_at_start, mandara_i18n::language().is_rtl()) {
        let slot = match control {
            Control::Close => 0,
            Control::Minimize => 1,
            Control::Maximize => 2,
        };
        controls = controls.children(parts[slot].take());
    }
    let caption = div()
        .flex_1()
        .min_w(px(0.0))
        .truncate()
        .font_family(font)
        .text_size(px(TEXT_12_PX))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.on_surface_variant.hsla())
        .when(lights, |el| el.text_center())
        .child(t("Mandara Studio"));
    let bar = title_surface(div(), &f, p)
        .id("studio-titlebar")
        .h(px(f.title_height))
        .flex_none()
        // The bar reaches the window's edges, its contents line up with the rest.
        .px(px(SPACE_12_PX + f.inset))
        .row()
        .items_center()
        .gap(px(SPACE_12_PX))
        .on_mouse_down(MouseButton::Left, move |e, window, _| {
            if e.click_count >= 2 {
                if Control::Maximize.supported(capabilities) {
                    Control::Maximize.apply(window);
                }
            } else {
                crate::app::begin_move(window);
            }
        });
    if f.controls_at_start {
        bar.child(controls)
            .child(caption)
            .when(lights, |el| {
                el.child(div().w(px(WINDOW_BUTTONS * LIGHT_TARGET_WIDTH)).flex_none())
            })
            .into_any_element()
    } else {
        bar.when(lights, |el| {
            el.child(div().w(px(WINDOW_BUTTONS * LIGHT_TARGET_WIDTH)).flex_none())
        })
        .child(caption)
        .child(controls)
        .into_any_element()
    }
}

/// The color of a title bar that is a header of its own; [`super::Glass`]
/// draws it. The others are part of the window.
pub(super) fn header_fill(f: &StudioFrame, p: &MandaraPalette) -> Option<Color> {
    let tone = if f.header_accent {
        p.primary_container
    } else if header_border(f) > 0.0 || f.design == FrameDesign::Comic {
        p.surface_container
    } else {
        return None;
    };
    Some(tone.with_alpha(f.opacity))
}

/// Real windows and their still previews share the same header edge.
pub(in crate::app) fn title_surface(el: Div, f: &StudioFrame, p: &MandaraPalette) -> Div {
    let edge = match f.design {
        FrameDesign::Chassis | FrameDesign::Console => p.primary.with_alpha(ALPHA_35),
        FrameDesign::Comic => p.on_surface,
        FrameDesign::Terminal => p.outline,
        // As quiet as the window's own edge.
        FrameDesign::Header => p.outline.with_alpha(ALPHA_35),
        FrameDesign::Classic | FrameDesign::Glass | FrameDesign::Editorial => return el,
    };
    el.border_b(px(header_border(f))).border_color(edge.hsla())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_capabilities_gate_only_the_controls_the_compositor_cannot_provide() {
        for minimize in [false, true] {
            for maximize in [false, true] {
                let capabilities = WindowControls {
                    minimize,
                    maximize,
                    ..Default::default()
                };
                assert!(Control::Close.supported(capabilities));
                assert_eq!(Control::Minimize.supported(capabilities), minimize);
                assert_eq!(Control::Maximize.supported(capabilities), maximize);
            }
        }
    }

    #[test]
    fn close_sits_at_the_outer_edge_in_both_directions() {
        use Control::*;
        assert_eq!(control_order(false, false), [Minimize, Maximize, Close]);
        assert_eq!(control_order(true, false), [Close, Minimize, Maximize]);
        // Right to left the end of the bar is its left edge: close outermost.
        assert_eq!(control_order(false, true), [Close, Maximize, Minimize]);
        assert_eq!(control_order(true, true), [Maximize, Minimize, Close]);
    }

    #[test]
    fn compact_lights_keep_separate_targets_inside_the_smallest_header() {
        let gap = target_width(true) - LIGHT_DIAMETER;
        assert!(gap > 0.0 && gap < LIGHT_DIAMETER);
        assert!(target_width(true) < target_width(false));
        for look in mandara_config::studio::StudioLook::ALL {
            let mut frame = look.appearance().frame;
            frame.title_height = mandara_config::studio::ranges::TITLE_HEIGHT.min;
            frame.border = mandara_config::studio::ranges::BORDER.max;
            assert!(control_height(&frame) + header_border(&frame) <= frame.title_height);
            assert!(control_height(&frame) >= LIGHT_DIAMETER);
        }
    }
}
