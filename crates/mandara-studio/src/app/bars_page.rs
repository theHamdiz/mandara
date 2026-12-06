//! The bar, the side edges (side bars and the sidebar), panels and edge
//! actions in focused tabs.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use mandara_config::ShellConfig;
use mandara_config::bars::MAX_BARS;
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tr};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::compositor_page::{button, card, heading};
use super::{StudioView, page_tabs};
use crate::registry::{self, Section, bars::BarsTab};
use crate::tokens::*;

mod sidebars;

impl page_tabs::PageTab for BarsTab {
    fn slug(self) -> &'static str {
        BarsTab::slug(self)
    }
    fn label(self) -> String {
        tr(self.title())
    }
    fn icon(self) -> &'static str {
        BarsTab::icon(self)
    }
}

impl StudioView {
    /// Uses normal page navigation to open Bars, then selects the destination
    /// and starts its content at the top.
    pub fn show_bars_tab(&mut self, tab: BarsTab, cx: &mut Context<Self>) {
        // Choosing one of the page's own tabs (a deep link too) leaves a
        // plugin's tab.
        super::page_tabs::choose_plugin_tab("bars", None, cx);
        self.show(Section::Bars, cx);
        self.bars_tab = tab;
        sidebars::forget_scroll(cx);
        self.content_scroll
            .set_offset(gpui::point(px(0.0), px(0.0)));
        cx.notify();
    }

