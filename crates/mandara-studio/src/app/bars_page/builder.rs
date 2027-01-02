//! Studio → Bars → Items: the bar builder. One card holds the bars (add,
//! pick, reorder), a drawing of the screen with the picked bar and its items
//! on it, the bar's name, edge and actions, its zones as lists, and links to
//! the tabs with the rest of its settings.
//!
//! The drawing and the lists are the same items: both can be dragged, dropped
//! on and clicked, and every edit writes the config, so the live bar follows.

use mandara_ui::components::glass::Lit as _;
use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Stateful,
    StatefulInteractiveElement, Styled, StyledImage as _, Window, div, img, prelude::FluentBuilder as _, px,
};
use mandara_config::bars::MAX_BARS;
use mandara_config::{BarConfig, BarLayout, BarPosition, ShellConfig};
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf, tk, tr};
use mandara_plugins::PluginRegistry;
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::bidi::Bidi as _;
use mandara_ui::icons::icon;

use super::super::compositor_page::{card_radius, tip};
use super::super::designer::{DragChip, Lane, place};
use super::super::plugin_pool::{Menu, MenuFor, zone_title};
use super::super::{StudioView, grouped, keyboard};
use super::{ManagerAct, bar_name};
use crate::registry::{self, bars::BarsTab};
use crate::tokens::*;

/// The drawing's height under a lying bar, and beside a standing one.
const STAGE_LYING_H_PX: f32 = 148.0;
const STAGE_STANDING_H_PX: f32 = 340.0;
/// An item on the drawn bar: as big as the bar's real items while they fit.
const ITEM_MAX_PX: f32 = 24.0;
const ITEM_MIN_PX: f32 = 11.0;
const ITEM_GAP_PX: f32 = 4.0;
/// The glyph inside an item's square.
const ITEM_GLYPH_SHARE: f32 = 0.62;
/// The drawn bar's padding around its items, and what it keeps from the
/// screen's edge when it floats.
const BAR_PAD_PX: f32 = 5.0;
const BAR_FLOAT_PX: f32 = 8.0;
/// The share of the edge the drawn notch leaves free at each end.
const NOTCH_INSET: f32 = 0.08;
/// The other bars: slim strips at their edges.
const GHOST_PX: f32 = 7.0;
const GHOST_INSET_PX: f32 = 10.0;
const GHOST_GAP_PX: f32 = 4.0;
/// The little screens of the bar chips and of the edge picker.
const GLYPH_W_PX: f32 = 18.0;
const GLYPH_H_PX: f32 = 13.0;
const GLYPH_BAR_PX: f32 = 3.0;
const CHIP_H_PX: f32 = 34.0;
const TOOL_PX: f32 = 32.0;
const NAME_W_PX: f32 = 220.0;
/// Between a label and its line, and between tight buttons.
const GAP_2_PX: f32 = 2.0;
/// Widest a bar's name grows on its chip.
const CHIP_NAME_MAX_W_PX: f32 = 150.0;

/// What is on the drawn bar, besides the zones' own ends.
const ZONES: [Lane; 3] = [Lane::Left, Lane::Center, Lane::Right];
/// Every edge, in the order the picker shows them.
const EDGES: [BarPosition; 4] = [BarPosition::Top, BarPosition::Bottom, BarPosition::Left, BarPosition::Right];
/// The tabs with the rest of a bar's settings.
const MORE: [BarsTab; 4] = [BarsTab::Presets, BarsTab::Layout, BarsTab::Look, BarsTab::Behaviour];

/// A bar's chip while it is dragged to another place in the order.
#[derive(Clone)]
struct DragBar {
    id: String,
    name: SharedString,
    bg: Color,
    fg: Color,
}

impl Render for DragBar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(CHIP_H_PX))
            .px(px(SPACE_12_PX))
            .rounded(px(RADIUS_10_PX))
            .row()
            .items_center()
            .bg(self.bg.hsla())
            .text_color(self.fg.hsla())
            .text_size(px(TEXT_12_5_PX))
            .font_weight(FontWeight::MEDIUM)
            .child(self.name.clone())
    }
}

/// How the drawn bar holds its zones.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Body {
    /// One strip from end to end of its edge.
    Strip,
    /// A piece per zone.
    Pieces,
    /// One piece around everything, in the middle.
    Island,
}

