//! Studio → Window switcher, in tabs: the Alt-Tab switcher's options and
//! its appearance (registry rows, with "Bind Alt+Tab" and a non-grabbing
//! preview), owned by the Window switcher plugin, and Screen time: the
//! plugin's switch, its options and per-app daily reminders. With Window
//! switcher off its tabs offer the plugin; Screen time is its own plugin
//! and keeps its tab.

use mandara_ui::components::glass::Lit as _;
use mandara_ui::bidi::Bidi as _;
use std::rc::Rc;

use gpui::{AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px};
use mandara_config::ShellConfig;
use mandara_core::ToGpui;
use mandara_i18n::{t, tk};
use mandara_theme::MandaraPalette;
use mandara_ui::icons::icon;
use mandara_ui::state::update_config;

use super::StudioView;
use super::compositor_page::button;
use super::grouped;
use super::notifications_page::{Gated, ShellPlugin};
use super::plugin_gate::Gate;
use crate::registry::{self, Section, workflow_settings};
use crate::tokens::*;

/// Default reminder for an app added to the limits list, minutes.
const DEFAULT_APP_LIMIT_MIN: u32 = 60;

impl StudioView {
    pub(super) fn switcher_page(&mut self, cfg: &ShellConfig, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use mandara_ui::plugins::window_switcher;
        let registry = cx.try_global::<mandara_plugins::PluginRegistry>();
        let switcher_on = registry.is_none_or(|r| r.is_enabled(window_switcher::ID, &cfg.plugins));
        let screen_time_on = registry.is_some_and(|r| r.is_enabled(SCREEN_TIME_ID, &cfg.plugins));
        let tab = self.section_tab_of(Section::WindowSwitcher);
        if tab.slug == "screen-time" {
            let body = self.screen_time_tab(screen_time_on, cfg, p, cx);
            return self.section_page("switcher-tabs", tab, body, p, window, cx);
        }
        let stack = self.stack_rows;
        let mono = mandara_ui::fonts::fonts(cx).mono.clone();
        // A shell from before Window switcher was a plugin still opens it on
        // Alt+Tab: say so rather than promise Alt+Tab opens nothing.
        if !switcher_on && self.switcher_shell.unasked() {
            self.ask_shell(Gated::Switcher, cx);
        }
        let outdated = switcher_shell_notice(switcher_on, &self.switcher_shell);
        let notice = outdated.then(|| {
            let restart = button("switcher-restart-shell", "refresh", t("Restart shell"), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restart_shell_for(Gated::Switcher, cx)));
            grouped::group(
                vec![grouped::row(Some("alert"), t("The running shell predates the Window switcher plugin"))
                    .caption(t("It still opens the switcher on Alt+Tab while Window switcher is off. Restart the shell to update it."))
                    .wrap()
                    .trailing(restart)
                    .render(stack, mono.clone(), p)],
                true,
                p,
            )
        });
        let switcher = if switcher_on {
            self.tab_rows(tab, cfg, p, cx)
        } else {
            let gate = self.plugin_gate(window_switcher::ID, switcher_gate(outdated), p, window, cx);
            div().row().flex_col().gap(px(GROUP_SECTION_GAP_PX)).child(gate).children(notice).into_any_element()
        };

