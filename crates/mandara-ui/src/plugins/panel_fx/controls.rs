//! Shared keyboard activation for panel controls with pointer handlers.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::rc::Rc;
use gpui::{App, Div, InteractiveElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, Window};
use mandara_core::ToGpui as _;
use mandara_theme::MandaraPalette;

pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

fn activates(key: &str, modified: bool, held: bool) -> bool {
    !modified && !held && matches!(key, "enter" | "space")
}

/// Lets the keyboard reach `element` and shows when it is there. A button
/// with a click handler needs no more: Enter and Space click it, once.
pub fn focusable(element: Stateful<Div>, palette: &MandaraPalette) -> Stateful<Div> {
    let focus = palette.primary_container;
    let foreground = palette.on_surface;
    element.focusable().tab_index(0).focus_visible(move |style| style.bg(focus.hsla()).text_color(foreground.hsla()))
}

/// A control that acts on a click, and as soon as Enter or Space is pressed.
pub fn action(element: Stateful<Div>, palette: &MandaraPalette, action: Action) -> Stateful<Div> {
    let click = action.clone();
    focusable(element, palette)
        .on_key_down(move |event, window, cx| {
            if activates(&event.keystroke.key, event.keystroke.modifiers.modified(), event.is_held) {
                action(window, cx);
                cx.stop_propagation();
            }
        })
        .on_click(move |event, window, cx| {
            // A key has acted when pressed; its release arrives as a click too.
            if !matches!(event, gpui::ClickEvent::Keyboard(_)) {
                click(window, cx);
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_unmodified_activation_keys_start_an_action_and_repeats_do_not_restart_it() {
        for key in ["enter", "space"] {
            assert!(activates(key, false, false));
            assert!(!activates(key, true, false));
            assert!(!activates(key, false, true));
        }
        for key in ["escape", "tab", "a"] { assert!(!activates(key, false, false)); }
    }

    struct Button(gpui::FocusHandle, Rc<std::cell::Cell<usize>>);

    impl gpui::Render for Button {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            let count = self.1.clone();
            action(gpui::div().id("button").size_full(), &mandara_theme::engine::default_palette(true), Rc::new(move |_, _| count.set(count.get() + 1))).track_focus(&self.0)
        }
    }

    #[gpui::test]
    fn a_key_or_a_click_acts_once(cx: &mut gpui::TestAppContext) {
        let count = Rc::new(std::cell::Cell::new(0));
        let (button, cx) = cx.add_window_view(|_, cx| Button(cx.focus_handle(), count.clone()));
        cx.update(|window, cx| button.read(cx).0.clone().focus(window, cx));
        cx.run_until_parked();
        for (i, key) in ["space", "enter"].into_iter().enumerate() {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            cx.simulate_event(gpui::KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false });
            cx.simulate_event(gpui::KeyUpEvent { keystroke });
            assert_eq!(count.get(), i + 1, "{key} acts on the press, not again on the release");
        }
        cx.simulate_click(gpui::point(gpui::px(5.0), gpui::px(5.0)), gpui::Modifiers::default());
        assert_eq!(count.get(), 3);
    }
}
