//! How one bar widget differs from the rest (`[bar_overrides.<id>]`): the
//! "On the bar" part of a widget's settings. Custom widgets have no settings
//! sheet, so theirs are listed under Bars → Items.

use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use mandara_config::ShellConfig;
use mandara_config::bar_overrides::{self, BarOverride, ICON_SCALE_STEP};
use mandara_config::surfaces::BarCapsuleFill;
use mandara_i18n::{t, tk, tr};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::compositor_page::{button, card, chip, heading};
use super::super::font_picker::FontSelect;
use super::super::keyboard::{key_target, switch};
use crate::tokens::*;

const FILLS: [(Option<BarCapsuleFill>, &str, &str); 4] = [
    (None, "default", tk("Bar default")),
    (Some(BarCapsuleFill::Soft), "soft", tk("Soft wash")),
    (
        Some(BarCapsuleFill::Container),
        "container",
        tk("Raised card"),
    ),
    (Some(BarCapsuleFill::Accent), "accent", tk("Accent tint")),
];

fn edit(cx: &mut gpui::App, id: String, change: impl FnOnce(&mut BarOverride) + 'static) {
    update_config(cx, move |c| {
        bar_overrides::edit(&mut c.bar_overrides, &id, change)
    });
}

/// Whether `id` is placed on the main bar, another bar or a side bar.
pub(crate) fn on_a_bar(cfg: &ShellConfig, id: &str) -> bool {
    let holds = |ids: &[String]| ids.iter().any(|x| x.as_str() == id);
    let bar = |b: &mandara_config::BarConfig| holds(&b.left) || holds(&b.center) || holds(&b.right);
    let side = |s: &mandara_config::side_bars::SideBarConfig| {
        holds(&s.top) || holds(&s.middle) || holds(&s.bottom)
    };
    bar(cfg.bar())
        || cfg.bars.bars.values().any(bar)
        || (cfg.side_bars.enabled && (side(&cfg.side_bars.left) || side(&cfg.side_bars.right)))
}

fn line() -> Div {
    div().row().flex_wrap().items_center().gap(px(SPACE_8_PX))
}

/// A labelled switch that flips one flag of item `id`.
fn flag(
    name: &str,
    label: &'static str,
    on: bool,
    id: &str,
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
    flip: fn(&mut BarOverride),
) -> Div {
    let key = SharedString::from(format!("override-{id}-{name}"));
    let id = id.to_string();
    line()
        .child(div().text_size(px(TEXT_12_PX)).child(label))
        .child(
            switch(key, label, on, p)
                .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| edit(cx, id.clone(), flip))),
        )
}

impl StudioView {
    /// The font list for `id`'s override, kept while that sheet is up.
    fn item_font_picker(&mut self, id: &str, cx: &mut Context<Self>) -> gpui::Entity<FontSelect> {
        if let Some((_, f)) = self.item_font.as_ref().filter(|(w, _)| w == id) {
            return f.clone();
        }
        let wid = id.to_string();
        let f = cx.new(|_| {
            FontSelect::new(
                format!("override-font-{id}"),
                Rc::new(move |family, _, cx| {
                    edit(cx, wid.clone(), move |o| o.font = family);
                }),
            )
        });
        self.item_font = Some((id.to_string(), f.clone()));
        f
    }

    /// The controls for one item: capsule, colour, icon size and font.
    pub(crate) fn bar_look_section(
        &mut self,
        id: &str,
        custom: bool,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let own = cfg.bar_overrides.get(id).cloned().unwrap_or_default();
        let mut size = line().child(div().text_size(px(TEXT_12_PX)).child(t("Icon size")));
        for (suffix, icon, by) in [
            ("less", "minus", -ICON_SCALE_STEP),
            ("more", "plus", ICON_SCALE_STEP),
        ] {
            let target = id.to_string();
            let key = format!("override-{id}-{suffix}");
            size = size.child(key_target(button(key, icon, "", false, p), p).on_click(
                cx.listener(move |_, _: &ClickEvent, _, cx| {
                    edit(cx, target.clone(), move |o| {
                        // Whole steps, so returning to 1 drops the table.
                        let steps = ((o.icon_scale() + by) / ICON_SCALE_STEP).round();
                        o.icon_scale = steps / ICON_SCALE_STEP.recip().round();
                    })
                }),
            ));
            if suffix == "less" {
                let value = format!("{:.0}%", own.icon_scale() * 100.0);
                size = size.child(
                    div()
                        .w(px(DIM_56_PX))
                        .text_size(px(TEXT_12_PX))
                        .child(value),
                );
            }
        }
        let mut toggles = line().child(flag("capsule", t("Capsule"), !own.bare, id, p, cx, |o| {
            o.bare = !o.bare
        }));
        if custom {
            toggles = toggles
                .child(flag("icon", t("Icon"), own.show_icon, id, p, cx, |o| {
                    o.show_icon = !o.show_icon
                }))
                .child(flag("label", t("Label"), own.show_label, id, p, cx, |o| {
                    o.show_label = !o.show_label
                }));
        }
        let mut fills = line().child(div().text_size(px(TEXT_12_PX)).child(t("Capsule colour")));
        for (fill, name, label) in FILLS {
            let target = id.to_string();
            let key = format!("override-{id}-fill-{name}");
            fills = fills.child(
                key_target(chip(key, tr(label), own.fill == fill, p), p).on_click(cx.listener(
                    move |_, _: &ClickEvent, _, cx| {
                        edit(cx, target.clone(), move |o| o.fill = fill)
                    },
                )),
            );
        }
        let picker = self.item_font_picker(id, cx);
        picker.update(cx, |f, _| f.sync(&own.font, None));
        let font = line()
            .child(div().text_size(px(TEXT_12_PX)).child(t("Font")))
            .child(picker);
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_12_PX))
            .child(toggles)
            .child(fills)
            .child(size)
            .child(font)
    }

    /// Custom widgets on the selected bar.
    pub(super) fn bar_override_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let bar = cfg.bar();
        let items: Vec<(String, String)> = bar
            .left
            .iter()
            .chain(&bar.center)
            .chain(&bar.right)
            .filter_map(|id| {
                let widget = cfg.bar_widgets.get(id)?;
                let name = if widget.label.is_empty() {
                    id
                } else {
                    &widget.label
                };
                Some((id.clone(), name.clone()))
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        let mut list = div().row().flex_col().gap(px(SPACE_12_PX));
        for (id, name) in items {
            let title = heading(t("On the bar"), "", p);
            let section = self.bar_look_section(&id, true, cfg, p, cx);
            list = list.child(card(p).child(title).child(div().child(name)).child(section));
        }
        Some(list.into_any_element())
    }
}