fn body_of(layout: BarLayout) -> Body {
    match layout {
        BarLayout::MinimalEdge | BarLayout::Hairline | BarLayout::Notch => Body::Strip,
        BarLayout::FloatingPills => Body::Pieces,
        BarLayout::ContiguousIsland | BarLayout::Micro => Body::Island,
    }
}

/// The size of an item's square, so `zones` items (and an empty zone's place)
/// fit along `length`.
fn item_px(zones: [usize; 3], length: f32) -> f32 {
    let slots: usize = zones.iter().map(|n| n.max(&1)).sum();
    let gaps = slots as f32 * ITEM_GAP_PX + zones.len() as f32 * 2.0 * BAR_PAD_PX;
    ((length - 2.0 * BAR_FLOAT_PX - gaps) / slots as f32).clamp(ITEM_MIN_PX, ITEM_MAX_PX).floor()
}

/// A tiny screen with a bar on its `edge`.
fn edge_glyph(edge: BarPosition, ink: Color) -> Div {
    let bar = div().absolute().rounded_full().bg(ink.hsla());
    let (length, across) = (px(GLYPH_W_PX - 2.0 * GLYPH_BAR_PX), px(GLYPH_H_PX - 2.0 * GLYPH_BAR_PX));
    let (near, along) = (px(BORDER_1_PX), px(GLYPH_BAR_PX - BORDER_1_PX));
    let bar = match edge {
        BarPosition::Top => bar.top(near).left(along).w(length).h(px(GLYPH_BAR_PX)),
        BarPosition::Bottom => bar.bottom(near).left(along).w(length).h(px(GLYPH_BAR_PX)),
        BarPosition::Left => bar.left(near).top(along).h(across).w(px(GLYPH_BAR_PX)),
        BarPosition::Right => bar.right(near).top(along).h(across).w(px(GLYPH_BAR_PX)),
    };
    div()
        .relative()
        .flex_none()
        .w(px(GLYPH_W_PX))
        .h(px(GLYPH_H_PX))
        .rounded(px(RADIUS_4_PX))
        .border_1()
        .border_color(ink.with_alpha(ALPHA_60).hsla())
        .child(bar)
}

/// A square button with only a glyph, named by its tooltip.
fn tool(id: &'static str, glyph: &'static str, label: &'static str, p: &MandaraPalette) -> Stateful<Div> {
    keyboard::key_target(div().id(id), p)
        .size(px(TOOL_PX))
        .flex_none()
        .rounded(px(RADIUS_8_PX))
        .row()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .role(gpui::Role::Button)
        .aria_label(t(label))
        .tooltip(tip(t(label), p))
        .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_8).hsla()))
        .lit_button(TOOL_PX)
        .child(icon(glyph, ICON_15_PX, p.on_surface_variant))
}

impl StudioView {
    /// The builder: `cfg` as the desktop has it, `view` with the picked bar
    /// in front.
    pub(super) fn bar_builder(&mut self, cfg: &ShellConfig, view: &ShellConfig, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(picked) = self.selected_bar.clone().filter(|id| cfg.bars.get(id).is_some()).or_else(|| cfg.bars.primary_id().map(str::to_string)) else {
            return div().into_any_element();
        };
        let line = grouped::hairline(p);
        let pad = px(SPACE_14_PX);
        let bars = self.bar_chips(cfg, &picked, p, cx);
        let stage = self.bar_stage(cfg, view, &picked, p, cx);
        let tools = self.bar_tools(cfg, view, &picked, p, cx);
        let zones = self.bar_zones(view, p, window, cx);
        let more = self.bar_links(view, p, cx);
        div()
            .w_full()
            .rounded(px(card_radius()))
            .bg(p.surface_container.hsla())
            .row()
            .flex_col()
            .child(div().p(pad).child(bars))
            .child(div().px(pad).child(stage))
            .child(div().p(pad).child(tools))
            .child(div().border_t_1().border_color(line).child(zones))
            .child(div().border_t_1().border_color(line).child(more))
            .into_any_element()
    }

