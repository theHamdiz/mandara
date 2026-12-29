//! Studio → Notifications: popups, timeouts, do not disturb and history
//! (registry rows), plus the per-app rules editor: match an app (and
//! optionally its title, text or category), then block it, keep it out of
//! popups / the history / sounds, let it through do not disturb, change
//! its urgency or popup time. Apps that sent notifications recently are
//! offered as one-click rules.
//!
//! Studio → Privacy: the indicator switches plus the per-device ignore lists.
//! Studio → On-screen displays is registry rows only (default arm).

use mandara_ui::bidi::Bidi as _;
use std::rc::Rc;

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use mandara_config::ShellConfig;
use mandara_config::alerts::{NotificationRule, UrgencyLevel};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_theme::MandaraPalette;
use mandara_ui::icons::icon;
use mandara_ui::update_config;

use super::compositor_page::{badge, button, card, chip, group_title, heading, regex_problem};
use super::{StudioView, grouped};
use crate::registry::{self, Section};
use crate::tokens::*;

/// Recent apps offered as one-click rules.
const RECENT_APPS: usize = 8;
/// Urgency override choices: `(value, label)`.
const URGENCY_CHOICES: [(Option<UrgencyLevel>, &str); 4] = [
    (None, mandara_i18n::tk("Keep")),
    (Some(UrgencyLevel::Low), mandara_i18n::tk("Low")),
    (Some(UrgencyLevel::Normal), mandara_i18n::tk("Normal")),
    (Some(UrgencyLevel::Critical), mandara_i18n::tk("Critical")),
];

/// App names from the saved notification history, newest first, unique.
fn recent_apps() -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Entry {
        app_name: String,
    }
    let path = mandara_config::paths::cache_dir().join("notifications.json");
    let entries: Vec<Entry> = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    for e in entries {
        if !e.app_name.trim().is_empty() && !out.iter().any(|a| a.eq_ignore_ascii_case(&e.app_name))
        {
            out.push(e.app_name);
        }
    }
    out
}

/// A rule pattern matching exactly `app` (as the server's regex sees it).
fn exact(app: &str) -> String {
    super::compositor_page::exact_regex(app)
}

