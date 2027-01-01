//! Bars → Edges: the hover panel editor (`[hover_panels.<id>]`). Every
//! change is written straight to the panel's own table.

use gpui::{
    AnyElement, ClickEvent, Context, Div, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use mandara_config::ShellConfig;
use mandara_config::hover_panels::{
    CLOCK_WIDGET, HoverPanel, MAX_PANELS, MAX_WIDGETS, PanelEdge, PanelLook, PanelPreset,
    add_preset, ranges,
};
use mandara_i18n::{t, tk, tr};
use mandara_plugins::PluginRegistry;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::sidebar_tabs::offers_card;
use mandara_ui::state::update_config;

use super::super::StudioView;
use super::super::compositor_page::{button, card, chip, heading};
use super::super::keyboard::{key_target, switch};
use crate::tokens::*;

/// What one press of a stepper adds or removes.
const SIZE_STEP: f32 = 20.0;
const MARGIN_STEP: f32 = 8.0;
const DELAY_STEP_MS: u64 = 50;

const EDGES: [(PanelEdge, &str); 8] = [
    (PanelEdge::Left, tk("Left")),
    (PanelEdge::Right, tk("Right")),
    (PanelEdge::Top, tk("Top")),
    (PanelEdge::Bottom, tk("Bottom")),
    (PanelEdge::TopLeft, tk("Top left")),
    (PanelEdge::TopRight, tk("Top right")),
    (PanelEdge::BottomLeft, tk("Bottom left")),
    (PanelEdge::BottomRight, tk("Bottom right")),
];

type Edit = fn(&mut HoverPanel);

fn edit(cx: &mut gpui::App, id: String, change: impl FnOnce(&mut HoverPanel) + 'static) {
    update_config(cx, move |c| {
        if let Some(panel) = c.hover_panels.get_mut(&id) {
            change(panel);
        }
    });
}

/// A labelled line of controls that wraps when narrow.
fn line(label: impl Into<SharedString>) -> Div {
    div()
        .row()
        .flex_wrap()
        .items_center()
        .gap(px(SPACE_8_PX))
        .child(
            div()
                .w(px(DIM_110_PX))
                .text_size(px(TEXT_12_PX))
                .child(label.into()),
        )
}

/// A chip that applies `change` to panel `id`.
fn pick(
    key: String,
    label: impl Into<SharedString>,
    active: bool,
    id: &str,
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
    change: impl Fn(&mut HoverPanel) + Clone + 'static,
) -> gpui::Stateful<Div> {
    let id = id.to_string();
    key_target(chip(key, label, active, p), p)
        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| edit(cx, id.clone(), change.clone())))
}

/// A switch bound to one flag of panel `id`.
fn flag(
    key: String,
    label: &'static str,
    on: bool,
    id: &str,
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
    change: Edit,
) -> Div {
    let id = id.to_string();
    line(label).child(
        switch(SharedString::from(key), label, on, p)
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| edit(cx, id.clone(), change))),
    )
}

/// `label  −  value  +`.
fn stepper(
    key: &str,
    label: &'static str,
    value: String,
    id: &str,
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
    (less, more): (Edit, Edit),
) -> Div {
    let press = |suffix: &str, icon: &'static str, change: Edit| {
        let id = id.to_string();
        key_target(button(format!("{key}-{suffix}"), icon, "", false, p), p)
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| edit(cx, id.clone(), change)))
    };
    let minus = press("less", "minus", less);
    let plus = press("more", "plus", more);
    line(label)
        .child(minus)
        .child(
            div()
                .w(px(DIM_56_PX))
                .text_size(px(TEXT_12_PX))
                .child(value),
        )
        .child(plus)
}

fn step(value: f32, by: f32, (lo, hi): (f32, f32)) -> f32 {
    (value + by).clamp(lo, hi)
}

impl StudioView {
    pub(super) fn hover_panel_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Widgets on offer: the clock, then every enabled plugin with a card.
        let mut widgets: Vec<(String, String)> = {
            let registry = cx.global::<PluginRegistry>();
            registry
                .manifests()
                .filter(|m| offers_card(m) && registry.is_enabled(&m.id, &cfg.plugins))
                .map(|m| (m.id.clone(), m.display_name()))
                .collect()
        };
        widgets.sort_by_key(|(_, name)| name.to_lowercase());
        widgets.insert(0, (CLOCK_WIDGET.to_string(), t("Clock").to_string()));

        let mut list = div().row().flex_col().gap(px(SPACE_12_PX)).child(heading(
            t("Hover panels"),
            t("Panels that slide out when the pointer rests on a screen edge or corner."),
            p,
        ));
        for (id, panel) in &cfg.hover_panels {
            list = list.child(self.hover_panel_card(id, panel, &widgets, p, cx));
        }

