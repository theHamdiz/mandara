//! Keyboard reach for Studio's own controls: switches, command buttons,
//! choice pills and setting sliders are tab stops with a focus ring that
//! shows while you move with the keyboard.
//!
//! A focused element turns Enter and Space into its `on_click` (GPUI's
//! keyboard click), so a clickable control needs only [`key_target`]: a key
//! handler of its own would act twice. Sliders have no click to reuse; they
//! step with the arrow keys ([`slider_key`]).

use gpui::{App, BoxShadow, Div, ElementId, Entity, InteractiveElement, MouseDownEvent, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, point, px};
use mandara_core::ToGpui as _;
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::text_field::TextField;

/// The keyboard focus ring's width, px.
const RING_PX: f32 = 2.0;
/// Room [`key_row`] makes around its content for the ring: the ring and a
/// gap of the same width, so it never touches the control it marks.
const RING_ROOM_PX: f32 = 2.0 * RING_PX;
// A gap between the ring and the control it marks.
const _: () = assert!(RING_ROOM_PX > RING_PX);
/// Room kept above and below a control Tab scrolls into view, px.
const REVEAL_MARGIN_PX: f32 = 24.0;
/// Page Up / Page Down move a slider this share of its range.
const SLIDER_PAGE_SHARE: f64 = 0.1;

/// The focus ring in `color`: a solid band just inside the element's edge.
/// Inset, because GPUI fills an outer shadow under the whole element, which
/// would flood a control with no background of its own.
fn ring(color: Color) -> BoxShadow {
    BoxShadow { color: color.hsla(), offset: point(px(0.0), px(0.0)), blur_radius: px(0.0), spread_radius: px(RING_PX), inset: true }
}

/// Makes `el` a tab stop that shows its keyboard focus in the accent;
/// Enter and Space then activate it like a click. `el` needs an id and
/// room for the ring at its edge (padding or a background).
pub(super) fn key_target<E: InteractiveElement>(el: E, p: &MandaraPalette) -> E {
    key_target_in(el, p.primary)
}

/// [`key_target`] with the ring in `color` (on a control filled with the
/// accent, the colour drawn on it).
pub(super) fn key_target_in<E: InteractiveElement>(el: E, color: Color) -> E {
    let ring = ring(color);
    el.tab_index(0).focus_visible(move |s| s.shadow(vec![ring]))
}

/// [`key_target`] for a row or a switch whose content reaches its edge: it
/// pads the content by the ring's room and takes the same back as a
/// negative margin, so the layout around it doesn't move.
pub(super) fn key_row<E: InteractiveElement + Styled>(el: E, p: &MandaraPalette) -> E {
    key_target(el, p).p(px(RING_ROOM_PX)).m(px(-RING_ROOM_PX))
}

/// For the box drawn around a text field (its icon, its padding): a press
/// anywhere on it types into `field`.
pub(super) fn focus_field(field: &Entity<TextField>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let field = field.clone();
    move |_, window, cx| field.update(cx, |field, cx| field.focus(window, cx))
}

/// Marks `el` as a switch in state `on`, named `label` (what it switches,
/// translated): assistive technology reads neither its text nor its id.
/// Every Studio switch goes through here, so none goes unnamed.
pub(super) fn switch_role<E: StatefulInteractiveElement>(el: E, label: impl Into<SharedString>, on: bool) -> E {
    el.role(gpui::Role::Switch).aria_toggled(if on { gpui::Toggled::True } else { gpui::Toggled::False }).aria_label(label)
}

/// A switch you can click, reach with Tab and flip with Space or Enter,
/// named `label` for assistive technology. Add its `on_click`.
pub(super) fn switch(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool, p: &MandaraPalette) -> Stateful<Div> {
    let el = div().id(id).flex_none().rounded_full().cursor_pointer().child(mandara_ui::plugins::network::switch(on, p));
    key_row(switch_role(el, label, on), p)
}