    /// Renders the selected tab's registry settings and, where applicable,
    /// its layout editor. All controls retain their existing config paths.
    pub(super) fn bars_page(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = self.bars_tab;
        let tabs = page_tabs::bar(
            "bars-tabs",
            &BarsTab::ALL,
            tab,
            p,
            |view, tab, _, _, cx| view.show_bars_tab(tab, cx),
            window,
            cx,
        );
        if let Some(body) = page_tabs::plugin_body(
            "bars-tabs",
            super::grid::PageMetrics::of(window, cx).column_w,
            p,
            window,
            cx,
        ) {
            return div()
                .row()
                .flex_col()
                .gap(px(SPACE_22_PX))
                .child(tabs)
                .child(body)
                .into_any_element();
        }
        let body = match tab {
            BarsTab::Bar => {
                let view = self.view_config(cfg);
                let manager = self.bar_manager(cfg, p, cx);
                let rows = self.rows(
                    registry::in_section(Section::Bars)
                        .filter(|setting| BarsTab::for_path(setting.path) == Some(tab)),
                    &view,
                    p,
                    cx,
                );
                let designer = self.bar_designer(&view, p, window, cx);
                let displays =
                    self.displays_link(mandara_config::outputs::SurfaceKind::Bar, cfg, p, cx);
                div()
                    .row()
                    .flex_col()
                    .gap(px(SPACE_26_PX))
                    .child(manager)
                    .child(designer)
                    .child(rows)
                    .child(displays)
                    .into_any_element()
            }
            BarsTab::Sidebars => self.sidebars_tab(cfg, p, window, cx),
            BarsTab::Panels | BarsTab::Edges => self.rows(
                registry::in_section(Section::Bars)
                    .filter(|setting| BarsTab::for_path(setting.path) == Some(tab)),
                cfg,
                p,
                cx,
            ),
        };
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_22_PX))
            .child(tabs)
            .child(body)
            .into_any_element()
    }

    /// Every bar, in order: select one (the settings below apply to it),
    /// switch it off, reorder it, or add / duplicate / remove one.
    fn bar_manager(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut list = div().row().flex_col().gap(px(SPACE_6_PX));
        for (n, (id, bar)) in cfg.bars.in_order().enumerate() {
            let id = id.to_string();
            let selected = self.selected_bar.as_deref() == Some(id.as_str());
            let count = bar.left.len() + bar.center.len() + bar.right.len();
            let name = if bar.name.trim().is_empty() {
                id.clone()
            } else {
                bar.name.clone()
            };
            let detail = format!(
                "{} · {} {}",
                tr(bar.position.display_name()),
                count,
                t("items")
            );
            let toggle = button(
                format!("bar-toggle-{id}"),
                if bar.enabled { "check" } else { "minus" },
                if bar.enabled { t("On") } else { t("Off") },
                false,
                p,
            )
            .on_click(cx.listener({
                let id = id.clone();
                move |_, _: &ClickEvent, _, cx| {
                    update_config(cx, |c| {
                        if let Some(bar) = c.bars.get_mut(&id) {
                            bar.enabled = !bar.enabled;
                        }
                    });
                }
            }));
            let mut actions = div().row().items_center().gap(px(SPACE_4_PX));
            if n > 0 {
                actions = actions.child(
                    button(format!("bar-up-{id}"), "arrow-up", t("Up"), false, p).on_click(
                        cx.listener({
                            let id = id.clone();
                            move |_, _: &ClickEvent, _, cx| {
                                update_config(cx, |c| {
                                    c.bars.reorder(&id, n.saturating_sub(1));
                                });
                            }
                        }),
                    ),
                );
            }
            if n + 1 < cfg.bars.order.len() {
                actions = actions.child(
                    button(format!("bar-down-{id}"), "arrow-down", t("Down"), false, p).on_click(
                        cx.listener({
                            let id = id.clone();
                            move |_, _: &ClickEvent, _, cx| {
                                update_config(cx, |c| {
                                    c.bars.reorder(&id, n + 1);
                                });
                            }
                        }),
                    ),
                );
            }
            if cfg.bars.bars.len() > 1 {
                actions = actions.child(
                    button(format!("bar-remove-{id}"), "close", t("Remove"), false, p).on_click(
                        cx.listener({
                            let id = id.clone();
                            move |this, _: &ClickEvent, _, cx| {
                                update_config(cx, |c| {
                                    c.bars.remove(&id);
                                });
                                if this.selected_bar.as_deref() == Some(id.as_str()) {
                                    this.selected_bar = None;
                                }
                                cx.notify();
                            }
                        }),
                    ),
                );
            }
            let select_id = id.clone();
            let row = div()
                .id(("bars-manager", n))
                .row()
                .items_center()
                .gap(px(SPACE_8_PX))
                .p(px(SPACE_8_PX))
                .rounded(px(RADIUS_12_PX))
                .bg(if selected {
                    p.surface_container_high.hsla()
                } else {
                    p.surface_container.hsla()
                })
                .when(selected, |el| el.border_1().border_color(p.primary.hsla()))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.selected_bar = Some(select_id.clone());
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .row()
                        .flex_col()
                        .gap(px(SPACE_3_PX))
                        .child(
                            div()
                                .text_size(px(TEXT_13_PX))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_11_PX))
                                .text_color(p.on_surface_variant.hsla())
                                .child(detail),
                        ),
                )
                .child(toggle)
                .child(actions);
            list = list.child(row);
        }
        let at_cap = cfg.bars.bars.len() >= MAX_BARS;
        let mut add = button("bars-add", "plus", t("Add bar"), true, p);
        if !at_cap {
            add = add.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                let count = mandara_ui::state::config(cx).read(cx).get().bars.bars.len();
                let id = mandara_ui::state::config(cx).read(cx).get().bars.next_id();
                let mut bar = mandara_config::BarConfig::default();
                bar.name = format!("{} {}", t("Bar"), count + 1);
                bar.position = this.free_bar_edge(cx);
                update_config(cx, move |c| {
                    c.bars.add(bar, None);
                });
                this.selected_bar = Some(id);
                cx.notify();
            }));
        }
        let mut duplicate = button("bars-duplicate", "copy", t("Duplicate"), false, p);
        if !at_cap && self.selected_bar.is_some() {
            duplicate = duplicate.on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                if let Some(id) = this.selected_bar.clone() {
                    let new_id = mandara_ui::state::config(cx).read(cx).get().bars.next_id();
                    update_config(cx, move |c| {
                        c.bars.duplicate(&id);
                    });
                    this.selected_bar = Some(new_id);
                }
                cx.notify();
            }));
        }
        card(p)
            .p(px(SPACE_12_PX))
            .gap(px(SPACE_10_PX))
            .child(heading(t("Bars"), t("Add, select, reorder or switch a bar off. The settings below apply to the selected bar."), p))
            .child(list)
            .child(div().row().gap(px(SPACE_6_PX)).child(add).child(duplicate))
            .into_any_element()
    }

    /// The first edge without a bar (Add starts there).
    fn free_bar_edge(&self, cx: &Context<Self>) -> mandara_config::BarPosition {
        use mandara_config::BarPosition;
        let cfg = mandara_ui::state::config(cx).read(cx).get();
        [
            BarPosition::Top,
            BarPosition::Bottom,
            BarPosition::Left,
            BarPosition::Right,
        ]
        .into_iter()
        .find(|edge| !cfg.bars.in_order().any(|(_, bar)| bar.position == *edge))
        .unwrap_or(BarPosition::Top)
    }

    #[allow(dead_code)]
    fn bar_count(&self, cx: &Context<Self>) -> usize {
        mandara_ui::state::config(cx).read(cx).get().bars.bars.len()
    }
}
