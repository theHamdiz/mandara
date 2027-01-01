//! The bar, the side edges (side bars and the sidebar), panels and edge
//! actions in focused tabs.

use gpui::{
    AnyElement, ClickEvent, Context, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use mandara_config::ShellConfig;
use mandara_config::bars::MAX_BARS;
use mandara_i18n::t;
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::compositor_page::chip;
use super::{StudioView, page_tabs};
use crate::registry::{self, Section, bars::BarsTab};
use crate::tokens::*;

mod builder;
mod buttons;
mod item_look;
mod main_menu;
mod menus;
pub(super) mod sidebars;

pub(crate) use buttons::{item_icon, item_tile};

impl page_tabs::PageTab for BarsTab {
    fn slug(self) -> &'static str {
        BarsTab::slug(self)
    }
    fn label(self) -> &'static str {
        t(self.title())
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
pub(super) fn bar_name(id: &str, bar: &mandara_config::BarConfig) -> String {
    if bar.name.trim().is_empty() { id.to_string() } else { bar.name.clone() }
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
            _ => {
                let settings = registry::in_section(Section::Bars).filter(|setting| BarsTab::for_path(setting.path) == Some(tab));
                let rows = self.rows(settings, cfg, p, cx);
                div().row().flex_col().gap(px(SPACE_22_PX)).child(rows).child(self.main_menu_editor(cfg, p, cx)).into_any_element()
            }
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
        // The selected bar in front, both primed: every row reads one tree.
        let snap = mandara_ui::state::config(cx).read(cx).snapshot();
        let rotated = self.bar_view(&snap);
        let view = rotated.as_deref().unwrap_or(cfg);
        let mut body = Vec::new();
        if tab == BarsTab::Items {
            body.push(self.bar_builder(cfg, view, p, window, cx));
            body.push(self.plugin_pool(view, p, window, cx));
            body.extend(self.plugin_menu(view, p, window, cx));
            body.push(self.bar_buttons_editor(cfg, p, cx));
        } else {
            body.extend(self.bar_chooser(cfg, p, cx));
        }
        if tab == BarsTab::Presets {
            body.push(self.bar_presets(view, p, cx));
        } else {
            // A setting only one choice above it uses shows with that choice.
            let idle = |s: &registry::Setting| matches!(s.path, "/bar/middle_click/command" | "/bar/right_click_gaps") && registry::locked(s, view).is_some();
            let settings = registry::in_section(Section::Bars).filter(|s| BarsTab::for_path(s.path) == Some(tab) && !idle(s));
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
            BarsTab::Look => body.extend(self.bar_item_looks(view, p, cx)),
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
            ManagerAct::Reorder { id, to } => {
                // With none picked the page shows the main bar, and the new
                // order may make that another one: stay on the one shown.
                let bars = &mandara_ui::state::config(cx).read(cx).get().bars;
                if self.selected_bar.as_deref().is_none_or(|picked| bars.get(picked).is_none()) {
                    self.selected_bar = bars.primary_id().map(str::to_string);
                }
                update_config(cx, |c| {
                    c.bars.reorder(&id, to);
                });
            }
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
}
