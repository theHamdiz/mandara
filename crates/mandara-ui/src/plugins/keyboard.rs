//! Keyboard layout plugin: the active layout as a short code (EN, AR, …)
//! in the bar; click switches to the next layout, right-click lists them all.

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
