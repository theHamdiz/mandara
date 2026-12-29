//! Bars → Items: how each widget on the selected bar differs from the rest
//! (`[bar_overrides.<id>]`).

use gpui::{
    AnyElement, ClickEvent, Context, Div, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use mandara_config::ShellConfig;
use mandara_config::bar_overrides::{self, BarOverride, ICON_SCALE_STEP};
use mandara_config::surfaces::BarCapsuleFill;
use mandara_i18n::{t, tk, tr};
use mandara_plugins::PluginRegistry;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::compositor_page::{button, card, chip, heading};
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
    pub(super) fn bar_override_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bar = cfg.bar();
        let items: Vec<(String, String, bool)> = {
            let registry = cx.global::<PluginRegistry>();
            bar.left
                .iter()
                .chain(&bar.center)
                .chain(&bar.right)
                .map(|id| {
                    if let Some(m) = registry.manifests().find(|m| &m.id == id) {
                        return (id.clone(), m.display_name(), false);
                    }
                    let widget = cfg.bar_widgets.get(id);
                    let label = widget.map(|w| w.label.clone()).filter(|l| !l.is_empty());
                    (
                        id.clone(),
                        label.unwrap_or_else(|| id.clone()),
                        widget.is_some(),
                    )
                })
                .collect()
        };
        let mut list = div().row().flex_col().gap(px(SPACE_12_PX)).child(heading(
            t("Bar widgets"),
            t("Size, capsule and what each widget on this bar shows."),
            p,
        ));
        for (id, name, custom) in items {
            let own = cfg.bar_overrides.get(&id).cloned().unwrap_or_default();
            let mut row = line().child(div().flex_1().text_size(px(TEXT_14_PX)).child(name));
            row = row.child(div().text_size(px(TEXT_12_PX)).child(t("Icon size")));
            for (suffix, icon, by) in [
                ("less", "minus", -ICON_SCALE_STEP),
                ("more", "plus", ICON_SCALE_STEP),
            ] {
                let target = id.clone();
                let key = format!("override-{id}-{suffix}");
                row = row.child(key_target(button(key, icon, "", false, p), p).on_click(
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
                    row = row.child(
                        div()
                            .w(px(DIM_56_PX))
                            .text_size(px(TEXT_12_PX))
                            .child(value),
                    );
                }
            }
            row = row.child(flag("capsule", t("Capsule"), !own.bare, &id, p, cx, |o| {
                o.bare = !o.bare
            }));
            if custom {
                row = row
                    .child(flag("icon", t("Icon"), own.show_icon, &id, p, cx, |o| {
                        o.show_icon = !o.show_icon
                    }))
                    .child(flag("label", t("Label"), own.show_label, &id, p, cx, |o| {
                        o.show_label = !o.show_label
                    }));
            }
            let mut fills =
                line().child(div().text_size(px(TEXT_12_PX)).child(t("Capsule colour")));
            for (fill, name, label) in FILLS {
                let target = id.clone();
                let key = format!("override-{id}-fill-{name}");
                fills = fills.child(
                    key_target(chip(key, tr(label), own.fill == fill, p), p).on_click(cx.listener(
                        move |_, _: &ClickEvent, _, cx| {
                            edit(cx, target.clone(), move |o| o.fill = fill)
                        },
                    )),
                );
            }
            list = list.child(card(p).child(row).child(fills));
        }
        list.into_any_element()
    }
}