impl StudioView {
    fn notification_rule_card(
        &mut self,
        i: usize,
        rule: &NotificationRule,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stack = self.stack_rows;
        let field = |this: &mut Self,
                     key: &str,
                     value: &str,
                     placeholder: &'static str,
                     apply: fn(&mut NotificationRule, String),
                     cx: &mut Context<Self>| {
            this.list_field(
                format!("nrule-{i}-{key}"),
                value,
                placeholder,
                Rc::new(move |cfg: &mut ShellConfig, v: String| {
                    if let Some(r) = cfg.notifications.rules.get_mut(i) {
                        apply(r, v);
                    }
                }),
                cx,
            )
        };
        let app = field(
            self,
            "app",
            &rule.app,
            t("App, e.g. Spotify or ^discord$"),
            |r, v| r.app = v.trim().to_string(),
            cx,
        );
        let summary = field(
            self,
            "summary",
            &rule.summary,
            t("Title contains (optional)"),
            |r, v| r.summary = v.trim().to_string(),
            cx,
        );
        let body = field(
            self,
            "body",
            &rule.body,
            t("Text contains (optional)"),
            |r, v| r.body = v.trim().to_string(),
            cx,
        );
        let timeout = field(
            self,
            "timeout",
            &rule.timeout.map(|s| format!("{s}")).unwrap_or_default(),
            t("Seconds (empty: default)"),
            |r, v| r.timeout = v.trim().parse::<f32>().ok().filter(|s| *s >= 0.0),
            cx,
        );
        let problem = [rule.app.as_str(), rule.summary.as_str(), rule.body.as_str()]
            .into_iter()
            .find_map(regex_problem);
        let matches_all = rule.app.trim().is_empty()
            && rule.summary.trim().is_empty()
            && rule.body.trim().is_empty()
            && rule.category.trim().is_empty();
        let toggle = |id: &str,
                      label: &'static str,
                      on: bool,
                      flip: fn(&mut NotificationRule),
                      p: &MandaraPalette| {
            chip(
                SharedString::from(format!("nrule-{i}-{id}")),
                t(label),
                on,
                p,
            )
            .on_click(move |_: &ClickEvent, _, cx| {
                update_config(cx, |c| {
                    if let Some(r) = c.notifications.rules.get_mut(i) {
                        flip(r);
                    }
                })
            })
        };
        let mut effects = div().row().flex_wrap().gap(px(SPACE_6_PX));
        effects = effects
            .child(toggle(
                "block",
                mandara_i18n::tk("Block"),
                rule.block,
                |r| r.block = !r.block,
                p,
            ))
            .when(!rule.block, |el| {
                el.child(toggle(
                    "popup",
                    mandara_i18n::tk("Popup"),
                    rule.popup,
                    |r| r.popup = !r.popup,
                    p,
                ))
                .child(toggle(
                    "history",
                    mandara_i18n::tk("History"),
                    rule.history,
                    |r| r.history = !r.history,
                    p,
                ))
                .child(toggle(
                    "sound",
                    mandara_i18n::tk("Sound"),
                    rule.sound,
                    |r| r.sound = !r.sound,
                    p,
                ))
                .child(toggle(
                    "dnd",
                    mandara_i18n::tk("Through do not disturb"),
                    rule.bypass_dnd,
                    |r| r.bypass_dnd = !r.bypass_dnd,
                    p,
                ))
            });
        let mut urgency = div()
            .row()
            .flex_wrap()
            .items_center()
            .gap(px(SPACE_6_PX))
            .child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(t("Urgency")),
            );
        for (n, (value, label)) in URGENCY_CHOICES.into_iter().enumerate() {
            urgency = urgency.child(
                chip(
                    SharedString::from(format!("nrule-{i}-u{n}")),
                    t(label),
                    rule.set_urgency == value,
                    p,
                )
                .on_click(move |_: &ClickEvent, _, cx| {
                    update_config(cx, |c| {
                        if let Some(r) = c.notifications.rules.get_mut(i) {
                            r.set_urgency = value;
                        }
                    })
                }),
            );
        }
        let enabled = rule.enabled;
        let delete = div()
            .id(SharedString::from(format!("nrule-{i}-del")))
            .size(px(DIM_32_PX))
            .flex_none()
            .rounded_full()
            .row()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(p.urgent_coral.with_alpha(ALPHA_14).hsla()))
            .child(icon("trash", ICON_15_PX, p.on_surface_variant))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.list_fields.clear();
                update_config(cx, |c| {
                    if i < c.notifications.rules.len() {
                        c.notifications.rules.remove(i);
                    }
                });
            }));
        let switch = super::keyboard::switch(SharedString::from(format!("nrule-{i}-on")), if rule.app.trim().is_empty() { SharedString::from(t("Rule")) } else { SharedString::from(rule.app.clone()) }, enabled, p)
            .on_click(move |_: &ClickEvent, _, cx| {
                update_config(cx, |c| {
                    if let Some(r) = c.notifications.rules.get_mut(i) {
                        r.enabled = !r.enabled;
                    }
                })
            });
        div()
            .p(px(SPACE_12_PX))
            .rounded(px(RADIUS_14_PX))
            .bg(p.surface_container_high.with_alpha(ALPHA_50).hsla())
            .when(!enabled, |el| el.opacity(ALPHA_60))
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(
                        div()
                            .w(px(DIM_22_PX))
                            .flex_none()
                            .text_size(px(TEXT_12_PX))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.primary.hsla())
                            .font_features(mandara_ui::fonts::tabular_nums())
                            .child(format!("{}", i + 1)),
                    )
                    .child(div().flex_1().min_w(px(0.0)).child(app))
                    .child(switch)
                    .child(delete),
            )
            .child(
                div()
                    .row()
                    .when(stack, |el| el.flex_col())
                    .gap(px(SPACE_8_PX))
                    .child(div().flex_1().min_w(px(0.0)).child(summary))
                    .child(div().flex_1().min_w(px(0.0)).child(body)),
            )
            .child(effects)
            .child(
                div()
                    .row()
                    .when(stack, |el| el.flex_col().cross_start())
                    .when(!stack, |el| el.items_center())
                    .gap(px(SPACE_10_PX))
                    .child(urgency)
                    .when(!rule.block, |el| {
                        el.child(
                            div()
                                .row()
                                .items_center()
                                .gap(px(SPACE_8_PX))
                                .child(
                                    div()
                                        .text_size(px(TEXT_12_PX))
                                        .text_color(p.on_surface_variant.hsla())
                                        .child(t("Popup time")),
                                )
                                .child(div().w(px(DIM_180_PX)).child(timeout)),
                        )
                    }),
            )
            .when_some(problem, |el, msg| el.child(badge(t(msg), p.urgent_coral)))
            .when(matches_all, |el| {
                el.child(badge(t("Matches every notification"), p.warning_amber))
            })
            .into_any_element()
    }

    /// The per-app rules editor.
    fn notification_rules(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rules = cfg.notifications.rules.clone();
        let mut list = div().row().flex_col().gap(px(SPACE_8_PX));
        for (i, rule) in rules.iter().enumerate() {
            list = list.child(self.notification_rule_card(i, rule, p, cx));
        }
        if rules.is_empty() {
            list = list.child(
                div()
                    .px(px(SPACE_4_PX))
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(mandara_ui::bidi::paragraph(t("No rules yet: every app follows the settings above."))),
            );
        }
        // One-click rules for apps that notified recently.
        let recent: Vec<String> = recent_apps()
            .into_iter()
            .filter(|a| {
                !rules
                    .iter()
                    .any(|r| r.app == exact(a) || r.app.eq_ignore_ascii_case(a))
            })
            .take(RECENT_APPS)
            .collect();
        let add = button("nrule-add", "plus", t("Add rule"), true, p).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.list_fields.clear();
                update_config(cx, |c| {
                    c.notifications.rules.push(NotificationRule::default())
                });
            },
        ));
        let mut quick = div().row().flex_wrap().items_center().gap(px(SPACE_6_PX));
        if !recent.is_empty() {
            quick = quick.child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(t("Recent apps:")),
            );
            for (n, app) in recent.into_iter().enumerate() {
                let pattern = exact(&app);
                quick = quick.child(
                    chip(
                        SharedString::from(format!("nrule-recent-{n}")),
                        app,
                        false,
                        p,
                    )
                    .on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.list_fields.clear();
                            let rule = NotificationRule::for_app(&pattern);
                            update_config(cx, |c| c.notifications.rules.push(rule));
                        },
                    )),
                );
            }
        }
        card(p)
            .child(heading(t("Per-app rules"), t("The first matching rule decides. Patterns are case-insensitive regular expressions; plain words match anywhere. Also from the command line: `mandara msg notifications rules add silent Spotify`."), p))
            .child(list)
            .child(div().row().flex_wrap().items_center().gap(px(SPACE_10_PX)).child(add).child(quick))
            .into_any_element()
    }

    pub(super) fn notifications_page(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use registry::alert_settings::{POPUP_CONTENT, POPUPS, TIMEOUTS};
        let popup = |s: &&registry::Setting| {
            s.group == POPUPS || s.group == POPUP_CONTENT || s.group == TIMEOUTS
        };
        let first = self.rows(
            registry::in_section(Section::Notifications).filter(popup),
            cfg,
            p,
            cx,
        );
        let rules = self.notification_rules(cfg, p, cx);
        let rest = self.rows(
            registry::in_section(Section::Notifications).filter(|s| !popup(s)),
            cfg,
            p,
            cx,
        );
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_26_PX))
            .child(first)
            .child(
                div()
                    .row()
                    .flex_col()
                    .gap(px(SPACE_10_PX))
                    .child(group_title(t("Rules"), p))
                    .child(rules),
            )
            .child(rest)
            .into_any_element()
    }

    /// One ignore list (`[privacy] ignore_*`) as removable chips plus a field.
    pub(super) fn ignore_list(
        &mut self,
        key: &'static str,
        title: &'static str,
        list: &[String],
        get: fn(&mut ShellConfig) -> &mut Vec<String>,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let field = self.list_field(
            format!("ignore-{key}"),
            "",
            t("App name or pattern, then Enter"),
            Rc::new(move |cfg: &mut ShellConfig, v: String| {
                let v = v.trim().to_string();
                let list = get(cfg);
                if !v.is_empty() && !list.contains(&v) {
                    list.push(v);
                }
            }),
            cx,
        );
        let mut chips = div().row().flex_wrap().gap(px(SPACE_6_PX));
        for (n, item) in list.iter().enumerate() {
            let item2 = item.clone();
            chips = chips.child(
                chip(
                    SharedString::from(format!("ignore-{key}-{n}")),
                    item.clone(),
                    false,
                    p,
                )
                .child(icon("close", ICON_12_PX, p.on_surface_variant))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.list_fields.clear();
                    let item = item2.clone();
                    update_config(cx, move |c| get(c).retain(|x| *x != item));
                })),
            );
        }
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_8_PX))
            .child(
                div()
                    .text_size(px(TEXT_13_PX))
                    .font_weight(FontWeight::MEDIUM)
                    .child(t(title)),
            )
            .when(!list.is_empty(), |el| el.child(chips))
            .child(field)
            .into_any_element()
    }

    /// Studio → Privacy: the Privacy center plugin's page (see
    /// `mandara_ui::plugins::privacy_center`). Off, the plugin's offer
    /// shows over Offline mode, which stays reachable: it is a safety
    /// switch, and switching the plugin off never changes it.
    pub(super) fn privacy_page(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use mandara_ui::plugins::{privacy, privacy_center};
        let registry = cx.try_global::<mandara_plugins::PluginRegistry>();
        let center_on = registry.is_none_or(|r| r.is_enabled(privacy_center::ID, &cfg.plugins));
        let chip_on = registry.is_none_or(|r| r.is_enabled(privacy::ID, &cfg.plugins));
        // What the shell's monitor actually watches (`alerts::configure_privacy`).
        let watch = privacy_center::Watch::of(
            privacy_center::monitor_allowed(registry, &cfg.plugins),
            mandara_ui::plugins::presentation::watches_screen_share(cfg, cx),
            cfg,
        );
        let stack = self.stack_rows;
        let mono = mandara_ui::fonts::fonts(cx).mono.clone();
        // An older running shell doesn't know Privacy center: its switch
        // (and the page's) wouldn't stop the watching there.
        if self.privacy_shell.unasked() {
            self.ask_shell(Gated::Privacy, cx);
        }
        let outdated = self.privacy_shell.lacks().then(|| {
            let restart = button("privacy-restart-shell", "refresh", t("Restart shell"), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.restart_shell_for(Gated::Privacy, cx)));
            grouped::group(
                vec![grouped::row(Some("alert"), t("The running shell predates Privacy center"))
                    .caption(t("It keeps watching by these settings whatever the switches here say. Restart the shell to update it."))
                    .wrap()
                    .trailing(restart)
                    .render(stack, mono.clone(), p)],
                true,
                p,
            )
        });
        let screen = self.screen_watch_rows(&watch, &cfg.privacy, stack, &mono, p, cx);
        let offline = |this: &mut Self, cx: &mut Context<Self>| this.rows(registry::in_section(Section::Privacy).filter(|s| s.path == OFFLINE_PATH), cfg, p, cx);
        if !center_on {
            let gate = self.plugin_gate(privacy_center::ID, &PRIVACY_GATE, p, window, cx);
            let offline = offline(self, cx);
            let screen = (!screen.is_empty()).then(|| grouped::group(screen, true, p));
            return div().row().flex_col().gap(px(GROUP_SECTION_GAP_PX)).children(outdated).child(gate).children(screen).child(offline).into_any_element();
        }
        let (placed, hidden) = chip_place(cfg, privacy::ID);
        // What shows what Privacy center finds: the indicators plugin (its
        // chip and the privacy pill), and where the chip sits. One group
        // instead of a separate notice card.
        let switch = super::keyboard::switch("privacy-indicators-plugin", t("Privacy indicators"), chip_on, p)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.plugin_lifecycle(privacy::ID, if chip_on { mandara_ui::plugins::lifecycle::Action::Disable } else { mandara_ui::plugins::lifecycle::Action::Enable }, cx);
            }));
        let mut shown = vec![grouped::row(Some("shield"), t("Privacy indicators"))
            .caption(t(indicators_caption(chip_on, &watch)))
            .wrap()
            .accent(chip_on)
            .trailing(switch)
            .render(stack, mono.clone(), p)];
        if chip_on && !placed && cfg.privacy.indicators {
            let open = button("privacy-open-bars", Section::Bars.icon(), Section::Bars.label(), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Bars, cx)));
            let (title, caption) = if hidden {
                (t("The bar chip is hidden"), tf("Press the eye on “{name}” in Studio → Bars → Bar to show it again; on-screen displays work either way.", &[("name", &t("Privacy"))]))
            } else {
                (t("The bar chip isn't placed"), tf("Add the “{name}” plugin to the bar (Studio → Bars → Bar) to see the indicator there; on-screen displays work either way.", &[("name", &t("Privacy"))]))
            };
            shown.push(
                grouped::row(Some("info"), title)
                    .caption(caption)
                    .wrap()
                    .trailing(open)
                    .render(stack, mono.clone(), p),
            );
        }
        // What else keeps the screen watched, named apart from the
        // indicators.
        shown.extend(screen);
        let status = grouped::section(grouped::header(t("Shown by"), None, Vec::new(), p), grouped::group(shown, true, p));
        let rows = self.rows(registry::in_section(Section::Privacy), cfg, p, cx);
        let mic = self.ignore_list(
            "mic",
            mandara_i18n::tk("Microphone"),
            &cfg.privacy.ignore_microphone,
            |c| &mut c.privacy.ignore_microphone,
            p,
            cx,
        );
        let cam = self.ignore_list(
            "camera",
            mandara_i18n::tk("Camera"),
            &cfg.privacy.ignore_camera,
            |c| &mut c.privacy.ignore_camera,
            p,
            cx,
        );
        let screen = self.ignore_list(
            "screen",
            mandara_i18n::tk("Screen sharing"),
            &cfg.privacy.ignore_screen_share,
            |c| &mut c.privacy.ignore_screen_share,
            p,
            cx,
        );
        // Each list under its device's tile, one calm group.
        let device = |glyph: &'static str, list: AnyElement| {
            div()
                .w_full()
                .px(px(GROUP_ROW_PAD_X_PX))
                .py(px(SPACE_14_PX))
                .row()
                .items_start()
                .gap(px(GROUP_ROW_GAP_PX))
                .child(grouped::tile(glyph, false, p))
                .child(div().flex_1().min_w(px(0.0)).child(list))
                .into_any_element()
        };
        let ignore = grouped::section(
            grouped::header(t("Never report"), Some(t("Apps you trust, e.g. a voice assistant that always listens. Case-insensitive regular expressions.").into()), Vec::new(), p),
            grouped::group(vec![device("mic", mic), device("camera", cam), device("monitor", screen)], true, p),
        );
        div()
            .row()
            .flex_col()
            .gap(px(GROUP_SECTION_GAP_PX))
            .children(outdated)
            .child(status)
            .child(rows)
            .child(ignore)
            .into_any_element()
    }
}