/// The page scroll offset (`≤ 0`, GPUI's sign) that shows the span
/// `target` (top, bottom) inside `viewport` (top, bottom), keeping a margin
/// where there is room; `None` when it already shows. A span taller than
/// the viewport shows its top. `max` is the furthest the page scrolls.
pub(super) fn reveal_offset(offset: f32, max: f32, viewport: (f32, f32), target: (f32, f32)) -> Option<f32> {
    let margin = REVEAL_MARGIN_PX.min(((viewport.1 - viewport.0) - (target.1 - target.0)).max(0.0) / 2.0);
    let (top, bottom) = (viewport.0 + margin, viewport.1 - margin);
    let shift = if target.0 < top {
        top - target.0
    } else if target.1 > bottom {
        -(target.1 - bottom).min(target.0 - top)
    } else {
        return None;
    };
    let next = (offset + shift).clamp(-max.max(0.0), 0.0);
    (next != offset).then_some(next)
}

/// A setting slider's next value for `key` (`None`: not a slider key).
/// Right and Up raise it (Left in right-to-left languages, where the
/// slider is mirrored), Page Up/Down move a tenth of the range, Home and
/// End go to the ends, exactly. Moves snap to `step` within `min..=max`.
pub(super) fn slider_key(key: &str, rtl: bool, value: f64, (min, max, step): (f64, f64, f64)) -> Option<f64> {
    let page = (((max - min) * SLIDER_PAGE_SHARE) / step).round().max(1.0) * step;
    let raise = if rtl { "left" } else { "right" };
    let lower = if rtl { "right" } else { "left" };
    let next = match key {
        // The ends themselves, even off the step grid (0 to 10 in steps
        // of 3 ends at 10, not 9).
        "home" => return Some(min),
        "end" => return Some(max),
        "up" => value + step,
        "down" => value - step,
        "pageup" => value + page,
        "pagedown" => value - page,
        k if k == raise => value + step,
        k if k == lower => value - step,
        _ => return None,
    };
    Some(snap(next, (min, max, step)))
}

