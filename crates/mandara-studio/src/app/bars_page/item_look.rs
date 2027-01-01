//! How one item of the selected bar differs from the rest: what is under it
//! and the size of its icon.

use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, ClickEvent, Context, IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div, px};
use mandara_core::ToGpui as _;
use mandara_config::{BarConfig, ShellConfig};
use mandara_config::bar_item_look::{ItemCapsule, ItemLook};
use mandara_config::surfaces::ranges;
use mandara_i18n::{t, tk};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::choice::{self, ChoiceItem};
use super::super::compositor_page::button;
use super::super::grouped;
use super::menus::{edit_selected_bar, small_button};
use crate::tokens::*;

fn capsule_name(capsule: ItemCapsule) -> &'static str {
    match capsule {
        ItemCapsule::Bar => tk("Same as the bar"),
        ItemCapsule::None => tk("None"),
        ItemCapsule::Soft => tk("Soft wash"),
        ItemCapsule::Container => tk("Raised card"),
        ItemCapsule::Accent => tk("Accent tint"),
    }
}

/// `scale` one step up or down, on the steps and inside the range.
fn stepped(scale: f32, up: bool) -> f32 {
    let span = ranges::BAR_ICON_SCALE;
    let steps = (scale / span.step).round() + if up { 1.0 } else { -1.0 };
    span.clamp(steps * span.step, 1.0)
}

impl StudioView {
    /// The section; nothing while the bar has no items.
    pub(super) fn bar_item_looks(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = cfg.bar();
        let ids: Vec<&String> = [&bar.left, &bar.center, &bar.right].into_iter().flatten().collect();
        let shown = self.designer.item.as_ref().and_then(|id| ids.iter().find(|i| **i == id)).or_else(|| ids.first()).copied()?.clone();
        let registry = cx.global::<mandara_plugins::PluginRegistry>();
        let names: Vec<SharedString> =
            ids.iter().map(|id| registry.manifest(id).map_or_else(|| (*id).clone().into(), |m| m.display_name().to_string().into())).collect();
        let items = ids
            .iter()
            .zip(names)
            .enumerate()
            .map(|(n, (id, name))| {
                let id = (*id).clone();
                let active = id == shown;
                ChoiceItem::new(SharedString::from(format!("bar-item-{n}")), name, active, cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.designer.item = Some(id.clone());
                    cx.notify();
                }))
            })
            .collect();
        let width = self.page.column_w - 2.0 * GROUP_ROW_PAD_X_PX;
        let under = |el: AnyElement| div().w_full().px(px(GROUP_ROW_PAD_X_PX)).py(px(SPACE_12_PX)).row().child(el).into_any_element();
        let mut rows = vec![under(choice::segmented(choice::Room::under(width), &choice::WIDGET_CHOICE, items, p))];

        let look = bar.item_look(&shown);
        let capsule = bar.item_capsule_choice(&shown);
        let fills = ItemCapsule::ALL
            .into_iter()
            .enumerate()
            .map(|(n, fill)| {
                let id = shown.clone();
                ChoiceItem::new(SharedString::from(format!("bar-item-capsule-{n}")), t(capsule_name(fill)), fill == capsule, move |_, _, cx| {
                    edit(cx, &id, move |bar, id| bar.set_item_capsule(id, fill));
                })
            })
            .collect();
        let (fills, below) = choice::placed(fills, width * CHOICE_SHARE, width, &choice::WIDGET_CHOICE, p);
        rows.push(grouped::row(None, t("Capsule")).trailing(fills).render(below, SharedString::default(), p));

        let mut size = grouped::row(None, t("Icon size")).trailing(
            div()
                .text_size(px(TEXT_12_5_PX))
                .text_color(p.on_surface_variant.hsla())
                .font_features(mandara_ui::fonts::tabular_nums())
                .child(mandara_ui::bidi::ltr_isolate(&format!("{:.2}×", look.icon_scale))),
        );
        for (key, glyph, hint, up) in [("less", "minus", t("Smaller"), false), ("more", "plus", t("Larger"), true)] {
            let next = stepped(look.icon_scale, up);
            let can = (next - look.icon_scale).abs() > f32::EPSILON;
            let id = shown.clone();
            size = size.trailing(
                small_button(format!("bar-item-icon-{key}"), glyph, hint, false, can, p)
                    .when_some(can.then_some(id), |el, id| el.on_click(move |_, _, cx| edit(cx, &id, move |bar, id| bar.set_item_icon_scale(id, next)))),
            );
        }
        rows.push(size.render(false, SharedString::default(), p));

        let changed = capsule != ItemCapsule::Bar || look != ItemLook::default();
        let reset = changed.then(|| {
            button("bar-item-reset", "refresh", t("Reset"), false, p)
                .on_click(move |_: &ClickEvent, _, cx| edit(cx, &shown, BarConfig::reset_item_look))
                .into_any_element()
        });
        let about = t("Pick an item to change what is under it and the size of its icon, without changing the rest of the bar.");
        Some(
            grouped::section(
                grouped::header(t("Single items"), Some(about.into()), reset.into_iter().collect(), p),
                grouped::group(rows, false, p),
            )
            .into_any_element(),
        )
    }
}

fn edit(cx: &mut gpui::App, id: &str, change: impl FnOnce(&mut BarConfig, &str) + 'static) {
    let id = id.to_owned();
    update_config(cx, move |c| edit_selected_bar(c, |bar| change(bar, &id)));
}

/// The part of a row a choice may take beside its label.
const CHOICE_SHARE: f32 = 0.75;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_goes_up_and_down_one_step_and_stops_at_the_ends() {
        assert!((stepped(1.0, true) - 1.05).abs() < 1e-5 && (stepped(1.0, false) - 0.95).abs() < 1e-5);
        assert_eq!(stepped(ranges::BAR_ICON_SCALE.max, true), ranges::BAR_ICON_SCALE.max);
        assert_eq!(stepped(ranges::BAR_ICON_SCALE.min, false), ranges::BAR_ICON_SCALE.min);
        let there_and_back = (0..6).fold(1.0, |v, _| stepped(v, true));
        assert_eq!((0..6).fold(there_and_back, |v, _| stepped(v, false)), 1.0, "ends where it began");
    }
}