impl StudioView {
    /// Rows naming the features that keep screen sharing watched apart
    /// from the indicators (none while the indicators watch it anyway).
    fn screen_watch_rows(&self, watch: &mandara_ui::plugins::privacy_center::Watch, privacy: &mandara_config::alerts::PrivacyConfig, stack: bool, mono: &SharedString, p: &MandaraPalette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if watch.indicators_watch_screen(privacy) {
            return Vec::new();
        }
        let mut rows = Vec::new();
        if watch.presentation {
            rows.push(
                grouped::row(Some("monitor"), t("Presentation mode watches screen sharing"))
                    .caption(t("It follows screen sharing, so sharing is still watched and shows its notice"))
                    .wrap()
                    .render(stack, mono.clone(), p),
            );
        }
        if watch.dnd {
            let open = button("privacy-open-notifications", Section::Notifications.icon(), Section::Notifications.label(), false, p).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.show(Section::Notifications, cx)));
            rows.push(
                grouped::row(Some("monitor"), t("Do not disturb watches screen sharing"))
                    .caption(t("Notifications' “Watch for screen sharing” is on, so sharing is still watched, without notices"))
                    .wrap()
                    .trailing(open)
                    .render(stack, mono.clone(), p),
            );
        }
        rows
    }

    /// Asks the running shell whether it has the `which` plugin (once per
    /// visit; a stale answer is dropped by generation).
    pub(super) fn ask_shell(&mut self, which: Gated, cx: &mut Context<Self>) {
        let generation = which.slot(self).begin();
        self.ask_shell_as(which, generation, 0, cx);
    }

    /// Asks as question `generation`; with `retries` left, a shell that
    /// doesn't answer yet (restarting) is asked again after a pause.
    fn ask_shell_as(&mut self, which: Gated, generation: u64, retries: u32, cx: &mut Context<Self>) {
        let id = which.id();
        // Which shell answers first, then what it has: a warning belongs to
        // that process, not to whatever shell runs when it's clicked.
        let Some(who) = crate::perf::query_map(&["info"], cx, |info| shell_id(info, proc_started)) else {
            which.slot(self).finish_from(generation, ShellSupport::Unknown, None);
            return;
        };
        cx.spawn(async move |this, cx| {
            let shell = who.await;
            let Ok(Some(task)) = this.update(cx, |_, cx| crate::perf::query_map(&["plugins", "list"], cx, move |list| shell_support(list, id))) else { return };
            let support = task.await;
            if support == ShellSupport::Unknown && retries > 0 {
                cx.background_executor().timer(SHELL_RECHECK).await;
                let _ = this.update(cx, |this, cx| {
                    if which.slot(this).current(generation) {
                        this.ask_shell_as(which, generation, retries - 1, cx);
                    }
                });
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if which.slot(this).finish_from(generation, support, shell) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Restarts the shell from an outdated-shell notice, then asks again
    /// once it had time to come back (a few times while it is still down).
    /// Only the shell the notice is about is restarted: when another one
    /// answers now (replaced while the page stayed open), Studio asks it
    /// instead and the notice goes if it knows the plugin.
    pub(super) fn restart_shell_for(&mut self, which: Gated, cx: &mut Context<Self>) {
        let asked = which.slot(self).generation;
        let Some(who) = crate::perf::query_map(&["info"], cx, |info| shell_id(info, proc_started)) else { return };
        cx.spawn(async move |this, cx| {
            let now = who.await;
            let _ = this.update(cx, |this, cx| {
                let slot = which.slot(this);
                // Clicked twice, or the page was left meanwhile.
                if !slot.current(asked) {
                    return;
                }
                if !slot.restarts(now) {
                    this.ask_shell(which, cx);
                    cx.notify();
                    return;
                }
                if let Some(ipc) = cx.try_global::<crate::perf::ShellIpc>().cloned() {
                    ipc.fire(vec!["restart".into()]);
                }
                let generation = which.slot(this).begin();
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SHELL_RECHECK).await;
                    let _ = this.update(cx, |this, cx| {
                        if which.slot(this).current(generation) {
                            this.ask_shell_as(which, generation, RESTART_RETRIES, cx);
                        }
                    });
                })
                .detach();
            });
        })
        .detach();
    }
}

