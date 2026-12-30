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

use super::compositor_page::{button, card, chip, heading};
use super::{StudioView, page_tabs};
use crate::registry::{self, Section, bars::BarsTab};
use crate::tokens::*;

mod menus;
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

/// A bar-manager control: pointer and keyboard run the same action.
#[derive(Clone)]
enum ManagerAct {
    Select(String),
    Toggle(String),
    Reorder { id: String, to: usize },
    Remove(String),
    Add,
    Duplicate,
}

/// What a bar is called: its own name, else its id.
fn bar_name(id: &str, bar: &mandara_config::BarConfig) -> String {
    if bar.name.trim().is_empty() { id.to_string() } else { bar.name.clone() }
}

/// A manager button that is tab-focusable, shows its focus, and answers
/// Enter and Space as well as a click.
fn manager_button(
    el: gpui::Stateful<gpui::Div>,
    act: ManagerAct,
    p: &MandaraPalette,
    cx: &mut Context<StudioView>,
) -> gpui::Stateful<gpui::Div> {
    let focus = p.primary;
    // Enter/Space activation is handled by GPUI's focusable `on_click`
    // (keydown+keyup). A second keydown handler would toggle twice.
    el.focusable()
        .tab_index(0)
        .focus(move |style| style.border_1().border_color(focus.hsla()))
        .on_click(cx.listener({
            let act = act.clone();
            move |this, _: &ClickEvent, _, cx| {
                // Nested inside a selectable row: stop the click from
                // selecting (or re-selecting a just-removed) bar.
                cx.stop_propagation();
                this.bar_manager_act(act.clone(), cx);
            }
        }))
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
            _ if tab.of_selected_bar() => self.bar_tab(tab, cfg, p, window, cx),
            BarsTab::Sidebars => self.sidebars_tab(cfg, p, window, cx),
            BarsTab::Edges => {
                let edges = |hover: bool| {
                    registry::in_section(Section::Bars).filter(move |setting| {
                        BarsTab::for_path(setting.path) == Some(tab) && (setting.group == "Open on hover") == hover
                    })
                };
                let hover = self.rows(edges(true), cfg, p, cx);
                let displays = (cfg.sidebar_active() && cfg.sidebar.hover_reveal)
                    .then(|| self.displays_link(mandara_config::outputs::SurfaceKind::SidebarHover, None, cfg, p, cx));
                let corners = self.rows(edges(false), cfg, p, cx);
                div()
                    .row()
                    .flex_col()
                    .gap(px(SPACE_22_PX))
                    .child(hover)
                    .children(displays)
                    .child(corners)
                    .child(self.edge_menu_editor(cfg, p, cx))
                    .into_any_element()
            }
            _ => self.rows(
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

    /// A tab about the selected bar.
    fn bar_tab(
        &mut self,
        tab: BarsTab,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // Only clone & rotate when editing a non-primary bar; otherwise
        // keep the primed `&ShellConfig` address so every row hits cache.
        let rotated = super::rotates_bar(self.section, self.selected_bar.as_deref(), &cfg.bars.order)
            .then(|| self.view_config(cfg));
        let view = rotated.as_ref().unwrap_or(cfg);
        let mut body = Vec::new();
        if tab == BarsTab::Items {
            body.push(self.bar_manager(cfg, p, cx));
            body.push(self.bar_items(view, p, window, cx));
        } else {
            body.extend(self.bar_chooser(cfg, p, cx));
        }
        if tab == BarsTab::Presets {
            body.push(self.bar_presets(view, p, cx));
        } else {
            let settings = registry::in_section(Section::Bars).filter(|s| BarsTab::for_path(s.path) == Some(tab));
            body.push(self.rows(settings, view, p, cx));
        }
        match tab {
            BarsTab::Layout => body.push(self.displays_link(
                mandara_config::outputs::SurfaceKind::Bar,
                self.selected_bar.clone(),
                cfg,
                p,
                cx,
            )),
            BarsTab::Behaviour => body.push(self.bar_menu_editor(view, p, cx)),
            _ => {}
        }
        div().row().flex_col().gap(px(SPACE_22_PX)).children(body).into_any_element()
    }

    /// Which bar a tab edits, as one line of choices; nothing with one bar.
    fn bar_chooser(&mut self, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if cfg.bars.bars.len() < 2 {
            return None;
        }
        let selected = self.selected_bar.clone().or_else(|| cfg.bars.order.first().cloned());
        let mut row = div().row().flex_wrap().items_center().gap(px(SPACE_6_PX));
        for (n, (id, bar)) in cfg.bars.in_order().enumerate() {
            let act = ManagerAct::Select(id.to_string());
            let choice = chip(format!("bar-choice-{n}"), bar_name(id, bar), selected.as_deref() == Some(id), p);
            row = row.child(
                super::keyboard::key_target(choice, p)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.bar_manager_act(act.clone(), cx))),
            );
        }
        Some(row.into_any_element())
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
            let name = bar_name(&id, bar);
            let detail = format!(
                "{} · {} {}",
                tr(bar.position.display_name()),
                count,
                t("items")
            );
            let toggle = manager_button(
                button(
                    format!("bar-toggle-{id}"),
                    if bar.enabled { "check" } else { "minus" },
                    if bar.enabled { t("On") } else { t("Off") },
                    false,
                    p,
                ),
                ManagerAct::Toggle(id.clone()),
                p,
                cx,
            );
            let mut actions = div().row().items_center().gap(px(SPACE_4_PX));
            if n > 0 {
                actions = actions.child(manager_button(
                    button(format!("bar-up-{id}"), "arrow-up", t("Up"), false, p),
                    ManagerAct::Reorder {
                        id: id.clone(),
                        to: n.saturating_sub(1),
                    },
                    p,
                    cx,
                ));
            }
            if n + 1 < cfg.bars.order.len() {
                actions = actions.child(manager_button(
                    button(format!("bar-down-{id}"), "arrow-down", t("Down"), false, p),
                    ManagerAct::Reorder {
                        id: id.clone(),
                        to: n + 1,
                    },
                    p,
                    cx,
                ));
            }
            if cfg.bars.bars.len() > 1 {
                actions = actions.child(manager_button(
                    button(format!("bar-remove-{id}"), "close", t("Remove"), false, p),
                    ManagerAct::Remove(id.clone()),
                    p,
                    cx,
                ));
            }
            let focus = p.primary;
            let row = div()
                .id(("bars-manager", n))
                .focusable()
                .tab_index(0)
                .focus(move |style| style.border_1().border_color(focus.hsla()))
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
                .on_click(cx.listener({
                    let act = ManagerAct::Select(id.clone());
                    move |this, _: &ClickEvent, _, cx| this.bar_manager_act(act.clone(), cx)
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
        let add = manager_button(
            button("bars-add", "plus", t("Add bar"), true, p),
            ManagerAct::Add,
            p,
            cx,
        );
        let duplicate = manager_button(
            button("bars-duplicate", "copy", t("Duplicate"), false, p),
            ManagerAct::Duplicate,
            p,
            cx,
        );
        card(p)
            .p(px(SPACE_12_PX))
            .gap(px(SPACE_10_PX))
            .child(heading(t("Bars"), t("Add, select, reorder or switch a bar off. The settings apply to the selected bar."), p))
            .child(list)
            .child(div().row().gap(px(SPACE_6_PX)).child(add).child(duplicate))
            .into_any_element()
    }

    /// Runs a manager control, whether it was clicked or activated from the
    /// keyboard.
    fn bar_manager_act(&mut self, act: ManagerAct, cx: &mut Context<Self>) {
        match act {
            ManagerAct::Select(id) => self.selected_bar = Some(id),
            ManagerAct::Toggle(id) => update_config(cx, |c| {
                if let Some(bar) = c.bars.get_mut(&id) {
                    bar.enabled = !bar.enabled;
                }
            }),
            ManagerAct::Reorder { id, to } => update_config(cx, |c| {
                c.bars.reorder(&id, to);
            }),
            ManagerAct::Remove(id) => {
                update_config(cx, |c| {
                    c.bars.remove(&id);
                });
                if self.selected_bar.as_deref() == Some(id.as_str()) {
                    self.selected_bar = None;
                }
            }
            ManagerAct::Add => {
                if mandara_ui::state::config(cx).read(cx).get().bars.bars.len() >= MAX_BARS {
                    return;
                }
                let count = mandara_ui::state::config(cx).read(cx).get().bars.bars.len();
                let id = mandara_ui::state::config(cx).read(cx).get().bars.next_id();
                let bar = mandara_config::BarConfig {
                    name: format!("{} {}", t("Bar"), count + 1),
                    position: self.free_bar_edge(cx),
                    ..Default::default()
                };
                update_config(cx, move |c| {
                    c.bars.add(bar, None);
                });
                self.selected_bar = Some(id);
            }
            ManagerAct::Duplicate => {
                if mandara_ui::state::config(cx).read(cx).get().bars.bars.len() >= MAX_BARS {
                    return;
                }
                // Profiles undo (or any external remove) can leave a stale id
                // while the page still shows the primary. Clear it first so
                // Duplicate falls through to primary instead of no-oping.
                let cfg = mandara_ui::state::config(cx).read(cx).get();
                if self
                    .selected_bar
                    .as_deref()
                    .is_some_and(|id| cfg.bars.get(id).is_none())
                {
                    self.selected_bar = None;
                }
                // `None` means the primary bar (the page already shows its
                // settings); resolve it so Duplicate works before any row click.
                let id = self.selected_bar.clone().or_else(|| {
                    cfg.bars.primary_id().map(str::to_string)
                });
                let Some(id) = id else {
                    return;
                };
                let mut new_id = None;
                update_config(cx, |c| {
                    new_id = c.bars.duplicate(&id);
                });
                if let Some(new_id) = new_id {
                    self.selected_bar = Some(new_id);
                }
            }
        }
        cx.notify();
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