    /// Every bar as a chip (its edge, its name), then Add. Drag one to change
    /// the order.
    fn bar_chips(&mut self, cfg: &ShellConfig, picked: &str, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut row = div().row().flex_wrap().items_center().gap(px(SPACE_6_PX));
        for (n, (id, bar)) in cfg.bars.in_order().enumerate() {
            let on = id == picked;
            let ink = if on { p.primary } else { p.on_surface_variant };
            let name: SharedString = bar_name(id, bar).into();
            let act = ManagerAct::Select(id.to_string());
            let drag = DragBar { id: id.to_string(), name: name.clone(), bg: p.primary, fg: p.on_primary };
            let own = id.to_string();
            row = row.child(
                keyboard::key_target(div().id(SharedString::from(format!("bar-{id}"))), p)
                    .h(px(CHIP_H_PX))
                    .px(px(SPACE_12_PX))
                    .rounded(px(RADIUS_10_PX))
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .cursor_pointer()
                    .role(gpui::Role::Tab)
                    .aria_selected(on)
                    .aria_label(name.clone())
                    .when(on, |el| el.bg(p.primary.with_alpha(ALPHA_14).hsla()))
                    .when(!on, |el| el.hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_6).hsla())))
                    .lit_button(CHIP_H_PX)
                    .child(edge_glyph(bar.position, ink))
                    .child(
                        div()
                            .max_w(px(CHIP_NAME_MAX_W_PX))
                            .truncate()
                            .text_size(px(TEXT_13_PX))
                            .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                            .text_color(if on { p.on_surface.hsla() } else { p.on_surface_variant.hsla() })
                            .child(name),
                    )
                    .when(!bar.enabled, |el| el.child(div().text_size(px(TEXT_11_PX)).text_color(p.on_surface_variant.with_alpha(ALPHA_70).hsla()).child(t("Off"))))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.bar_manager_act(act.clone(), cx)))
                    .on_drag(drag, |bar, _, _, cx| cx.new(|_| bar.clone()))
                    .drag_over::<DragBar>(|s, _, _, _| s.bg(gpui::rgba(DROP_FILL)))
                    .on_drop(cx.listener(move |this, bar: &DragBar, _, cx| {
                        if bar.id != own {
                            this.bar_manager_act(ManagerAct::Reorder { id: bar.id.clone(), to: n }, cx);
                        }
                    })),
            );
        }
        let full = cfg.bars.bars.len() >= MAX_BARS;
        row.child(
            keyboard::key_target(div().id("bars-add"), p)
                .h(px(CHIP_H_PX))
                .px(px(SPACE_12_PX))
                .rounded(px(RADIUS_10_PX))
                .row()
                .items_center()
                .gap(px(SPACE_6_PX))
                .role(gpui::Role::Button)
                .text_size(px(TEXT_13_PX))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.primary.hsla())
                .when(full, |el| el.opacity(ALPHA_45).tooltip(tip(tf("Mandara shows up to {count} bars", &[("count", &MAX_BARS)]), p)))
                .when(!full, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(p.primary.with_alpha(ALPHA_10).hsla()))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.bar_manager_act(ManagerAct::Add, cx)))
                })
                .child(icon("plus", ICON_13_PX, p.primary))
                .child(t("Add bar")),
        )
        .into_any_element()
    }

    /// The screen, with the picked bar on its edge and the others beside it.
    fn bar_stage(&mut self, cfg: &ShellConfig, view: &ShellConfig, picked: &str, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let bar = view.bar();
        let layout = bar.effective_layout();
        let standing = bar.position.is_vertical();
        let (w, h) = (self.page.column_w - 2.0 * SPACE_14_PX, if standing { STAGE_STANDING_H_PX } else { STAGE_LYING_H_PX });
        let item = item_px([bar.left.len(), bar.center.len(), bar.right.len()], if standing { h } else { w });
        let thumb = self.wallpaper_thumb_now(cfg, cx);
        let mut stage = div()
            .relative()
            .w_full()
            .h(px(h))
            .rounded(px(RADIUS_14_PX))
            .overflow_hidden()
            .bg(mandara_core::oklab_gradient(STAGE_SKY_DEG, p.surface_dim, p.surface_dim.mix(p.primary, ALPHA_14)))
            .children(thumb.map(|wall| img(wall).absolute().top_0().left_0().size_full().rounded(px(RADIUS_14_PX)).object_fit(gpui::ObjectFit::Cover)));
        // Past the picked bar where they share its edge.
        let depth = item + 2.0 * BAR_PAD_PX + if layout.is_attached() && !bar.floating_frame { 0.0 } else { BAR_FLOAT_PX };
        let mut taken = [0_u8; EDGES.len()];
        for (id, other) in cfg.bars.in_order().filter(|(id, _)| *id != picked) {
            let at = EDGES.iter().position(|e| *e == other.position).unwrap_or_default();
            let start = if other.position == bar.position { depth + GHOST_GAP_PX } else { GHOST_GAP_PX };
            let away = px(start + f32::from(taken[at]) * (GHOST_PX + GHOST_GAP_PX));
            taken[at] = taken[at].saturating_add(1);
            stage = stage.child(self.ghost_bar(id, other, away, p, cx));
        }
        stage.child(self.drawn_bar(view, bar, item, p, cx)).into_any_element()
    }

    /// Another bar: a slim strip on its edge that picks it.
    fn ghost_bar(&self, id: &str, bar: &BarConfig, away: gpui::Pixels, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let act = ManagerAct::Select(id.to_string());
        let strip = div()
            .id(SharedString::from(format!("bar-ghost-{id}")))
            .absolute()
            .rounded_full()
            .cursor_pointer()
            .bg(mandara_ui::shell::frame_color(p).with_alpha(if bar.enabled { ALPHA_70 } else { ALPHA_30 }).hsla())
            .hover(|s| s.bg(p.primary.hsla()))
            .tooltip(tip(bar_name(id, bar), p))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.bar_manager_act(act.clone(), cx)));
        let inset = px(GHOST_INSET_PX);
        match bar.position {
            BarPosition::Top => strip.top(away).left(inset).right(inset).h(px(GHOST_PX)),
            BarPosition::Bottom => strip.bottom(away).left(inset).right(inset).h(px(GHOST_PX)),
            BarPosition::Left => strip.left(away).top(inset).bottom(inset).w(px(GHOST_PX)),
            BarPosition::Right => strip.right(away).top(inset).bottom(inset).w(px(GHOST_PX)),
        }
        .into_any_element()
    }

    /// The picked bar with its items, in the shape of its style.
    fn drawn_bar(&self, cfg: &ShellConfig, bar: &BarConfig, item: f32, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let standing = bar.position.is_vertical();
        let layout = bar.effective_layout();
        let body = body_of(layout);
        let flush = layout.is_attached() && !bar.floating_frame;
        let fill = mandara_ui::shell::frame_color(p).with_alpha(bar.opacity.clamp(ALPHA_30, 1.0)).hsla();
        let thick = px(item + 2.0 * BAR_PAD_PX);
        let round = px(bar.corner_radius.min(item / 2.0 + BAR_PAD_PX));
        let piece = |el: Div| el.bg(fill).rounded(round).px(px(SPACE_3_PX)).py(px(SPACE_3_PX));
        let zones = [(Lane::Left, &bar.left), (Lane::Center, &bar.center), (Lane::Right, &bar.right)].map(|(lane, ids)| {
            let zone = self.drawn_zone(cfg, lane, ids, item, standing, p, cx);
            if body == Body::Pieces { piece(div()).child(zone).into_any_element() } else { zone }
        });
        let [start, middle, end] = zones;
        let along = |el: Div| if standing { el.row().flex_col() } else { el.row() };
        let ends = if body == Body::Island {
            piece(along(div())).items_center().gap(px(ITEM_GAP_PX)).child(start).child(middle).child(end)
        } else {
            // The middle group stays in the middle whatever the ends hold.
            along(div())
                .size_full()
                .items_center()
                .child(along(div().flex_1()).justify_start().child(start))
                .child(div().flex_none().child(middle))
                .child(along(div().flex_1()).justify_end().child(end))
        };
        let off = px(if flush { 0.0 } else { BAR_FLOAT_PX });
        let frame = along(div().absolute())
            .items_center()
            .when(body == Body::Island, |el| el.justify_center())
            .when(!bar.enabled, |el| el.opacity(ALPHA_45));
        let frame = match bar.position {
            BarPosition::Top => frame.top(off).left(off).right(off).h(thick),
            BarPosition::Bottom => frame.bottom(off).left(off).right(off).h(thick),
            BarPosition::Left => frame.left(off).top(off).bottom(off).w(thick),
            BarPosition::Right => frame.right(off).top(off).bottom(off).w(thick),
        };
        if body != Body::Strip {
            return frame.child(ends).into_any_element();
        }
        let strip = div().size_full().px(px(if standing { 0.0 } else { BAR_PAD_PX })).py(px(if standing { BAR_PAD_PX } else { 0.0 })).bg(fill).child(ends);
        let strip = if layout == BarLayout::Notch {
            let inset = gpui::relative(NOTCH_INSET);
            let frame = if standing { frame.py(inset) } else { frame.px(inset) };
            let strip = match bar.position {
                BarPosition::Top => strip.rounded_b(round),
                BarPosition::Bottom => strip.rounded_t(round),
                BarPosition::Left => strip.rounded_r(round),
                BarPosition::Right => strip.rounded_l(round),
            };
            return frame.child(strip).into_any_element();
        } else if flush {
            strip
        } else {
            strip.rounded(round)
        };
        frame.child(strip).into_any_element()
    }

    /// One zone of the drawn bar: its items, or the place for the first.
    fn drawn_zone(&self, cfg: &ShellConfig, lane: Lane, ids: &[String], item: f32, standing: bool, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let len = ids.len();
        let items: Vec<AnyElement> = ids.iter().enumerate().map(|(i, id)| self.drawn_item(cfg, lane, i, len, id, item, p, cx)).collect();
        div()
            .id(SharedString::from(format!("stage-{lane:?}")))
            .row()
            .when(standing, |el| el.flex_col())
            .items_center()
            .gap(px(ITEM_GAP_PX))
            .rounded(px(RADIUS_8_PX))
            .drag_over::<DragChip>(|s, _, _, _| s.bg(gpui::rgba(DROP_FILL)))
            .on_drop(move |chip: &DragChip, _, cx| place(&chip.id, chip.from, lane, None, cx))
            .children(items)
            .when(len == 0, |el| {
                el.tooltip(tip(tr(zone_title(lane, standing)), p)).child(
                    div()
                        .size(px(item))
                        .rounded(px(RADIUS_6_PX))
                        .border_1()
                        .border_dashed()
                        .border_color(p.on_surface.with_alpha(ALPHA_35).hsla()),
                )
            })
            .into_any_element()
    }

    /// One item on the drawn bar. Drag it, drop another before it, or click it
    /// for its menu.
    fn drawn_item(&self, cfg: &ShellConfig, lane: Lane, index: usize, len: usize, id: &str, item: f32, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let registry = cx.global::<PluginRegistry>();
        let shows = registry.is_enabled(id, &cfg.plugins) && !lane.hides(cfg, id);
        let name = registry.manifest(id).map_or_else(|| id.to_string(), |m| m.display_name());
        let glyph = super::item_icon(id, cx);
        let drag = DragChip::new(id.to_string(), lane, name.clone().into(), glyph, p.primary, p.on_primary);
        let (menu_id, menu_name, own) = (id.to_string(), name.clone(), id.to_string());
        div()
            .id(SharedString::from(format!("stage-{lane:?}-{id}")))
            .size(px(item))
            .flex_none()
            .rounded(px(RADIUS_6_PX))
            .row()
            .items_center()
            .justify_center()
            .cursor_grab()
            .when(!shows, |el| el.opacity(ALPHA_30))
            .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_14).hsla()))
            .tooltip(tip(name, p))
            .child(icon(glyph, item * ITEM_GLYPH_SHARE, p.on_surface))
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                let at = e.position();
                this.open_plugin_menu(Menu { id: menu_id.clone(), name: menu_name.clone(), from: lane, kind: MenuFor::Zone { index, len }, at: (f32::from(at.x), f32::from(at.y)) }, cx);
            }))
            .on_drag(drag, |chip, _, _, cx| cx.new(|_| chip.clone()))
            .drag_over::<DragChip>(|s, _, _, _| s.bg(gpui::rgba(DROP_FILL_STRONG)))
            .on_drop(move |chip: &DragChip, _, cx| {
                cx.stop_propagation();
                if chip.id != own {
                    place(&chip.id, chip.from, lane, Some(index), cx);
                }
            })
            .into_any_element()
    }

    /// The picked bar's name, edge and switch, and what can be done with it.
    fn bar_tools(&mut self, cfg: &ShellConfig, view: &ShellConfig, picked: &str, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let bar = view.bar();
        let (count, at) = (cfg.bars.bars.len(), cfg.bars.order.iter().position(|id| id == picked).unwrap_or_default());
        let own = picked.to_string();
        let name = self.list_field(
            format!("bar-name-{picked}"),
            &bar.name,
            t("Bar name"),
            Rc::new(move |c, v| {
                if let Some(bar) = c.bars.get_mut(&own) {
                    bar.name = v.trim().to_string();
                }
            }),
            cx,
        );
        let mut edges = div().flex_none().p(px(SPACE_3_PX)).rounded(px(RADIUS_10_PX)).bg(p.on_surface.with_alpha(ALPHA_6).hsla()).ltr_row().gap(px(GAP_2_PX));
        for edge in EDGES {
            let on = bar.position == edge;
            edges = edges.child(
                keyboard::key_target(div().id(SharedString::from(format!("bar-edge-{edge:?}"))), p)
                    .w(px(DIM_36_PX))
                    .h(px(DIM_28_PX))
                    .rounded(px(RADIUS_8_PX))
                    .row()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .role(gpui::Role::RadioButton)
                    .aria_selected(on)
                    .aria_label(tr(edge.display_name()))
                    .tooltip(tip(tr(edge.display_name()), p))
                    .when(on, |el| el.bg(p.primary.hsla()))
                    .when(!on, |el| el.hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_8).hsla())))
                    .lit_button(DIM_28_PX)
                    .child(edge_glyph(edge, if on { p.on_primary } else { p.on_surface_variant }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let (Some(setting), Ok(value)) = (registry::by_path("/bar/position"), serde_json::to_value(edge)) {
                            this.apply(setting, value, cx);
                        }
                    })),
            );
        }
        let act = |act: ManagerAct| cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| this.bar_manager_act(act.clone(), cx));
        let shown = keyboard::switch("bar-shown", t("Show this bar"), bar.enabled, p).on_click(act(ManagerAct::Toggle(picked.to_string())));
        let mut actions = div().row().flex_none().items_center().gap(px(GAP_2_PX));
        if at > 0 {
            actions = actions.child(tool("bar-earlier", "arrow-up", tk("Move earlier"), p).on_click(act(ManagerAct::Reorder { id: picked.to_string(), to: at - 1 })));
        }
        if at + 1 < count {
            actions = actions.child(tool("bar-later", "arrow-down", tk("Move later"), p).on_click(act(ManagerAct::Reorder { id: picked.to_string(), to: at + 1 })));
        }
        if count < MAX_BARS {
            actions = actions.child(tool("bars-duplicate", "copy", tk("Duplicate"), p).on_click(act(ManagerAct::Duplicate)));
        }
        if count > 1 {
            actions = actions.child(tool("bar-remove", "trash", tk("Remove"), p).on_click(act(ManagerAct::Remove(picked.to_string()))));
        }
        div()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_12_PX))
            .child(div().w(px(NAME_W_PX)).child(name))
            .child(edges)
            .child(div().flex_1())
            .child(actions)
            .child(shown)
            .into_any_element()
    }

    /// The zones as lists, side by side where they fit.
    fn bar_zones(&mut self, view: &ShellConfig, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scale = window.scale_factor();
        let bar = view.bar();
        let standing = bar.position.is_vertical();
        let beside = self.page.column_w >= ZONES.len() as f32 * ZONE_COLUMN_MIN_W_PX;
        let line = grouped::hairline(p);
        let mut zones = div().row().when(!beside, |el| el.flex_col());
        for (n, lane) in ZONES.into_iter().enumerate() {
            let ids = match lane {
                Lane::Left => &bar.left,
                Lane::Center => &bar.center,
                _ => &bar.right,
            };
            let list = self.lane(lane, zone_title(lane, standing), ids, view, false, scale, p, cx);
            zones = zones.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .row()
                    .flex_col()
                    .p(px(SPACE_8_PX))
                    .border_color(line)
                    .when(n > 0 && beside, |el| if mandara_ui::bidi::rtl() { el.border_r_1() } else { el.border_l_1() })
                    .when(n > 0 && !beside, |el| el.border_t_1())
                    .child(list),
            );
        }
        zones.into_any_element()
    }

    /// The way to the bar's other settings, each with what it is set to.
    fn bar_links(&mut self, view: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let bar = view.bar();
        let value = |path: &str| {
            let setting = registry::by_path(path)?;
            let registry::Control::Choice(choices) = setting.control else { return None };
            let now = registry::get(view, setting);
            choices.iter().find(|(raw, _)| registry::choice_value(raw) == now).map(|(_, label)| tr(label))
        };
        let preset = self.designer.preset_selection.name(view).map_or_else(|| t("Your own").to_string(), tr);
        let beside = self.page.column_w >= MORE.len() as f32 * LINK_MIN_W_PX;
        let line = grouped::hairline(p);
        let mut row = div().row().when(!beside, |el| el.flex_col());
        for (n, tab) in MORE.into_iter().enumerate() {
            let now = match tab {
                BarsTab::Presets => preset.clone(),
                BarsTab::Layout => value("/bar/layout").unwrap_or_default(),
                BarsTab::Look => tf("Opacity {percent}%", &[("percent", &(bar.opacity * 100.0).round())]),
                _ => tf("Auto-hide: {when}", &[("when", &value("/bar/auto_hide/mode").unwrap_or_default())]),
            };
            row = row.child(
                keyboard::key_target(div().id(tab.slug()), p)
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(SPACE_14_PX))
                    .py(px(SPACE_12_PX))
                    .row()
                    .items_center()
                    .gap(px(SPACE_10_PX))
                    .cursor_pointer()
                    .role(gpui::Role::Link)
                    .border_color(line)
                    .when(n > 0 && beside, |el| if mandara_ui::bidi::rtl() { el.border_r_1() } else { el.border_l_1() })
                    .when(n > 0 && !beside, |el| el.border_t_1())
                    // The card's own corners.
                    .when(beside && n == 0, |el| if mandara_ui::bidi::rtl() { el.rounded_br(px(card_radius())) } else { el.rounded_bl(px(card_radius())) })
                    .when(beside && n + 1 == MORE.len(), |el| if mandara_ui::bidi::rtl() { el.rounded_bl(px(card_radius())) } else { el.rounded_br(px(card_radius())) })
                    .when(!beside && n + 1 == MORE.len(), |el| el.rounded_b(px(card_radius())))
                    .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_5).hsla()))
                    .child(icon(tab.icon(), ICON_16_PX, p.on_surface_variant))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .row()
                            .flex_col()
                            .gap(px(GAP_2_PX))
                            .child(div().truncate().text_size(px(TEXT_13_PX)).font_weight(FontWeight::MEDIUM).child(t(tab.title())))
                            .child(div().truncate().text_size(px(TEXT_11_5_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(now))),
                    )
                    .child(icon(if mandara_ui::bidi::rtl() { "chevron-left" } else { "chevron-right" }, ICON_12_PX, p.on_surface_variant))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show_bars_tab(tab, cx))),
            );
        }
        row.into_any_element()
    }
}

