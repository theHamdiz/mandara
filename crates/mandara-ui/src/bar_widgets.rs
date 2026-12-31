//! Custom bar widgets (`[bar_widgets.<id>]`): a chip built from the config,
//! placed in a bar zone like a plugin's. The chip reads its table on every
//! render, so edits apply live.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Task, Window, div, px,
};
use mandara_config::bar_menu::{BarMenuItem, BarMenuItemId};
use mandara_config::bar_widgets::WidgetKind;
use mandara_core::ToGpui as _;
use mandara_plugins::{BuildFn, PanelCx, PluginInstance};

use crate::kit::text;

/// The glyph's size on the bar before the icon scale, as other chips use.
const ICON_PX: f32 = 15.0;
/// Space between the glyph and its label.
const LABEL_GAP: f32 = 6.0;

/// The builder of custom widget `id`, if the config has one switched on.
pub fn factory(id: &str, cx: &App) -> Option<(BuildFn, u64)> {
    let cfg = crate::state::config(cx).read(cx).snapshot();
    cfg.bar_widgets.get(id).filter(|w| w.enabled)?;
    let id = id.to_string();
    let build: BuildFn = Rc::new(move |_: &mut Window, cx: &mut App, panel: PanelCx| {
        let monitor = panel.monitor().to_string();
        let (view_id, view_monitor) = (id.clone(), monitor.clone());
        let view = cx.new(|cx| {
            let config = crate::state::config(cx);
            cx.observe(&config, |_: &mut Chip, _, cx| cx.notify())
                .detach();
            Chip {
                id: view_id,
                monitor: view_monitor,
                hover: None,
            }
        });
        let id = id.clone();
        PluginInstance {
            bar: Some(view.into()),
            panel: None,
            sidebar: None,
            on_click: Some(Rc::new(move |window: &mut Window, cx: &mut App| {
                activate(&id, &monitor, false, window, cx)
            })),
            on_secondary_click: None,
        }
    });
    // Its config is read live, so an instance never goes stale.
    Some((build, 0))
}

/// What a click (or a resting pointer) on widget `id` does.
fn activate(id: &str, monitor: &str, by_hover: bool, window: &mut Window, cx: &mut App) {
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let Some(widget) = cfg.bar_widgets.get(id) else {
        return;
    };
    if widget.kind == WidgetKind::Drawer {
        crate::hover_panels::request(monitor, &widget.panel, by_hover, cx);
        return;
    }
    let menu = (widget.kind == WidgetKind::Button)
        .then(|| cfg.menus.get(&widget.menu))
        .flatten();
    if let Some(menu) = menu {
        if !crate::bar_menu::shown(cx) {
            crate::bar_menu::open_from_chip(menu.rows(), window, cx);
        }
    } else if !by_hover {
        // Resting the pointer never runs a command.
        crate::bar_menu::spawn(&BarMenuItem {
            id: BarMenuItemId::Custom,
            command: widget.command.clone(),
            ..BarMenuItem::default()
        });
    }
}

struct Chip {
    id: String,
    monitor: String,
    hover: Option<Task<()>>,
}

impl Render for Chip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cfg = crate::state::config(cx).read(cx).snapshot();
        let Some(widget) = cfg.bar_widgets.get(&self.id) else {
            return div().into_any_element();
        };
        let palette = mandara_core::frame_palette(window, cx);
        let own = cfg.bar_overrides.get(&self.id).cloned().unwrap_or_default();
        let labelled = own.show_label
            && widget.kind != WidgetKind::Action
            && !widget.label.is_empty()
            && !cfg.bar().position.is_vertical();
        let hovers = widget.open_on_hover;
        let dwell = Duration::from_millis(cfg.edges.dwell_ms);
        let mut chip = crate::plugins::bar_chip::text_row(LABEL_GAP)
            .id("bar-widget")
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                this.hover = None;
                if !hovers || !*hovered || !window.is_window_hovered() {
                    return;
                }
                this.hover = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(dwell).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        activate(&this.id, &this.monitor, true, window, cx)
                    });
                }));
            }));
        // With nothing else to show the icon stays, so the chip never vanishes.
        if own.show_icon || !labelled {
            chip = chip.child(crate::icons::any_icon(
                &widget.icon,
                crate::style::bar_icon(ICON_PX),
                palette.on_surface,
            ));
        }
        if labelled {
            chip = chip.child(
                div()
                    .text_size(px(text::BODY_S))
                    .text_color(palette.on_surface.hsla())
                    .truncate()
                    .child(widget.label.clone()),
            );
        }
        chip.into_any_element()
    }
}