/// Whether an item shows on some bar and, if not, whether it sits hidden on
/// one, where its eye brings it back (an item on no bar has none).
fn chip_place(cfg: &ShellConfig, id: &str) -> (bool, bool) {
    let bars = || cfg.bars.in_order().map(|(_, bar)| bar).filter(|bar| bar.enabled);
    let sides = || [false, true].into_iter().filter(|right| cfg.side_bar_shows_somewhere(*right)).map(|right| cfg.side_bars.side(right));
    if bars().any(|bar| bar.shows_item(id)) || sides().any(|side| side.shows_item(id)) {
        return (true, false);
    }
    let on = |zone: &[String]| zone.iter().any(|x| x == id);
    (false, bars().any(|bar| [&bar.left, &bar.center, &bar.right].into_iter().any(|zone| on(zone))) || sides().any(|side| side.zones().into_iter().any(|zone| on(zone))))
}

/// The indicators row's caption: whether the indicators plugin is on and
/// whether it watches anything (what else watches the screen has rows of
/// its own).
fn indicators_caption(chip_on: bool, watch: &mandara_ui::plugins::privacy_center::Watch) -> &'static str {
    match (chip_on, watch.indicators) {
        (false, _) => mandara_i18n::tk("Off. Turn it on for a bar chip and a pill while apps use your microphone, camera or screen"),
        (true, true) => mandara_i18n::tk("Watching the devices chosen below; the chip and the pill show the apps using them"),
        (true, false) => mandara_i18n::tk("On, but nothing is watched: turn on Privacy indicators below and choose a device"),
    }
}