/// Narrowest a zone's column and a link get side by side.
const ZONE_COLUMN_MIN_W_PX: f32 = 216.0;
const LINK_MIN_W_PX: f32 = 168.0;
/// The drawn screen's sky without a wallpaper.
const STAGE_SKY_DEG: f32 = 160.0;
/// Where a dragged item or bar would land.
const DROP_FILL: u32 = 0x6aa0_ff44;
const DROP_FILL_STRONG: u32 = 0x6aa0_ff88;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_fit_the_drawn_bar_and_never_outgrow_the_real_ones() {
        assert_eq!(item_px([3, 2, 10], 720.0), ITEM_MAX_PX);
        for (zones, length) in [([3, 2, 10], 440.0), ([12, 4, 14], 720.0), ([5, 3, 9], 340.0)] {
            let item = item_px(zones, length);
            let slots: usize = zones.iter().sum();
            assert!((ITEM_MIN_PX..=ITEM_MAX_PX).contains(&item));
            assert!(slots as f32 * (item + ITEM_GAP_PX) <= length, "{zones:?} in {length}: {item}");
        }
        assert_eq!(item_px([0, 0, 0], 700.0), ITEM_MAX_PX, "an empty bar keeps a place per zone");
    }

    #[test]
    fn every_style_has_its_drawing() {
        assert_eq!(BarLayout::ALL.map(body_of), [Body::Strip, Body::Pieces, Body::Island, Body::Strip, Body::Island, Body::Strip]);
    }

    #[test]
    fn the_links_lead_to_the_other_tabs_of_a_bar() {
        assert!(MORE.iter().all(|tab| tab.of_selected_bar() && *tab != BarsTab::Items));
        assert_eq!(MORE.len() + 1, BarsTab::ALL.iter().filter(|t| t.of_selected_bar()).count());
        assert!(registry::by_path("/bar/position").is_some() && registry::by_path("/bar/layout").is_some() && registry::by_path("/bar/auto_hide/mode").is_some());
    }
}
