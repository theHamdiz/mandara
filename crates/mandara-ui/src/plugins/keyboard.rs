//! Keyboard layout plugin: the active layout as a short code (EN, AR, …)
//! in the bar; click switches to the next layout, right-click lists them all.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use std::cell::RefCell;

use gpui::{IntoElement, ParentElement, Styled, div, px};
use mandara_core::ToGpui;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry, Zone};

use super::domain_view;
use crate::hub::Domains;
use crate::hub::hub;

pub const ID: &str = "keyboard-layout";

/// Finds `reported`'s xkb name, which its custom label may be keyed by:
/// the catalog is read and parsed off the UI thread and dropped after.
fn look_up_label(reported: String, generation: u64, custom: &std::rc::Rc<RefCell<CustomLabel>>, window: &gpui::Window, cx: &mut gpui::App) {
    let view = window.current_view();
    let task = cx.background_executor().spawn(async move { mandara_config::input::xkb_catalog().name_for(&reported).map(str::to_owned) });
    let custom = custom.clone();
    cx.spawn(async move |cx| {
        let name = task.await;
        cx.update(|cx| {
            if custom.borrow_mut().answer(generation, name) {
                cx.notify(view);
            }
        });
    })
    .detach();
}

/// Layout badge geometry.
const BADGE_PAD_X_PX: f32 = 6.0;
const BADGE_H_PX: f32 = 18.0;
const BADGE_RADIUS_PX: f32 = 6.0;
const BADGE_ALPHA: f32 = 0.08;
const BADGE_TEXT_PX: f32 = 10.5;
mod label;
mod picker;
pub use label::short_code;
use label::{CustomLabel, LayoutLabel};

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, mandara_i18n::tk("Keyboard layout"), mandara_i18n::tk("The active keyboard layout; click to switch, right-click to pick one"), Some(Zone::Right)), |window, cx, panel_cx| {
        // (layout name, its short code), derived once per layout change.
        let code: RefCell<LayoutLabel> = RefCell::default();
        let custom: std::rc::Rc<RefCell<CustomLabel>> = std::rc::Rc::default();
        let bar = domain_view(Domains::KEYBOARD,
            None,
            move |palette, window, cx| {
                let layout = hub(cx).read(cx).keyboard_layout.as_str();
                if layout.is_empty() {
                    return div().into_any_element();
                }
                let mut code = code.borrow_mut();
                // A label set in Studio → Input (EN, ع…) wins over the derived code.
                let store = crate::state::config(cx).read(cx);
                let lookup = custom.borrow_mut().resolve(layout, store.get(), || store.snapshot());
                if let Some(generation) = lookup {
                    look_up_label(layout.to_owned(), generation, &custom, window, cx);
                }
                let layout = hub(cx).read(cx).keyboard_layout.as_str();
                let shown = code.label(layout, custom.borrow().label());
                div()
                    .px(px(BADGE_PAD_X_PX))
                    .h(px(BADGE_H_PX))
                    .rounded(px(crate::style::radius(BADGE_RADIUS_PX)))
                    .flex()
                    .items_center()
                    .bg(palette.on_surface.with_alpha(BADGE_ALPHA).hsla())
                    .text_size(px(BADGE_TEXT_PX))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(shown)
                    .into_any_element()
            },
            window,
            cx,
        );
        PluginInstance {
            bar: Some(bar),
            panel: Some(picker::panel(&panel_cx, window, cx)),
            on_click: Some(std::rc::Rc::new(|_, cx| {
                if let Some(b) = hub(cx).read(cx).compositor.clone()
                    && let Err(err) = b.switch_keyboard_layout() {
                        tracing::warn!("switch keyboard layout: {err:#}");
                    }
            })),
            on_secondary_click: Some(std::rc::Rc::new(|_, cx| crate::state::shell(cx).update(cx, |s, cx| s.toggle_panel(ID, cx)))),
            ..PluginInstance::empty()
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_codes() {
        assert_eq!(short_code("English (US)"), "EN");
        assert_eq!(short_code("Arabic (Egypt)"), "AR");
        assert_eq!(short_code("Esperanto"), "ES");
    }
}