/// A plugin whose switch is enforced by the running shell, so it takes
/// effect only in a shell that knows the plugin: Studio asks before saying
/// what switching it off does there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gated {
    /// Its switch stops the shell's device and screen watching.
    Privacy,
    /// Its switch has the shell refuse Alt+Tab's switcher commands.
    Switcher,
    /// Its switch has the shell refuse the motion preset commands.
    Motion,
}

impl Gated {
    fn id(self) -> &'static str {
        match self {
            Self::Privacy => mandara_ui::plugins::privacy_center::ID,
            Self::Switcher => mandara_ui::plugins::window_switcher::ID,
            Self::Motion => mandara_ui::plugins::motion::ID,
        }
    }

    /// What Studio knows of the running shell for this plugin.
    fn slot(self, view: &mut StudioView) -> &mut ShellPlugin {
        match self {
            Self::Privacy => &mut view.privacy_shell,
            Self::Switcher => &mut view.switcher_shell,
            Self::Motion => &mut view.motion_shell,
        }
    }
}

/// Whether the running shell knows a [`Gated`] plugin.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ShellSupport {
    /// Not asked during this visit.
    #[default]
    Unasked,
    Asking,
    Has,
    /// An older shell: it ignores the plugin's switch.
    Lacks,
    /// No answer (no shell running, or it failed): nothing to warn about.
    Unknown,
}

