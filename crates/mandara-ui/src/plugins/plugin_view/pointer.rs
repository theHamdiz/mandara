//! What a plugin asks to hear about the pointer on one part of its view
//! (feature `ui.pointer`), and the parts its panel opens at
//! (`ui.item-panel`).
//!
//! A part asks through its `options`, which only a choice used before:
//! `hover`, `secondary` and `middle` name the action to send (the option's
//! label), and `panel` names the gesture (`hover`, `secondary`, `click`)
//! that opens the plugin's own panel at that part, or `none` to keep a click
//! on it from opening the panel at all. `scroll` (feature `ui.bar`) sends the
//! wheel's steps.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::{App, InteractiveElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, prelude::FluentBuilder as _, px};
use mandara_core::material::ToGpui as _;
use mandara_plugins::wasm::{EventValue, Kind, Node, PluginEvent, SurfaceKind};

use mandara_theme::MandaraPalette;

use super::Frame;

/// Most plugins remembered with the part their panel was opened at (one
/// entry each; past it the map starts over).
const MAX_REMEMBERED: usize = 64;
/// Most steps one scroll event may be.
const MAX_STEPS: f32 = 10.0;

thread_local! {
    /// The part each plugin's panel was last opened at.
    static OPENED_AT: RefCell<HashMap<String, String>> = RefCell::default();
    /// Scrolling not yet a whole step, and the part it is on, by window,
    /// drawn copy and node: a touchpad's many small moves add up. One pointer
    /// scrolls one part at a time.
    static SCROLLED: RefCell<(u64, String, f32)> = const { RefCell::new((0, String::new(), 0.0)) };
}

/// The gestures one part asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Asked<'a> {
    hover: Option<&'a str>,
    secondary: Option<&'a str>,
    middle: Option<&'a str>,
    scroll: Option<&'a str>,
    panel: Panel,
}

/// When the plugin's panel opens at the part. `own`: it says so itself, so
/// a click on it is never also a click on the whole bar item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Panel {
    own: bool,
    hover: bool,
    secondary: bool,
    click: bool,
}

