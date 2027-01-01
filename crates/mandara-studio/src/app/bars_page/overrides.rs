//! How one bar widget differs from the rest (`[bar_overrides.<id>]`): the
//! "On the bar" part of a widget's settings. Custom widgets have no settings
//! sheet, so theirs are listed under Bars → Items.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use mandara_config::ShellConfig;
use mandara_config::bar_overrides::{self, BarOverride, ICON_SCALE_STEP};
use mandara_config::surfaces::BarCapsuleFill;
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tk, tr};
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;
use mandara_ui::text_field::TextField;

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

fn edit(cx: &mut App, id: String, change: impl FnOnce(&mut BarOverride) + 'static) {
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

type Step = fn(&mut BarOverride, f32);
type SetColour = fn(&mut BarOverride, String);

/// The palette colours offered as dots.
const ROLES: [&str; 8] = [
    "primary",
    "secondary",
    "tertiary",
    "text",
    "surface",
    "urgent",
    "success",
    "warning",
];

/// (key, label, setter) of the three colours.
const COLOURS: [(&str, &str, SetColour); 3] = [
    ("color", tk("Custom capsule colour"), |o, v| o.color = v),
    ("outline", tk("Outline colour"), |o, v| o.outline_color = v),
    ("text", tk("Text colour"), |o, v| o.text_color = v),
];

/// `value` to one decimal, in range (so 100% drops the setting again).
fn tenths(value: f32, min: f32, max: f32) -> f32 {
    ((value * 10.0).round() / 10.0).clamp(min, max)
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

    /// The hex fields of `id`'s capsule, outline and text colours.
    fn item_hex_fields(
        &mut self,
        id: &str,
        own: &BarOverride,
        cx: &mut Context<Self>,
    ) -> [Entity<TextField>; 3] {
        if let Some((_, f)) = self.item_hex.as_ref().filter(|(w, _)| w == id) {
            return f.clone();
        }
        let now = [&own.color, &own.outline_color, &own.text_color];
        let mut now = now.into_iter();
        let fields = COLOURS.map(|(_, _, set)| {
            let id = id.to_string();
            let value = now.next().filter(|v| v.starts_with('#'));
            let value = value.cloned().unwrap_or_default();
            cx.new(|cx| {
                let commit = Rc::new(move |value: String, _: &mut Window, cx: &mut App| {
                    let value = value.trim().to_string();
                    // Anything else would silently draw as the bar does.
                    if value.is_empty() || Color::from_hex(&value).is_ok() {
                        edit(cx, id.clone(), move |o| set(o, value));
                    }
                });
                TextField::new(value, "#rrggbb", false, commit, cx)
            })
        });
        self.item_hex = Some((id.to_string(), fields.clone()));
        fields
    }

    /// Every control for one item.
    pub(crate) fn bar_look_section(
        &mut self,
        id: &str,
        custom: bool,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let own = cfg.bar_overrides.get(id).cloned().unwrap_or_default();
        let bar = cfg.bar();
        let capsule = !own.bare && (bar.item_capsules || bar.item_capsule.iter().any(|x| x == id));
        let target = id.to_string();
        let key = SharedString::from(format!("override-{id}-capsule"));
        let mut toggles = line()
            .child(div().text_size(px(TEXT_12_PX)).child(t("Capsule")))
            .child(switch(key, t("Capsule"), capsule, p).on_click(cx.listener(
                move |_, _: &ClickEvent, _, cx| {
                    let id = target.clone();
                    update_config(cx, move |c| {
                        let list = &mut c.bar_mut().item_capsule;
                        list.retain(|x| *x != id);
                        if !capsule {
                            list.push(id.clone());
                        }
                        bar_overrides::edit(&mut c.bar_overrides, &id, |o| o.bare = capsule);
                    });
                },
            )));
        if custom {
            toggles = toggles
                .child(flag("icon", t("Icon"), own.show_icon, id, p, cx, |o| {
                    o.show_icon = !o.show_icon
                }))
                .child(flag("label", t("Label"), own.show_label, id, p, cx, |o| {
                    o.show_label = !o.show_label
                }));
        }
        let mut body = div().row().flex_col().gap(px(SPACE_12_PX)).child(toggles);

        let mut fills = line().child(div().text_size(px(TEXT_12_PX)).child(t("Capsule colour")));
        for (fill, name, label) in FILLS {
            let target = id.to_string();
            let key = format!("override-{id}-fill-{name}");
            let on = own.color.is_empty() && own.fill == fill;
            fills = fills.child(
                key_target(chip(key, tr(label), on, p), p).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.item_hex = None;
                        edit(cx, target.clone(), move |o| {
                            o.fill = fill;
                            o.color.clear();
                        })
                    },
                )),
            );
        }
        body = body.child(fills);

        let fields = self.item_hex_fields(id, &own, cx);
        let chosen = [&own.color, &own.outline_color, &own.text_color];
        for (((key, label, set), value), field) in COLOURS.into_iter().zip(chosen).zip(fields) {
            let mut row = line().child(div().text_size(px(TEXT_12_PX)).child(tr(label)));
            for role in ROLES {
                let Some(ink) = mandara_ui::shell::role_colour(role, p) else {
                    continue;
                };
                let target = id.to_string();
                let on = value.as_str() == role;
                let dot = div()
                    .id(SharedString::from(format!("override-{id}-{key}-{role}")))
                    .size(px(SPACE_20_PX))
                    .rounded_full()
                    .bg(ink.hsla())
                    .cursor_pointer()
                    .border_2()
                    .border_color(if on { p.on_surface.hsla() } else { ink.hsla() });
                row = row.child(key_target(dot, p).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        this.item_hex = None;
                        // A second click goes back to the bar's colour.
                        let value = if on { String::new() } else { role.to_string() };
                        edit(cx, target.clone(), move |o| set(o, value));
                    },
                )));
            }
            body = body.child(row.child(div().w(px(DIM_120_PX)).child(field)));
        }

        let mut outline = line().child(div().text_size(px(TEXT_12_PX)).child(t("Outline")));
        for (state, name, label) in [
            (None, "default", t("Bar default")),
            (Some(true), "on", t("On")),
            (Some(false), "off", t("Off")),
        ] {
            let target = id.to_string();
            let key = format!("override-{id}-outline-{name}");
            outline = outline.child(
                key_target(chip(key, label, own.outline == state, p), p).on_click(cx.listener(
                    move |_, _: &ClickEvent, _, cx| {
                        edit(cx, target.clone(), move |o| o.outline = state)
                    },
                )),
            );
        }
        body = body.child(outline);

        let mut weights = line().child(div().text_size(px(TEXT_12_PX)).child(t("Boldness")));
        for (weight, number) in [
            (None, ""),
            (Some(400), "400"),
            (Some(500), "500"),
            (Some(600), "600"),
            (Some(700), "700"),
        ] {
            let target = id.to_string();
            let key = format!("override-{id}-weight-{number}");
            let label = if weight.is_none() {
                t("Bar default")
            } else {
                number
            };
            weights = weights.child(
                key_target(chip(key, label, own.weight == weight, p), p).on_click(cx.listener(
                    move |_, _: &ClickEvent, _, cx| {
                        edit(cx, target.clone(), move |o| o.weight = weight)
                    },
                )),
            );
        }
        body = body.child(weights);

        let percent = |v: f32| format!("{:.0}%", v * 100.0);
        let unset = || "\u{2013}".to_string();
        let pixels = |v: Option<f32>| v.map_or_else(unset, |v| format!("{v} px"));
        let steppers: [(&str, &str, String, Step); 7] = [
            (
                "capsule-opacity",
                t("Capsule opacity"),
                own.capsule_opacity.map_or_else(unset, percent),
                |o, d| {
                    o.capsule_opacity =
                        Some(tenths(o.capsule_opacity.unwrap_or(0.5) + 0.1 * d, 0.0, 1.0));
                },
            ),
            (
                "outline-width",
                t("Outline width"),
                pixels(own.outline_width),
                |o, d| {
                    o.outline_width =
                        Some((o.outline_width.unwrap_or(1.0) + 0.5 * d).clamp(0.5, 6.0));
                },
            ),
            ("radius", t("Corner radius"), pixels(own.radius), |o, d| {
                o.radius = Some((o.radius.unwrap_or(12.0) + 2.0 * d).clamp(0.0, 40.0));
            }),
            (
                "icon-size",
                t("Icon size"),
                percent(own.icon_scale()),
                |o, d| {
                    o.icon_scale = tenths(o.icon_scale() + ICON_SCALE_STEP * d, 0.5, 2.0);
                },
            ),
            (
                "text-size",
                t("Text size"),
                percent(own.text_scale),
                |o, d| {
                    o.text_scale = tenths(o.text_scale + 0.1 * d, 0.6, 1.8);
                },
            ),
            (
                "opacity",
                t("Widget opacity"),
                percent(own.opacity),
                |o, d| {
                    o.opacity = tenths(o.opacity + 0.1 * d, 0.2, 1.0);
                },
            ),
            (
                "nudge",
                t("Vertical nudge"),
                format!("{} px", own.nudge),
                |o, d| {
                    o.nudge = (o.nudge + d).clamp(-8.0, 8.0);
                },
            ),
        ];
        for (name, label, value, step) in steppers {
            let mut row = line().child(
                div()
                    .w(px(DIM_120_PX))
                    .text_size(px(TEXT_12_PX))
                    .child(label),
            );
            for (suffix, icon, direction) in [("less", "minus", -1.0), ("more", "plus", 1.0)] {
                let target = id.to_string();
                let key = format!("override-{id}-{name}-{suffix}");
                row = row.child(key_target(button(key, icon, "", false, p), p).on_click(
                    cx.listener(move |_, _: &ClickEvent, _, cx| {
                        edit(cx, target.clone(), move |o| step(o, direction))
                    }),
                ));
                if suffix == "less" {
                    row = row.child(
                        div()
                            .w(px(DIM_56_PX))
                            .text_size(px(TEXT_12_PX))
                            .child(value.clone()),
                    );
                }
            }
            body = body.child(row);
        }

        let picker = self.item_font_picker(id, cx);
        picker.update(cx, |f, _| f.sync(&own.font, None));
        body = body.child(
            line()
                .child(div().text_size(px(TEXT_12_PX)).child(t("Font")))
                .child(picker),
        );
        let target = id.to_string();
        let key = format!("override-{id}-reset");
        body.child(line().child(
            key_target(button(key, "refresh", t("Reset"), false, p), p).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.item_hex = None;
                    edit(cx, target.clone(), |o| *o = BarOverride::default())
                },
            )),
        ))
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