/// The running shell's support for a [`Gated`] plugin, asked on its page
/// (or its plugin card) and forgotten when the page is left.
#[derive(Default)]
pub(super) struct ShellPlugin {
    state: ShellSupport,
    generation: u64,
    /// The shell process that gave `state`.
    shell: Option<ShellId>,
}

/// A running shell process: its pid, where `/proc` says when it started
/// (a new shell may get an old one's pid), and a key of its build (a shell
/// that updated itself in place keeps both).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ShellId {
    pid: u32,
    started: Option<u64>,
    build: Option<u64>,
}

/// The shell behind an `info` answer, with `started` telling when a pid
/// started.
fn shell_id(info: Result<serde_json::Value, String>, started: impl FnOnce(u32) -> Option<u64>) -> Option<ShellId> {
    let info = info.ok()?;
    let pid = u32::try_from(info.get("pid")?.as_u64()?).ok()?;
    let build = info.get("build").or_else(|| info.get("version")).and_then(serde_json::Value::as_str).map(|build| {
        use std::hash::{Hash, Hasher};
        let mut key = std::collections::hash_map::DefaultHasher::new();
        build.hash(&mut key);
        key.finish()
    });
    Some(ShellId { pid, started: started(pid), build })
}

/// When process `pid` started, in clock ticks after boot.
fn proc_started(pid: u32) -> Option<u64> {
    stat_started(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

/// The start time in a `/proc/<pid>/stat` line (its 22nd field). The
/// command name, field 2, may hold spaces and parentheses, so fields are
/// counted after its last `)`.
fn stat_started(stat: &str) -> Option<u64> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()
}

impl ShellPlugin {
    /// Not asked yet during this visit.
    pub(super) fn unasked(&self) -> bool {
        self.state == ShellSupport::Unasked
    }

    /// The running shell is older than the plugin.
    pub(super) fn lacks(&self) -> bool {
        self.state == ShellSupport::Lacks
    }

    /// A new question; earlier answers are stale.
    fn begin(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.state = ShellSupport::Asking;
        self.generation
    }

    /// Question `generation` is still the one that counts.
    fn current(&self, generation: u64) -> bool {
        self.generation == generation
    }

    /// Records `shell`'s answer to question `generation`; `false` when
    /// stale.
    fn finish_from(&mut self, generation: u64, state: ShellSupport, shell: Option<ShellId>) -> bool {
        let current = self.generation == generation;
        if current {
            self.state = state;
            self.shell = shell;
        }
        current
    }

    /// [`Self::finish_from`] by a shell not told apart.
    #[cfg(test)]
    fn finish(&mut self, generation: u64, state: ShellSupport) -> bool {
        self.finish_from(generation, state, None)
    }

    /// Whether a restart from the notice reaches the shell it is about:
    /// the one answering `now` is the one that lacked the plugin.
    fn restarts(&self, now: Option<ShellId>) -> bool {
        self.lacks() && now.is_some() && self.shell == now
    }

    /// Leaving the page: the next visit asks again.
    pub(super) fn release(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.state = ShellSupport::Unasked;
    }
}

/// Reads `plugins list`: a shell that registers plugin `id` enforces its
/// switch; one without it predates it.
fn shell_support(result: Result<serde_json::Value, String>, id: &str) -> ShellSupport {
    let Ok(list) = result else { return ShellSupport::Unknown };
    let Some(list) = list.as_array() else { return ShellSupport::Unknown };
    if list.iter().any(|entry| entry.get("id").and_then(serde_json::Value::as_str) == Some(id)) { ShellSupport::Has } else { ShellSupport::Lacks }
}

/// How long a restarted shell gets before Studio asks it again.
const SHELL_RECHECK: std::time::Duration = std::time::Duration::from_secs(3);
/// Further questions while a restarted shell doesn't answer yet.
const RESTART_RETRIES: u32 = 4;

/// Offline mode: on Privacy center's page, but not the plugin's to lock.
const OFFLINE_PATH: &str = "/general/offline";

/// Privacy center's offer while it is off (Studio → Privacy).
const PRIVACY_GATE: super::plugin_gate::Gate = super::plugin_gate::Gate {
    will: &[
        mandara_i18n::tk("Watches your microphone, camera and screen sharing for the Privacy indicators chip and pill"),
        mandara_i18n::tk("Lets you choose which devices are watched and which apps are never reported"),
    ],
    wont: &[mandara_i18n::tk("Record or keep anything it sees, or change Offline mode when you switch it off")],
};

#[cfg(test)]
mod tests {
    use super::super::switcher_page::{switcher_gate, switcher_shell_notice};
    use super::super::motion_page::motion_shell_notice;
    use super::*;

    /// The Privacy page's notice about the bar chip knows every bar.
    #[test]
    fn the_chip_is_looked_for_on_every_bar() {
        let id = "privacy";
        let ids = || vec![id.to_string()];
        let mut c = ShellConfig::default();
        c.take_plugin_places(id);
        assert_eq!(chip_place(&c, id), (false, false));
        c.bar_mut().hidden_items = ids();
        assert_eq!(chip_place(&c, id), (false, false), "on no bar there is no eye to press");
        c.bar_mut().right.push(id.into());
        assert_eq!(chip_place(&c, id), (false, true));
        c.side_bars.right.top = ids();
        assert_eq!(chip_place(&c, id), (false, true), "that side bar is off");
        c.side_bars.enabled = true;
        c.side_bars.right.enabled = true;
        assert_eq!(chip_place(&c, id), (true, false), "a shown copy wins");
        c.side_bars.right.hidden_items = ids();
        c.bar_mut().right.retain(|x| x != id);
        assert_eq!(chip_place(&c, id), (false, true), "hidden on the side bar");
    }

    #[test]
    fn the_indicators_caption_follows_what_is_watched() {
        use mandara_config::alerts::PrivacyConfig;
        use mandara_ui::plugins::privacy_center::Watch;
        let privacy = PrivacyConfig::default();
        // Indicators plugin off: never "nothing is watched" (Presentation
        // mode and do not disturb have rows of their own).
        let off = indicators_caption(false, &Watch::new(false, true, true, &privacy));
        assert!(off.starts_with("Off.") && !off.contains("nothing is watched"));
        assert!(indicators_caption(true, &Watch::new(true, false, false, &privacy)).starts_with("Watching"));
        // On, with the indicators setting off or no device chosen: says so.
        for quiet in [PrivacyConfig { indicators: false, ..privacy.clone() }, PrivacyConfig { microphone: false, camera: false, screen_share: false, ..privacy.clone() }] {
            assert!(indicators_caption(true, &Watch::new(true, false, false, &quiet)).starts_with("On, but nothing is watched"));
        }
    }

    #[test]
    fn the_shell_must_list_privacy_center() {
        let center = Gated::Privacy.id();
        let with = serde_json::json!([{ "id": "privacy" }, { "id": center }]);
        assert_eq!(shell_support(Ok(with), center), ShellSupport::Has);
        // An older shell registers the indicators but not the center.
        assert_eq!(shell_support(Ok(serde_json::json!([{ "id": "privacy" }])), center), ShellSupport::Lacks);
        // No shell, or an answer that isn't a list: nothing to warn about.
        assert_eq!(shell_support(Err("connection refused".into()), center), ShellSupport::Unknown);
        assert_eq!(shell_support(Ok(serde_json::json!({})), center), ShellSupport::Unknown);
    }

    /// A shell from before Window switcher became a plugin still opens the
    /// switcher on Alt+Tab with the plugin off: Studio asks for it by its
    /// own id, and a shell listing other plugins but not it lacks the gate.
    #[test]
    fn the_shell_must_list_window_switcher_to_enforce_its_switch() {
        let switcher = Gated::Switcher.id();
        assert_eq!(switcher, mandara_ui::plugins::window_switcher::ID);
        let older = serde_json::json!([{ "id": "windows" }, { "id": Gated::Privacy.id() }]);
        assert_eq!(shell_support(Ok(older), switcher), ShellSupport::Lacks);
        assert_eq!(shell_support(Ok(serde_json::json!([{ "id": switcher }])), switcher), ShellSupport::Has);
        assert_eq!(shell_support(Err("busy".into()), switcher), ShellSupport::Unknown);
        let mut shell = ShellPlugin::default();
        let asked = shell.begin();
        assert!(!switcher_shell_notice(false, &shell), "nothing known yet: no notice");
        assert!(shell.finish(asked, ShellSupport::Lacks) && shell.lacks());
        assert!(switcher_shell_notice(false, &shell), "off in an older shell: the notice, not the promise");
        assert!(!switcher_shell_notice(true, &shell), "on promises nothing");
        assert!(shell.finish(asked, ShellSupport::Has) && !switcher_shell_notice(false, &shell));
        // There, the offer drops its Alt+Tab promise and keeps the rest.
        let alt_tab = |gate: &super::super::plugin_gate::Gate| gate.wont.iter().any(|line| line.starts_with("Open on Alt+Tab"));
        assert!(alt_tab(switcher_gate(false)));
        assert!(!alt_tab(switcher_gate(true)));
        assert_eq!(switcher_gate(true).will, switcher_gate(false).will);
        assert_eq!(switcher_gate(true).wont.len(), switcher_gate(false).wont.len() - 1);
    }

    /// The notice's Restart shell reaches only the shell that lacked the
    /// plugin: one replaced meanwhile (another pid, the same pid started
    /// later, or the same process updated in place) or none answering is
    /// never restarted for it.
    #[test]
    fn a_restart_reaches_only_the_shell_the_notice_is_about() {
        let built = |pid: u64, build: &str| Ok(serde_json::json!({ "pid": pid, "version": "0.53.1", "build": build }));
        let info = |pid: u64| built(pid, "0.53.1 (abc1234)");
        let old = shell_id(info(41), |pid| (pid == 41).then_some(900));
        assert!(matches!(old, Some(ShellId { pid: 41, started: Some(900), build: Some(_) })));
        assert_eq!(shell_id(Err("connection refused".into()), |_| Some(1)), None);
        assert_eq!(shell_id(Ok(serde_json::json!({})), |_| Some(1)), None);
        let mut shell = ShellPlugin::default();
        let asked = shell.begin();
        assert!(shell.finish_from(asked, ShellSupport::Lacks, old));
        assert!(shell.restarts(old));
        assert!(!shell.restarts(shell_id(info(42), |_| Some(900))), "another shell");
        assert!(!shell.restarts(shell_id(info(41), |_| Some(901))), "the pid again, a later process");
        assert!(!shell.restarts(shell_id(built(41, "0.54.0 (def5678)"), |_| Some(900))), "the same process, updated in place");
        let versioned = |version: &str| shell_id(Ok(serde_json::json!({ "pid": 41, "version": version })), |_| Some(900));
        assert_ne!(versioned("0.53.1"), versioned("0.54.0"), "an older shell's version tells builds apart");
        assert!(!shell.restarts(None), "none answering");
        assert!(shell.finish_from(asked, ShellSupport::Has, old) && !shell.restarts(old), "nothing to restart for");
        // An answer from a shell that couldn't be told apart restarts nothing.
        let unknown = shell.begin();
        assert!(shell.finish_from(unknown, ShellSupport::Lacks, None) && shell.lacks());
        assert!(!shell.restarts(None));
        assert!(shell.finish_from(unknown, ShellSupport::Lacks, old));
        // `/proc/<pid>/stat`: the start time after a name with spaces and `)`.
        let stat = "4242 (mandara (x) y) S 1 4242 4242 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 9 0 777123 1000 50";
        assert_eq!(stat_started(stat), Some(777_123));
        assert_eq!(stat_started("4242 (short"), None);
        #[cfg(target_os = "linux")]
        assert!(proc_started(std::process::id()).is_some());
    }

    /// A shell from before Motion became a plugin still answers the preset
    /// commands with Motion off: Studio asks for Motion by its own id, and
    /// a shell listing other plugins but not Motion lacks the gate.
    #[test]
    fn the_shell_must_list_motion_to_enforce_its_switch() {
        let motion = Gated::Motion.id();
        assert_eq!(motion, mandara_ui::plugins::motion::ID);
        let older = serde_json::json!([{ "id": "privacy" }, { "id": Gated::Privacy.id() }]);
        assert_eq!(shell_support(Ok(older), motion), ShellSupport::Lacks);
        assert_eq!(shell_support(Ok(serde_json::json!([{ "id": motion }])), motion), ShellSupport::Has);
        assert_eq!(shell_support(Err("connection refused".into()), motion), ShellSupport::Unknown);
        let mut shell = ShellPlugin::default();
        let asked = shell.begin();
        assert!(shell.finish(asked, ShellSupport::Lacks) && shell.lacks());
        assert!(motion_shell_notice(false, &shell), "Motion off in an older shell: the notice, not the promise");
        assert!(!motion_shell_notice(true, &shell), "Motion on promises nothing");
        assert!(shell.finish(asked, ShellSupport::Has) && !motion_shell_notice(false, &shell));
    }

    #[test]
    fn a_stale_shell_answer_is_dropped() {
        let mut shell = ShellPlugin::default();
        let first = shell.begin();
        shell.release();
        assert!(!shell.finish(first, ShellSupport::Lacks), "the page was left");
        assert_eq!(shell.state, ShellSupport::Unasked);
        let second = shell.begin();
        let restart = shell.begin();
        assert!(!shell.finish(second, ShellSupport::Lacks), "a restart asked again");
        assert!(shell.current(restart) && !shell.current(second));
        assert!(shell.finish(restart, ShellSupport::Has));
        assert_eq!(shell.state, ShellSupport::Has);
    }

    #[test]
    fn exact_patterns_escape_names() {
        assert_eq!(exact("Mozilla Firefox"), "^Mozilla Firefox$");
        assert_eq!(exact("a.b"), "^a\\.b$");
    }
}