impl<'a> Asked<'a> {
    fn of(n: &'a Node) -> Self {
        let mut asked = Self::default();
        if n.kind == Kind::Choice || n.disabled {
            return asked;
        }
        for o in &n.options {
            let action = (!o.label.is_empty()).then_some(o.label.as_str());
            match o.value.as_str() {
                "hover" => asked.hover = action,
                "secondary" => asked.secondary = action,
                "middle" => asked.middle = action,
                "scroll" => asked.scroll = action,
                "panel" => {
                    asked.panel.own = true;
                    match o.label.as_str() {
                        "hover" => asked.panel.hover = true,
                        "secondary" => asked.panel.secondary = true,
                        "click" => asked.panel.click = true,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        asked
    }

    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// The part `node` was opened at before, now remembered as the one.
fn opened_at(plugin: &str, node: &str) -> bool {
    OPENED_AT.with_borrow_mut(|m| {
        if m.len() >= MAX_REMEMBERED && !m.contains_key(plugin) {
            m.clear();
        }
        m.insert(plugin.to_string(), node.to_string()).is_some_and(|before| before == node)
    })
}

/// Whether a click on `n` opens the panel and does nothing else: no action
/// makes it a control, so it is made a Tab stop here (Enter and Space click).
fn only_opens(n: &Node, panel: Panel) -> bool {
    panel.click && n.action.is_empty()
}

/// The whole steps `notches` make on the part `on` of the copy `key` drawn in
/// `window` (up is more), keeping what is left over for its next move.
fn scroll_steps(window: u64, key: &str, on: &str, notches: f32) -> f32 {
    SCROLLED.with_borrow_mut(|(at, part, left)| {
        if *at != window || part.strip_prefix(key).and_then(|part| part.strip_prefix('/')) != Some(on) {
            *at = window;
            *part = format!("{key}/{on}");
            *left = 0.0;
        }
        let total = if notches.is_finite() { *left + notches } else { 0.0 };
        let steps = total.trunc();
        *left = total - steps;
        steps.clamp(-MAX_STEPS, MAX_STEPS)
    })
}

/// `el` sending the wheel's steps where node `n` asks for them (`scroll`).
pub(super) fn listen_scroll(el: gpui::Stateful<gpui::Div>, n: &Node, frame: &Frame) -> gpui::Stateful<gpui::Div> {
    let Some(action) = Asked::of(n).scroll else { return el };
    let (sink, key) = (frame.sink.clone(), frame.key.clone());
    let event = PluginEvent { context: frame.context.clone(), node: n.id.clone(), action: action.to_string(), value: EventValue::Number(0.0) };
    el.on_scroll(move |e, window, cx| {
        // The bar, or the list around it, stays where it is.
        cx.stop_propagation();
        let steps = scroll_steps(window.window_handle().window_id().as_u64(), &key, &event.node, crate::shell::scroll_notches(e));
        if steps != 0.0 {
            sink(PluginEvent { value: EventValue::Number(steps), ..event.clone() }, window, cx);
        }
    })
}

/// `el` listening for what node `n` asks.
pub(super) fn listen(el: gpui::Stateful<gpui::Div>, n: &Node, p: &MandaraPalette, frame: &Frame) -> gpui::Stateful<gpui::Div> {
    let asked = Asked::of(n);
    if asked.is_empty() {
        return el;
    }
    let el = listen_scroll(el, n, frame);
    let event = |action: &str, value: EventValue| PluginEvent { context: frame.context.clone(), node: n.id.clone(), action: action.to_string(), value };
    // Only a part of the bar item, with an id, has a place for a panel.
    let panel = if frame.context.surface == SurfaceKind::Bar && !n.id.is_empty() { asked.panel } else { Panel { hover: false, secondary: false, click: false, ..asked.panel } };
    let place = crate::peek::Place::default();
    let (plugin, id) = (frame.plugin.clone(), n.id.clone());
    let toggle = {
        let (plugin, id, place) = (plugin.clone(), id.clone(), place.clone());
        move |window: &gpui::Window, cx: &mut App| crate::peek::toggle(&plugin, &place, opened_at(&plugin, &id), window, cx)
    };
    let hover = asked.hover.map(|a| (event(a, EventValue::Checked(true)), event(a, EventValue::Checked(false))));
    let secondary = asked.secondary.map(|a| event(a, EventValue::Activate));
    let middle = asked.middle.map(|a| event(a, EventValue::Activate));
    el.when(panel.hover || panel.secondary || panel.click, |el| el.relative().child(crate::peek::track(&place)))
        .when(panel.hover || hover.is_some(), |el| {
            let (passive, plugin) = (frame.passive.clone(), plugin.clone());
            el.on_hover(move |on, window, cx| {
                if !panel.hover {
                    if let Some((entered, left)) = &hover
                        && (!*on || window.is_window_hovered())
                    {
                        passive(if *on { entered.clone() } else { left.clone() }, window, cx);
                    }
                    return;
                }
                if !*on {
                    return crate::peek::left(cx);
                }
                // The plugin hears which part it is just before its panel
                // opens there, not for every part the pointer crosses.
                let (entered, passive, plugin2, id, handle) = (hover.as_ref().map(|(e, _)| e.clone()), passive.clone(), plugin.clone(), id.clone(), window.window_handle());
                crate::peek::entered(
                    &*plugin,
                    &place,
                    window,
                    move |cx| {
                        opened_at(&plugin2, &id);
                        if let Some(event) = entered {
                            return handle.update(cx, |_, window, cx| passive(event, window, cx)).is_ok();
                        }
                        true
                    },
                    cx,
                );
            })
        })
        .when(panel.secondary || secondary.is_some(), |el| {
            let (sink, toggle) = (frame.sink.clone(), toggle.clone());
            el.on_mouse_down(MouseButton::Right, move |_, window, cx| {
                cx.stop_propagation();
                if let Some(event) = secondary.clone() {
                    sink(event, window, cx);
                }
                if panel.secondary {
                    toggle(window, cx);
                }
            })
        })
        .when_some(middle, |el, event| {
            let sink = frame.sink.clone();
            el.on_mouse_down(MouseButton::Middle, move |_, window, cx| {
                cx.stop_propagation();
                sink(event.clone(), window, cx);
            })
        })
        .when(only_opens(n, panel), |el| {
            // Its own press alone: not the card's around it too.
            el.on_key_down(|e, _, cx| {
                if matches!(e.keystroke.key.as_str(), "enter" | "space") && !e.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                }
            })
            .focusable().tab_index(0).focus(|s| s.border(px(super::FOCUS_RING_PX)).border_color(p.primary.with_alpha(super::FOCUS_RING_ALPHA).hsla()))
        })
        .when(panel.own, |el| {
            el.cursor_pointer().on_click(move |_, window, cx| {
                cx.stop_propagation();
                if panel.click {
                    // After the part's own event, so the plugin knows what
                    // its panel is about.
                    let toggle = toggle.clone();
                    window.defer(cx, move |window, cx| toggle(window, cx));
                } else {
                    crate::peek::end(&plugin, cx);
                }
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_plugins::wasm::{Align, OptionItem, Style, Tone};

    fn node(options: &[(&str, &str)]) -> Node {
        Node {
            id: "app".into(), kind: Kind::Icon, text: String::new(), hint: String::new(), action: String::new(), value: 0.0, min: 0.0, max: 0.0, step: 0.0, index: 0, children: Vec::new(),
            style: Style { width: 0.0, height: 0.0, min_width: 0.0, min_height: 0.0, padding: 0.0, gap: 0.0, radius: 0.0, size: 0.0, grow: false, bold: false, align: Align::Auto, tone: Tone::Normal },
            options: options.iter().map(|(v, l)| OptionItem { value: (*v).into(), label: (*l).into() }).collect(),
            image: 0, marks: Vec::new(), disabled: false,
        }
    }

    #[test]
    fn a_part_hears_only_what_it_asks_for() {
        assert!(Asked::of(&node(&[])).is_empty());
        assert!(Asked::of(&node(&[("hover", ""), ("wheel", "x")])).is_empty(), "no action, or a gesture this host doesn't know");
        let n = node(&[("hover", "over"), ("secondary", "menu"), ("middle", "new")]);
        let a = Asked::of(&n);
        assert_eq!((a.hover, a.secondary, a.middle), (Some("over"), Some("menu"), Some("new")));
        assert_eq!(a.panel, Panel::default());
        let n = node(&[("panel", "hover"), ("panel", "secondary")]);
        assert_eq!(Asked::of(&n).panel, Panel { own: true, hover: true, secondary: true, click: false });
        let n = node(&[("panel", "none")]);
        assert_eq!(Asked::of(&n).panel, Panel { own: true, ..Panel::default() });
        let n = Node { kind: Kind::Choice, ..node(&[("hover", "over")]) };
        assert!(Asked::of(&n).is_empty(), "a choice's options are its choices");
        let n = Node { disabled: true, ..node(&[("hover", "over")]) };
        assert!(Asked::of(&n).is_empty());
    }

    #[test]
    fn a_touchpads_small_moves_add_up_to_steps() {
        let n = node(&[("scroll", "warmer")]);
        assert_eq!(Asked::of(&n).scroll, Some("warmer"));
        let scroll_steps = |copy, on, by| scroll_steps(1, copy, on, by);
        assert_eq!(scroll_steps("lamp", "a", 1.0), 1.0);
        assert_eq!([0.4, 0.4, 0.4].map(|by| scroll_steps("lamp", "a", by)), [0.0, 0.0, 1.0]);
        assert_eq!(scroll_steps("lamp", "a", -1.5), -1.0, "back again, past what was left over");
        assert_eq!(scroll_steps("lamp", "a", 0.5), 0.0);
        assert_eq!(scroll_steps("lamp", "b", 0.6), 0.0, "another part starts afresh");
        assert_eq!(scroll_steps("lamp", "b", 5000.0), MAX_STEPS);
        assert_eq!(scroll_steps("lamp", "b", f32::NAN), 0.0);
        assert_eq!(scroll_steps("lamp", "b", 1.0), 1.0);
        for (window, copy) in [(1, "lamp@side"), (1, "lamp"), (2, "lamp")] {
            assert_eq!(super::scroll_steps(window, copy, "b", 0.6), 0.0, "another copy starts afresh");
        }
    }

    #[test]
    fn a_part_that_only_opens_a_panel_can_be_reached_with_tab() {
        let own_stop = |n: &Node| only_opens(n, Asked::of(n).panel);
        assert!(own_stop(&node(&[("panel", "click")])));
        assert!(!own_stop(&node(&[("panel", "hover")])));
        assert!(!own_stop(&Node { action: "go".into(), ..node(&[("panel", "click")]) }), "its control has one already");
        assert!(!own_stop(&Node { disabled: true, ..node(&[("panel", "click")]) }));
    }

    #[test]
    fn a_second_right_click_on_the_same_part_is_the_same_part() {
        assert!(!opened_at("bar-test", "a"));
        assert!(opened_at("bar-test", "a"));
        assert!(!opened_at("bar-test", "b"));
        assert!(!opened_at("other", "b"), "per plugin");
        assert!(!opened_at("bar-test", "a"));
    }
}