/// `value` on a slider's step grid, counted from `min` (so a range such as
/// 3 to 9 in steps of 2 keeps its odd values), within `min..=max`.
pub(super) fn snap(value: f64, (min, max, step): (f64, f64, f64)) -> f64 {
    (min + ((value - min) / step).round() * step).clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only [`switch_role`] makes a switch, so each one carries a name: no
    /// file sets the role itself, and none draws more switch knobs (the
    /// shared one, or `form`'s) than it names switches.
    #[test]
    fn every_switch_is_named() {
        // Every knob drawn by path (`network::`, `form::`, `toggles::`,
        // `panel_fx::`, `mandara_ui::components::toggles::` …) or by its
        // imported name; `keyboard::switch` names its own. Still pictures
        // (`switch_still`, `switch_as` previews) aren't switches.
        fn knobs(text: &str) -> usize {
            text.matches("::switch(").count() - text.matches("keyboard::switch(").count() + text.matches(".child(switch(").count()
        }
        fn walk(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("app/keyboard.rs") && !path.ends_with("app/form.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    if text.contains(concat!("Role::", "Switch")) || knobs(&text) > text.matches("switch_role(").count() {
                        found.push(path.display().to_string());
                    }
                }
            }
        }
        let mut found = Vec::new();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.is_empty(), "switches made without a name: {found:?}");
    }

    const RANGE: (f64, f64, f64) = (140.0, 420.0, 4.0);

    #[test]
    fn arrows_step_a_slider_within_its_range() {
        assert_eq!(slider_key("right", false, 200.0, RANGE), Some(204.0));
        assert_eq!(slider_key("up", false, 200.0, RANGE), Some(204.0));
        assert_eq!(slider_key("left", false, 200.0, RANGE), Some(196.0));
        assert_eq!(slider_key("down", false, 200.0, RANGE), Some(196.0));
        assert_eq!(slider_key("right", false, 420.0, RANGE), Some(420.0), "never past the end");
        assert_eq!(slider_key("left", false, 140.0, RANGE), Some(140.0), "never below the start");
        assert_eq!(slider_key("home", false, 300.0, RANGE), Some(140.0));
        assert_eq!(slider_key("end", false, 300.0, RANGE), Some(420.0));
        assert_eq!(slider_key("pageup", false, 200.0, RANGE), Some(228.0), "a tenth of the range, on the step grid");
        assert_eq!(slider_key("pagedown", false, 150.0, RANGE), Some(140.0));
        assert_eq!(slider_key("tab", false, 200.0, RANGE), None, "Tab still moves focus");
        assert_eq!(slider_key("space", false, 200.0, RANGE), None);
    }

    #[test]
    fn right_to_left_mirrors_the_horizontal_arrows_only() {
        assert_eq!(slider_key("left", true, 200.0, RANGE), Some(204.0));
        assert_eq!(slider_key("right", true, 200.0, RANGE), Some(196.0));
        assert_eq!(slider_key("up", true, 200.0, RANGE), Some(204.0));
    }

    #[test]
    fn the_step_grid_starts_at_the_minimum() {
        // Lyrics rows: 3 to 9 in steps of 2.
        let rows = (3.0, 9.0, 2.0);
        assert_eq!(slider_key("home", false, 7.0, rows), Some(3.0), "Home reaches the minimum");
        assert_eq!(slider_key("end", false, 3.0, rows), Some(9.0));
        assert_eq!(slider_key("right", false, 5.0, rows), Some(7.0));
        assert_eq!(slider_key("left", false, 5.0, rows), Some(3.0));
        assert_eq!(snap(6.2, rows), 7.0, "half way rounds up to the next odd value");
    }

    /// A range whose maximum is off the step grid: End reaches it, also
    /// from the value before it, and never lowers a slider already there.
    #[test]
    fn home_and_end_reach_the_ends_off_the_grid() {
        let range = (0.0, 10.0, 3.0);
        assert_eq!(slider_key("end", false, 0.0, range), Some(10.0));
        assert_eq!(slider_key("end", false, 9.0, range), Some(10.0));
        assert_eq!(slider_key("end", false, 10.0, range), Some(10.0), "already at the end");
        assert_eq!(slider_key("home", false, 10.0, range), Some(0.0));
        let start_off_grid = (0.5, 10.0, 3.0);
        assert_eq!(slider_key("home", false, 9.5, start_off_grid), Some(0.5));
        assert_eq!(slider_key("end", false, 0.5, start_off_grid), Some(10.0));
        // Relative moves still snap from the minimum.
        assert_eq!(slider_key("right", false, 6.0, range), Some(9.0));
        assert_eq!(slider_key("right", false, 9.0, range), Some(10.0));
    }

    #[test]
    fn a_small_range_still_pages_by_one_step() {
        assert_eq!(slider_key("pageup", false, 3.0, (2.0, 10.0, 1.0)), Some(4.0));
    }

    #[test]
    fn tab_scrolls_a_control_into_view_only_when_it_is_hidden() {
        let viewport = (100.0, 700.0);
        assert_eq!(reveal_offset(0.0, 2000.0, viewport, (300.0, 340.0)), None, "already showing");
        assert_eq!(reveal_offset(0.0, 2000.0, viewport, (900.0, 940.0)), Some(-264.0), "below: up to the bottom margin");
        assert_eq!(reveal_offset(-500.0, 2000.0, viewport, (20.0, 60.0)), Some(-396.0), "above: down to the top margin");
        assert_eq!(reveal_offset(-1990.0, 2000.0, viewport, (2900.0, 2940.0)), Some(-2000.0), "never past the end");
        assert_eq!(reveal_offset(-10.0, 2000.0, viewport, (40.0, 60.0)), Some(0.0), "never before the start");
        assert_eq!(reveal_offset(0.0, 2000.0, viewport, (900.0, 1700.0)), Some(-800.0), "a tall one shows its top");
    }

    #[test]
    fn the_focus_ring_changes_no_layout() {
        let p = mandara_theme::engine::default_palette(true);
        let r = ring(p.primary);
        assert_eq!((r.offset, r.blur_radius), (point(px(0.0), px(0.0)), px(0.0)), "a solid band, centred");
        assert!(r.inset, "an outer shadow would fill a control without a background");
    }
}