        let room = cfg.hover_panels.len() < MAX_PANELS;
        let mut add = div().row().flex_wrap().gap(px(SPACE_8_PX));
        for preset in PanelPreset::ALL {
            let label = match preset {
                PanelPreset::Volume => t("Volume drawer"),
                PanelPreset::Controls => t("Control centre"),
                PanelPreset::Clock => t("Clock overlay"),
                PanelPreset::Dashboard => t("Dashboard"),
                PanelPreset::Session => t("Session drawer"),
                PanelPreset::Utilities => t("Utilities drawer"),
            };
            let key = format!("hover-add-{}", preset.id());
            add = add.child(
                key_target(button(key, "plus", label, false, p), p).on_click(cx.listener(
                    move |_, _: &ClickEvent, _, cx| {
                        if room {
                            update_config(cx, move |c| {
                                add_preset(&mut c.hover_panels, preset);
                            });
                        }
                    },
                )),
            );
        }
        list.child(add).into_any_element()
    }

    fn hover_panel_card(
        &mut self,
        id: &str,
        panel: &HoverPanel,
        widgets: &[(String, String)],
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> Div {
        let shown = panel.sanitized();
        let key = |name: &str| format!("hover-{id}-{name}");

        let remove_id = id.to_string();
        let header = div()
            .row()
            .items_center()
            .gap(px(SPACE_8_PX))
            .child(
                div()
                    .flex_1()
                    .text_size(px(TEXT_14_PX))
                    .child(id.to_string()),
            )
            .child(
                key_target(button(key("remove"), "trash", t("Remove"), false, p), p).on_click(
                    cx.listener(move |_, _: &ClickEvent, _, cx| {
                        let id = remove_id.clone();
                        update_config(cx, move |c| {
                            c.hover_panels.remove(&id);
                        });
                    }),
                ),
            );

        let mut edges = line(t("Edge"));
        for (i, (edge, label)) in EDGES.into_iter().enumerate() {
            edges = edges.child(pick(
                key(&format!("edge-{i}")),
                tr(label),
                panel.edge == edge,
                id,
                p,
                cx,
                move |panel| panel.edge = edge,
            ));
        }
        let mut looks = line(t("Look"));
        for (look, label, name) in [
            (PanelLook::Drawer, t("Drawer"), "drawer"),
            (PanelLook::Overlay, t("Overlay"), "overlay"),
        ] {
            looks = looks.child(pick(
                key(name),
                label,
                panel.look == look,
                id,
                p,
                cx,
                move |panel| panel.look = look,
            ));
        }
        let mut columns = line(t("Columns"));
        for (n, label, name) in [(1u8, "1", "cols-1"), (2, "2", "cols-2"), (3, "3", "cols-3")] {
            columns = columns.child(pick(
                key(name),
                label,
                panel.columns == n,
                id,
                p,
                cx,
                move |panel| panel.columns = n,
            ));
        }
        let mut shows = line(t("Widgets"));
        for (widget, name) in widgets {
            let on = panel.widgets.contains(widget);
            let widget = widget.clone();
            shows = shows.child(pick(
                key(&format!("widget-{widget}")),
                name.clone(),
                on,
                id,
                p,
                cx,
                move |panel| {
                    if panel.widgets.contains(&widget) {
                        panel.widgets.retain(|w| w != &widget);
                    } else if panel.widgets.len() < MAX_WIDGETS {
                        panel.widgets.push(widget.clone());
                    }
                },
            ));
        }

        card(p)
            .child(header)
            .child(flag(
                key("on"),
                t("Enabled"),
                panel.enabled,
                id,
                p,
                cx,
                |h| h.enabled = !h.enabled,
            ))
            .child(edges)
            .child(looks)
            .child(columns)
            .child(shows)
            .child(stepper(
                &key("width"),
                t("Width"),
                format!("{:.0}", shown.width),
                id,
                p,
                cx,
                (
                    |h| h.width = step(h.width, -SIZE_STEP, ranges::WIDTH),
                    |h| h.width = step(h.width, SIZE_STEP, ranges::WIDTH),
                ),
            ))
            .child(stepper(
                &key("height"),
                t("Height"),
                format!("{:.0}", shown.height),
                id,
                p,
                cx,
                (
                    |h| h.height = step(h.height, -SIZE_STEP, ranges::HEIGHT),
                    |h| h.height = step(h.height, SIZE_STEP, ranges::HEIGHT),
                ),
            ))
            .child(stepper(
                &key("margin"),
                t("Margin"),
                format!("{:.0}", shown.margin),
                id,
                p,
                cx,
                (
                    |h| h.margin = step(h.margin, -MARGIN_STEP, ranges::MARGIN),
                    |h| h.margin = step(h.margin, MARGIN_STEP, ranges::MARGIN),
                ),
            ))
            .child(stepper(
                &key("open"),
                t("Open delay"),
                format!("{} ms", shown.open_delay_ms),
                id,
                p,
                cx,
                (
                    |h| h.open_delay_ms = h.open_delay_ms.saturating_sub(DELAY_STEP_MS),
                    |h| {
                        h.open_delay_ms =
                            (h.open_delay_ms + DELAY_STEP_MS).min(ranges::OPEN_DELAY_MS.1)
                    },
                ),
            ))
            .child(stepper(
                &key("close"),
                t("Close delay"),
                format!("{} ms", shown.close_delay_ms),
                id,
                p,
                cx,
                (
                    |h| h.close_delay_ms = h.close_delay_ms.saturating_sub(DELAY_STEP_MS),
                    |h| {
                        h.close_delay_ms =
                            (h.close_delay_ms + DELAY_STEP_MS).min(ranges::CLOSE_DELAY_MS.1)
                    },
                ),
            ))
            .child(flag(
                key("keep"),
                t("Keep open"),
                panel.keep_open,
                id,
                p,
                cx,
                |h| h.keep_open = !h.keep_open,
            ))
            .child(flag(
                key("pin"),
                t("Click to pin"),
                panel.click_to_pin,
                id,
                p,
                cx,
                |h| h.click_to_pin = !h.click_to_pin,
            ))
    }
}