        self.section_page("switcher-tabs", tab, vec![switcher], p, window, cx)
    }

    /// Studio → Window Switcher → Screen time.
    fn screen_time_tab(&mut self, screen_time_on: bool, cfg: &ShellConfig, p: &MandaraPalette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let stack = self.stack_rows;
        let mono = mandara_ui::fonts::fonts(cx).mono.clone();
        // Screen time: its plugin switch heads its settings, one group
        // instead of a separate card under a second title.
        let switch = super::keyboard::switch("plugin-switch-screen-time", t("Screen time"), screen_time_on, p)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.plugin_lifecycle(SCREEN_TIME_ID, if screen_time_on { mandara_ui::plugins::lifecycle::Action::Disable } else { mandara_ui::plugins::lifecycle::Action::Enable }, cx);
            }));
        let plugin_row = grouped::row(Some("hourglass"), t("Screen time"))
            .caption(t("A bar item and panel with today's time per app and the last seven days. Recorded only on this computer."))
            .wrap()
            .accent(screen_time_on)
            .trailing(switch)
            .render(stack, mono, p);
        let screen_time_head = grouped::group(vec![plugin_row], true, p);
        let screen_time = self.rows(registry::in_section(Section::WindowSwitcher).filter(|s| s.group == workflow_settings::SCREEN_TIME), cfg, p, cx);

        // Per-app daily reminders: one row each, divided by hairlines.
        let mut rows: Vec<AnyElement> = Vec::new();
        let entries: Vec<(String, u32)> = cfg.screen_time.app_limits.iter().map(|(k, v)| (k.clone(), *v)).collect();
        for (app, minutes) in entries {
            let (app_set, app_del) = (app.clone(), app.clone());
            let field = self.list_field(
                format!("limit-{app}"),
                &minutes.to_string(),
                t("minutes"),
                Rc::new(move |c, v| {
                    if let Ok(m) = v.trim().parse::<u32>() {
                        c.screen_time.app_limits.insert(app_set.clone(), m);
                    }
                }),
                cx,
            );
            field.update(cx, |f, _| f.set_min_width(DIM_90_PX));
            rows.push(
                div()
                    .w_full()
                    .min_h(px(GROUP_ROW_MIN_H_PX))
                    .px(px(GROUP_ROW_PAD_X_PX))
                    .py(px(SPACE_8_PX))
                    .row()
                    .items_center()
                    .gap(px(GROUP_ROW_GAP_PX))
                    .child(div().size(px(GROUP_MARK_PX)).flex_none().row().items_center().justify_center().child(mandara_ui::plugins::workspaces::app_icon(&app, ICON_22_PX, p.on_surface, false, p)))
                    .child(div().flex_1().min_w(px(0.0)).truncate().text_size(px(TEXT_13_5_PX)).child(mandara_ui::plugins::window::app_name(&app)))
                    .child(div().w(px(DIM_90_PX)).flex_none().child(field))
                    .child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(t("min a day")))
                    .child(
                        super::keyboard::key_target(div().id(SharedString::from(format!("limit-del-{app}"))), p)
                            .size(px(DIM_32_PX))
                            .rounded_full()
                            .row()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.urgent_coral.with_alpha(ALPHA_14).hsla()))
                            .lit_button(DIM_32_PX)
                            .child(icon("trash", ICON_15_PX, p.on_surface_variant))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.list_fields.retain(|k, _| !k.starts_with("limit-"));
                                let app = app_del.clone();
                                update_config(cx, move |c| {
                                    c.screen_time.app_limits.remove(&app);
                                });
                            })),
                    )
                    .into_any_element(),
            );
        }
        let add = self.add_field(
            "limit-add",
            t("Add an app id (e.g. firefox), then Enter"),
            Rc::new(|value, cx| {
                let app = value.trim().to_string();
                update_config(cx, move |c| {
                    c.screen_time.app_limits.entry(app).or_insert(DEFAULT_APP_LIMIT_MIN);
                });
            }),
            cx,
        );
        rows.push(div().w_full().px(px(GROUP_ROW_PAD_X_PX)).py(px(SPACE_12_PX)).child(add).into_any_element());
        let reminders = grouped::section(
            grouped::header(t("Daily limits per app"), Some(t("A gentle notification once an app has had this much of your day.").into()), Vec::new(), p),
            grouped::group(rows, true, p),
        );

        vec![screen_time_head.into_any_element(), screen_time, reminders.into_any_element()]
    }
}

/// Screen time's plugin, which shares this page.
const SCREEN_TIME_ID: &str = "screen-time";

const SWITCHER_GATE: Gate = Gate {
    will: SWITCHER_WILL,
    wont: &[
        SWITCHER_KEEPS,
        tk("Open on Alt+Tab while it's off; your binding stays, so Alt+Tab works again once it's back on"),
    ],
};

/// [`SWITCHER_GATE`] in a shell that predates the plugin, which still
/// opens the switcher on Alt+Tab (the page's notice says so).
const SWITCHER_GATE_OLDER_SHELL: Gate = Gate { will: SWITCHER_WILL, wont: &[SWITCHER_KEEPS] };

const SWITCHER_WILL: &[&str] = &[
    tk("Opens on Alt+Tab with live previews of your windows, most recent first"),
    tk("Lets you choose its style, which windows it lists and how a switch ends"),
];
const SWITCHER_KEEPS: &str = tk("Change your Alt+Tab binding or forget your switcher settings when you switch it off");

/// The plugin's offer: in a shell known to predate it, without the
/// promise that Alt+Tab opens nothing.
pub(super) fn switcher_gate(older_shell: bool) -> &'static Gate {
    if older_shell { &SWITCHER_GATE_OLDER_SHELL } else { &SWITCHER_GATE }
}

/// Whether the page warns that the running shell doesn't enforce Window
/// switcher's switch: only with the plugin off (on, nothing is promised)
/// and a shell known to predate it. A shell that didn't answer is not
/// known to be older.
pub(super) fn switcher_shell_notice(switcher_on: bool, shell: &ShellPlugin) -> bool {
    !switcher_on && shell.lacks()
}
