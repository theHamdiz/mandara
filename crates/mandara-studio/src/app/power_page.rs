//! Studio → Power & idle: what happens when you step away, how the screen
//! locks, battery alerts and power profiles, the power / session menu and
//! event hooks, in four tabs: Idle, Battery, Session menu and Hooks. The
//! idle state is asked for only while Idle is open, the restart targets only
//! while Session menu is.
//!
//! * **Status** — live from the shell (`mandara msg idle status`): idle
//!   time, what keeps the computer awake, the power source and a timeline
//!   of the stages to come.
//! * **Timeouts** — mains power and battery side by side, one chip row per
//!   stage (lock, screens off, sleep).
//! * **Your idle commands**, the **session menu** (order, visibility,
//!   labels, custom commands, boot entries, a live miniature) and **hooks**
//!   (event, command, test run, recent results) are list editors; every
//!   scalar option is a registry row (`Section::Power`).

use mandara_ui::bidi::Bidi as _;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, FontWeight, Global, InteractiveElement, IntoElement,
    ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, canvas, div, point,
    prelude::FluentBuilder as _, px, Window,
};
use mandara_config::ShellConfig;
use mandara_config::power::{
    HookEvent, HookRule, IdleBehavior, IdleTimeouts, PowerSource, SessionCardsLayout, SessionEntry,
    SessionEntryKind, SessionMenuPosition, SessionMenuStyle,
};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf, tk, tr};
use mandara_theme::MandaraPalette;
use mandara_ui::icons::{any_icon, icon};
use mandara_ui::plugins::lifecycle::is_on;
use mandara_ui::powerctl::hooks;
use mandara_ui::powerctl::session_menu::{entry_icon, entry_label, kind_label};
use mandara_ui::state::update_config;
use serde_json::Value;

use super::{StudioView, choice};
use super::compositor_page::{badge, button, card, card_padding, chip, group_title};
use crate::registry::{self, Section};
use crate::tokens::*;

// ── Page constants ──────────────────────────────────────────────────────────

/// Live status refresh while the page shows.
const STATUS_REFRESH: Duration = Duration::from_secs(1);
/// The same, while the shell does not answer: nothing changes until it is
/// back, so ask less often.
const STATUS_REFRESH_SHELL_DOWN: Duration = Duration::from_secs(5);
/// Hook history refresh.
const HOOKS_REFRESH: Duration = Duration::from_secs(4);
/// Duration chips of the timeout rows, seconds (0 = never).
const TIMEOUT_CHOICES_S: &[u32] = &[0, 60, 120, 300, 600, 900, 1800, 3600];
/// Keep-awake button duration, minutes.
const KEEP_AWAKE_MIN: &str = "60";
/// Two timeout cards side by side above this width each.
const TIMEOUT_CARD_MIN_W_PX: f32 = 320.0;
/// Timeline track.
const TRACK_H_PX: f32 = 6.0;
const MARK_PX: f32 = 12.0;
const TIMELINE_LABEL_W_PX: f32 = 96.0;
const TIMELINE_H_PX: f32 = 54.0;
/// Session-menu miniature tiles.
const MINI_TILE_PX: f32 = 34.0;
const MINI_ICON_PX: f32 = 15.0;
/// The preview's cards wrap after this many to a line.
const MINI_CARDS_PER_LINE: usize = 5;
/// List row app glyph.
/// Hook runs listed.
const RECENT_RUNS: usize = 5;
/// Seconds per minute / hour (duration labels).
const SECS_PER_MIN: u32 = 60;
const SECS_PER_HOUR: u32 = 3600;
/// Hook events by theme, for the event picker.
const EVENT_GROUPS: &[(&str, &[HookEvent])] = &[
    (
        tk("Session"),
        &[
            HookEvent::Started,
            HookEvent::Locked,
            HookEvent::Unlocked,
            HookEvent::BeforeLogout,
            HookEvent::BeforeReboot,
            HookEvent::BeforeShutdown,
        ],
    ),
    (
        tk("Idle & sleep"),
        &[
            HookEvent::Idle,
            HookEvent::Resumed,
            HookEvent::ScreensOff,
            HookEvent::ScreensOn,
            HookEvent::BeforeSleep,
            HookEvent::AfterSleep,
        ],
    ),
    (
        tk("Power"),
        &[
            HookEvent::PluggedIn,
            HookEvent::Unplugged,
            HookEvent::BatteryLevel,
            HookEvent::BatteryLow,
            HookEvent::BatteryCritical,
            HookEvent::BatteryFull,
            HookEvent::PowerProfileChanged,
        ],
    ),
    (
        tk("Look"),
        &[
            HookEvent::WallpaperChanged,
            HookEvent::ColorsChanged,
            HookEvent::ThemeModeChanged,
            HookEvent::TemplatesRendered,
        ],
    ),
    (
        tk("Connections"),
        &[
            HookEvent::WifiOn,
            HookEvent::WifiOff,
            HookEvent::BluetoothOn,
            HookEvent::BluetoothOff,
        ],
    ),
];

/// Keys of the hook command fields (`hook-<n>`, `tpl-<template>`).
const HOOK_FIELD_KEYS: [&str; 2] = ["hook-", "tpl-"];

/// What the shell reported last.
#[derive(Default)]
struct PowerStudio {
    status: Option<Result<Value, String>>,
    status_at: Option<Instant>,
    hooks: Option<Value>,
    hooks_at: Option<Instant>,
    /// Grows each time Automations is switched off: a list of runs asked
    /// for before then is dropped when it arrives.
    hooks_epoch: u64,
    boot: Option<mandara_services::sleep::RebootTargets>,
    /// The restart targets were asked for.
    boot_asked: bool,
    /// Hook rule whose event picker is open.
    picking_event: Option<usize>,
    /// Result of the last button (test run, preview…): (text, ok).
    message: Option<(String, bool)>,
    alive: bool,
    /// Where each part of the page was painted (deep links scroll there).
    anchors: Rc<RefCell<HashMap<&'static str, Bounds<Pixels>>>>,
    /// A deep-linked part to scroll to, and frames waited for its anchor.
    pending_scroll: Option<(&'static str, u8)>,
}
impl Global for PowerStudio {}

/// The page's tabs ([`crate::registry::section_tabs`]).
const IDLE: &str = "idle";
const BATTERY: &str = "battery";
const SESSION_MENU: &str = "session-menu";
const HOOKS: &str = "hooks";

/// Parts of the Idle tab `mandara studio power/<part>` scrolls to; its other
/// names are tabs.
pub(crate) const PARTS: &[&str] = &["timeouts", "commands"];
/// Frames to let pass before trusting recorded anchors, and the re-check
/// delay meanwhile.
const ANCHOR_FRAMES: u8 = 2;
const ANCHOR_SETTLE: Duration = Duration::from_millis(32);
/// Space kept above a part scrolled to.
const SCROLL_MARGIN_PX: f32 = 12.0;

fn st(cx: &mut gpui::App) -> &mut PowerStudio {
    cx.default_global::<PowerStudio>()
}

/// Lets the next visit of the Session menu tab read the restart targets
/// again; the ones known stay until then.
pub(super) fn forget_boot(cx: &mut gpui::App) {
    st(cx).boot_asked = false;
}

/// How a button's command went: (text, worked).
fn outcome((text, ok): (String, bool), p: &MandaraPalette) -> gpui::Div {
    div()
        .row()
        .items_center()
        .text_size(px(TEXT_12_PX))
        .text_color(if ok { p.on_surface_variant.hsla() } else { p.urgent_coral.hsla() })
        .child(text)
}

/// `90` → "1 min 30 s", `600` → "10 min", `0` → "Never".
pub(crate) fn duration_label(s: u32) -> String {
    match s {
        0 => t("Never").to_string(),
        s if s >= SECS_PER_HOUR && s % SECS_PER_HOUR == 0 => {
            tf("{count} h", &[("count", &(s / SECS_PER_HOUR))])
        }
        s if s >= SECS_PER_MIN && s % SECS_PER_MIN == 0 => {
            tf("{count} min", &[("count", &(s / SECS_PER_MIN))])
        }
        s if s > SECS_PER_MIN => tf(
            "{min} min {sec} s",
            &[("min", &(s / SECS_PER_MIN)), ("sec", &(s % SECS_PER_MIN))],
        ),
        s => tf("{count} s", &[("count", &s)]),
    }
}

/// `125` → "2:05".
fn clock_label(s: u64) -> String {
    format!(
        "{}:{:02}",
        s / u64::from(SECS_PER_MIN),
        s % u64::from(SECS_PER_MIN)
    )
}

fn stage_label(stage: &Value) -> &'static str {
    match stage.as_str().unwrap_or_default() {
        "fade" => t("Fade"),
        "lock" => t("Lock"),
        "screens-off" => t("Screens off"),
        "suspend" => t("Sleep"),
        "locked-screens-off" => t("Screens off (locked)"),
        _ => t("Your command"),
    }
}

impl StudioView {
    fn power_loop(cx: &mut Context<Self>) {
        if st(cx).alive {
            return;
        }
        st(cx).alive = true;
        cx.spawn(async move |this, cx| {
            loop {
                let on_page = this
                    .update(cx, |v, _| v.watching(Section::Power, &[IDLE, HOOKS]))
                    .unwrap_or(false);
                if !on_page {
                    let _ = this.update(cx, |v, cx| {
                        let on_menu = v.watching(Section::Power, &[SESSION_MENU]);
                        let s = std::mem::take(st(cx));
                        *st(cx) = PowerStudio {
                            // Keep a deep link that is about to open the page.
                            pending_scroll: s.pending_scroll,
                            // The tab now open shows the restart targets.
                            boot: s.boot.filter(|_| on_menu),
                            boot_asked: s.boot_asked && on_menu,
                            ..Default::default()
                        };
                    });
                    return;
                }
                // Only what the open tab shows is asked for.
                let status = this
                    .update(cx, |v, cx| v.watching(Section::Power, &[IDLE]).then(|| crate::perf::query(&["idle", "status"], cx)).flatten())
                    .ok()
                    .flatten();
                if let Some(task) = status {
                    let result = task.await;
                    let _ = this.update(cx, |_, cx| {
                        let s = st(cx);
                        s.status = Some(result);
                        s.status_at = Some(Instant::now());
                        cx.notify();
                    });
                }
                // Off, `hooks status` isn't asked for at all.
                let hooks_due = this
                    .update(cx, |v, cx| {
                        let on = v.watching(Section::Power, &[HOOKS]) && is_on(hooks::ID, cx);
                        let s = st(cx);
                        (on && s.hooks_at.is_none_or(|t| t.elapsed() >= HOOKS_REFRESH)).then_some(s.hooks_epoch)
                    })
                    .ok()
                    .flatten();
                if let Some(epoch) = hooks_due
                    && let Some(task) = this
                        .update(cx, |_, cx| crate::perf::query(&["hooks", "status"], cx))
                        .ok()
                        .flatten()
                {
                    let result = task.await.ok();
                    let _ = this.update(cx, |_, cx| {
                        let s = st(cx);
                        if s.hooks_epoch != epoch {
                            return;
                        }
                        s.hooks = result;
                        s.hooks_at = Some(Instant::now());
                        cx.notify();
                    });
                }
                let shell_down = this
                    .update(cx, |_, cx| {
                        st(cx).status.as_ref().is_some_and(|status| status.is_err())
                    })
                    .unwrap_or(false);
                cx.background_executor()
                    .timer(if shell_down {
                        STATUS_REFRESH_SHELL_DOWN
                    } else {
                        STATUS_REFRESH
                    })
                    .await;
            }
        })
        .detach();
    }

    /// Automations was switched off or removed: let go of the recent runs,
    /// an open event picker and the command fields.
    pub(super) fn release_automations(&mut self, cx: &mut Context<Self>) {
        let s = st(cx);
        (s.hooks, s.hooks_at, s.picking_event) = (None, None, None);
        s.hooks_epoch += 1;
        self.list_fields.retain(|k, _| !HOOK_FIELD_KEYS.iter().any(|prefix| k.starts_with(prefix)));
    }

    /// Runs a shell command from a button and shows its outcome.
    fn power_command(args: &[&str], done: &'static str, cx: &mut Context<Self>) {
        let Some(task) = crate::perf::query(args, cx) else {
            st(cx).message = Some((t("Mandara Shell isn't running").into(), false));
            cx.notify();
            return;
        };
        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|cx| {
                st(cx).message = Some(match result {
                    Ok(_) => (tr(done), true),
                    Err(e) => (e, false),
                });
                cx.refresh_windows();
            });
        })
        .detach();
    }

    /// Opens the Idle tab scrolled to `part` (one of [`PARTS`]).
    pub fn show_power_part(&mut self, part: &str, cx: &mut Context<Self>) {
        if let Some(part) = PARTS.iter().copied().find(|p| *p == part) {
            if let Some(tab) = crate::registry::section_tabs::parse(Section::Power, IDLE) {
                self.show_section_tab(tab, cx);
            }
            st(cx).pending_scroll = Some((part, 0));
            cx.notify();
        }
    }

    fn power_scroll(&mut self, cx: &mut Context<Self>) {
        let Some((part, frames)) = st(cx).pending_scroll else {
            return;
        };
        let anchor = st(cx).anchors.borrow().get(part).copied();
        let viewport = self.content_scroll.bounds();
        match anchor {
            Some(b) if frames >= ANCHOR_FRAMES && viewport.size.height > px(0.0) => {
                let offset = self.content_scroll.offset();
                let max = self.content_scroll.max_offset();
                let y = (offset.y - (b.top() - viewport.top()) + px(SCROLL_MARGIN_PX))
                    .min(px(0.0))
                    .max(-max.y);
                self.content_scroll.set_offset(point(offset.x, y));
                st(cx).pending_scroll = None;
                cx.notify();
            }
            _ => {
                st(cx).pending_scroll = Some((part, frames.saturating_add(1)));
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(ANCHOR_SETTLE).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
        }
    }

    pub(super) fn power_page(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tab = self.section_tab_of(Section::Power);
        let mut body: Vec<AnyElement> = Vec::with_capacity(4);
        match tab.slug {
            BATTERY => body.push(self.tab_rows(tab, cfg, p, cx)),
            SESSION_MENU => {
                Self::load_boot(cx);
                body.push(self.tab_rows(tab, cfg, p, cx));
                body.push(self.session_menu_editor(cfg, p, cx));
            }
            // Off, the offer takes the section's place.
            HOOKS if !is_on(hooks::ID, cx) => body.push(self.plugin_offer(hooks::ID, p, cx)),
            HOOKS => {
                Self::power_loop(cx);
                body.push(self.tab_rows(tab, cfg, p, cx));
                body.push(self.hooks_editor(cfg, p, cx));
                body.extend(st(cx).message.clone().map(|message| outcome(message, p).into_any_element()));
            }
            _ => {
                Self::power_loop(cx);
                self.power_scroll(cx);
                body.push(self.idle_status(cfg, p, cx));
                let timeouts = self.idle_timeouts(cfg, p, cx);
                body.push(Self::anchored("timeouts", timeouts, cx));
                body.push(self.tab_rows(tab, cfg, p, cx));
                let behaviors = self.idle_behaviors(cfg, p, cx);
                body.push(Self::anchored("commands", behaviors, cx));
            }
        }
        self.section_page("power-tabs", tab, body, p, window, cx)
    }

    /// `el`, noting where it is painted for a link to `part`.
    fn anchored(part: &'static str, el: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        let anchors = st(cx).anchors.clone();
        div()
            .relative()
            .child(el)
            .child(
                canvas(
                    move |bounds, _, _| {
                        anchors.borrow_mut().insert(part, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .into_any_element()
    }

    /// Restart targets come straight from logind (no shell needed), once
    /// per visit of the Session menu tab.
    fn load_boot(cx: &mut Context<Self>) {
        if std::mem::replace(&mut st(cx).boot_asked, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let targets = cx
                .background_executor()
                .spawn(async { mandara_services::sleep::reboot_targets() })
                .await;
            let _ = this.update(cx, |_, cx| {
                st(cx).boot = Some(targets);
                cx.notify();
            });
        })
        .detach();
    }

    // ── Status ──────────────────────────────────────────────────────────────

    fn idle_status(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = st(cx);
        let status = s.status.clone();
        let message = s.message.clone();
        let enabled = cfg.idle.enabled;
        let get = |k: &str| {
            status
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .and_then(|v| v.get(k))
                .cloned()
                .unwrap_or(Value::Null)
        };
        let idle_for = get("idle_for_s").as_u64();
        let inhibited: Vec<String> = get("inhibited_by")
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let on_battery = get("power_source").as_str() == Some("battery");
        let keep_awake = inhibited.iter().any(|i| i == "keep-awake");
        let (glyph, title, accent) = match (&status, enabled) {
            (Some(Err(_)), _) => (
                "alert",
                t("Mandara Shell isn't running").to_string(),
                p.warning_amber,
            ),
            (_, false) => (
                "moon",
                t("Idle handling is off").to_string(),
                p.on_surface_variant,
            ),
            _ if keep_awake => ("coffee", t("Kept awake").to_string(), p.warning_amber),
            _ if inhibited.iter().any(|i| i == "media") => (
                "music",
                t("Awake while media plays").to_string(),
                p.tertiary,
            ),
            _ => match idle_for {
                Some(secs) => (
                    "moon",
                    tf("Idle for {time}", &[("time", &clock_label(secs))]),
                    p.secondary,
                ),
                None => ("sun", t("Active").to_string(), p.primary),
            },
        };
        let detail = if !enabled {
            t("Turn it on to fade, lock, turn the screens off and sleep after the times below. Leave it off if hypridle or swayidle handles this.").to_string()
        } else if on_battery {
            t("On battery — the battery timeouts apply").to_string()
        } else {
            t("On mains power — the mains timeouts apply").to_string()
        };
        let caps = get("capabilities");
        let cap = |k: &str| caps.get(k).and_then(Value::as_bool).unwrap_or(false);

        let disc = crate::app::grouped::mark_large(glyph, accent);
        let toggle = super::keyboard::switch("idle-enabled", t("Idle & sleep"), enabled, p)
            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                update_config(cx, move |c| c.idle.enabled = !enabled)
            }));
        let mut badges = div().row().flex_wrap().gap(px(SPACE_6_PX));
        if status.as_ref().is_some_and(Result::is_ok) {
            badges = badges.child(badge(
                if on_battery {
                    t("Battery")
                } else {
                    t("Mains power")
                },
                if on_battery {
                    p.warning_amber
                } else {
                    p.success_emerald
                },
            ));
            // Capabilities are known once the shell's idle client connected.
            if enabled && caps.is_object() {
                badges = badges
                    .child(badge(
                        if cap("idle_notify") {
                            t("Idle detection ✓")
                        } else {
                            t("No idle detection")
                        },
                        if cap("idle_notify") {
                            p.success_emerald
                        } else {
                            p.urgent_coral
                        },
                    ))
                    .child(badge(
                        if cap("output_power") {
                            t("Screen power ✓")
                        } else {
                            t("Screens via compositor")
                        },
                        if cap("output_power") {
                            p.success_emerald
                        } else {
                            p.warning_amber
                        },
                    ));
            }
            if get("dry_run").as_bool() == Some(true) {
                badges = badges.child(badge(t("Dry run"), p.tertiary));
            }
        }
        let actions = div()
            .row()
            .flex_wrap()
            .gap(px(SPACE_8_PX))
            .child(
                button("idle-preview", "sun", t("Preview the fade"), false, p).on_click(
                    cx.listener(|_, _: &ClickEvent, _, cx| {
                        Self::power_command(
                            &["idle", "fade-preview"],
                            tk("Fading — move the mouse to end it"),
                            cx,
                        )
                    }),
                ),
            )
            .child(if keep_awake {
                button("idle-awake", "coffee", t("Stop keeping awake"), true, p).on_click(
                    cx.listener(|_, _: &ClickEvent, _, cx| {
                        Self::power_command(
                            &["idle", "keep-awake", "0"],
                            tk("Idle stages are back on"),
                            cx,
                        )
                    }),
                )
            } else {
                button(
                    "idle-awake",
                    "coffee",
                    t("Keep awake for an hour"),
                    false,
                    p,
                )
                .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                    Self::power_command(
                        &["idle", "keep-awake", KEEP_AWAKE_MIN],
                        tk("Kept awake for an hour"),
                        cx,
                    )
                }))
            })
            .children(message.map(|message| outcome(message, p)));

        let timeline = if enabled {
            self.timeline(&get("stages"), idle_for, p)
        } else {
            None
        };
        card(p)
            .gap(px(SPACE_16_PX))
            .child(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_16_PX))
                    .child(disc)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .row()
                            .flex_col()
                            .gap(px(SPACE_6_PX))
                            .child(
                                div()
                                    .text_size(px(TEXT_18_PX))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .font_features(mandara_ui::fonts::tabular_nums())
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_12_PX))
                                    .line_height(px(LEADING_17_PX))
                                    .text_color(p.on_surface_variant.hsla())
                                    .child(mandara_ui::bidi::paragraph(detail)),
                            )
                            .child(badges),
                    )
                    .child(
                        div()
                            .row()
                            .flex_col()
                            .cross_end()
                            .gap(px(SPACE_4_PX))
                            .child(toggle)
                            .child(
                                div()
                                    .text_size(px(TEXT_11_PX))
                                    .text_color(p.on_surface_variant.hsla())
                                    .child(t("Mandara handles idle")),
                            ),
                    ),
            )
            .when_some(timeline, |el, tl| el.child(tl))
            .child(actions)
            .into_any_element()
    }

    /// The stages ahead on one track: markers at each stage's time, the
    /// idle time so far as the fill.
    fn timeline(
        &self,
        stages: &Value,
        idle_for: Option<u64>,
        p: &MandaraPalette,
    ) -> Option<AnyElement> {
        let stages: Vec<(&'static str, u64, u64)> = stages
            .as_array()?
            .iter()
            .filter(|s| s.get("stage").and_then(Value::as_str) != Some("locked-screens-off"))
            .filter_map(|s| {
                Some((
                    stage_label(s.get("stage")?),
                    s.get("after_s")?.as_u64()?,
                    s.get("in_s")?.as_u64()?,
                ))
            })
            .collect();
        let end = stages.iter().map(|s| s.1).max().filter(|e| *e > 0)?;
        let width = (self.page.column_w - 2.0 * SPACE_18_PX).max(DIM_200_PX);
        let usable = width - TIMELINE_LABEL_W_PX;
        let x_of =
            |secs: u64| TIMELINE_LABEL_W_PX / 2.0 + usable * (secs as f32 / end as f32).min(1.0);
        let fill = x_of(idle_for.unwrap_or(0)) - TIMELINE_LABEL_W_PX / 2.0;
        let mut track = div()
            .relative()
            .w(px(width))
            .h(px(TIMELINE_H_PX))
            .child(
                div()
                    .absolute()
                    .left(px(TIMELINE_LABEL_W_PX / 2.0))
                    .top(px(MARK_PX / 2.0 - TRACK_H_PX / 2.0))
                    .w(px(usable))
                    .h(px(TRACK_H_PX))
                    .rounded_full()
                    .bg(p.surface_container_high.hsla()),
            )
            .child(
                div()
                    .absolute()
                    .left(px(TIMELINE_LABEL_W_PX / 2.0))
                    .top(px(MARK_PX / 2.0 - TRACK_H_PX / 2.0))
                    .w(px(fill.max(0.0)))
                    .h(px(TRACK_H_PX))
                    .rounded_full()
                    .bg(p.primary.hsla()),
            );
        for (label, after, left) in stages {
            let x = x_of(after);
            let passed = left == 0 && idle_for.is_some();
            track = track
                .child(
                    div()
                        .absolute()
                        .left(px(x - MARK_PX / 2.0))
                        .top_0()
                        .size(px(MARK_PX))
                        .rounded_full()
                        .bg(if passed {
                            p.primary.hsla()
                        } else {
                            p.surface_container.hsla()
                        })
                        .border_2()
                        .border_color(p.primary.hsla()),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(x - TIMELINE_LABEL_W_PX / 2.0))
                        .top(px(MARK_PX + SPACE_6_PX))
                        .w(px(TIMELINE_LABEL_W_PX))
                        .row()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .text_size(px(TEXT_11_5_PX))
                                .font_weight(FontWeight::MEDIUM)
                                .child(label),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_11_PX))
                                .font_features(mandara_ui::fonts::tabular_nums())
                                .text_color(p.on_surface_variant.hsla())
                                .child(duration_label(u32::try_from(after).unwrap_or(u32::MAX))),
                        ),
                );
        }
        Some(track.into_any_element())
    }

    // ── Timeouts ────────────────────────────────────────────────────────────

    fn idle_timeouts(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // What the chips get inside their card, beside the other card or alone.
        let two = self.page.column_w >= 2.0 * TIMEOUT_CARD_MIN_W_PX + SPACE_14_PX;
        let card_w = if two { (self.page.column_w - SPACE_14_PX) / 2.0 } else { self.page.column_w };
        let padding = mandara_ui::style::studio_card_metrics().map_or(SPACE_18_PX, |(_, padding)| padding);
        let room = choice::Room::under(card_w - 2.0 * padding);
        let side = |battery: bool, t_: IdleTimeouts, cx: &mut Context<Self>| {
            let row = |stage: &'static str,
                       label: &'static str,
                       current: u32,
                       set: fn(&mut IdleTimeouts, u32),
                       cx: &mut Context<Self>| {
                let mut choices = TIMEOUT_CHOICES_S.to_vec();
                if !choices.contains(&current) {
                    choices.push(current);
                    choices.sort_unstable();
                }
                let items = choices.into_iter().map(|secs| {
                    let id = SharedString::from(format!(
                        "idle-{}-{stage}-{secs}",
                        if battery { "bat" } else { "ac" }
                    ));
                    choice::ChoiceItem::new(id, duration_label(secs), secs == current, cx.listener(move |_, _: &ClickEvent, _, cx| {
                        update_config(cx, move |c| {
                            set(if battery { &mut c.idle.battery } else { &mut c.idle.ac }, secs)
                        });
                    }))
                });
                // One line, or even rows when they don't fit.
                let chips = choice::segmented(room, &choice::GREETER_CHOICE, items.collect(), p);
                div()
                    .row()
                    .flex_col()
                    .gap(px(SPACE_6_PX))
                    .child(
                        div()
                            .text_size(px(TEXT_12_5_PX))
                            .font_weight(FontWeight::MEDIUM)
                            .child(mandara_ui::bidi::paragraph(tr(label))),
                    )
                    .child(div().row().child(chips))
            };
            let lock = row("lock", tk("Lock after"), t_.lock_s, |t, v| t.lock_s = v, cx);
            let screens = match registry::screen_off_locked() {
                None => row(
                    "screens",
                    tk("Turn screens off after"),
                    t_.screen_off_s,
                    |t, v| t.screen_off_s = v,
                    cx,
                ),
                Some(reason) => div()
                    .row()
                    .flex_col()
                    .gap(px(SPACE_6_PX))
                    .child(
                        div()
                            .text_size(px(TEXT_12_5_PX))
                            .font_weight(FontWeight::MEDIUM)
                            .child(mandara_ui::bidi::paragraph(t("Turn screens off after"))),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_11_5_PX))
                            .text_color(p.on_surface_variant.hsla())
                            .child(mandara_ui::bidi::paragraph(tr(reason))),
                    ),
            };
            let sleep = row(
                "sleep",
                tk("Sleep after"),
                t_.suspend_s,
                |t, v| t.suspend_s = v,
                cx,
            );
            card(p)
                .flex_1()
                .child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_10_PX))
                        .child(icon(
                            if battery { "battery" } else { "plug" },
                            ICON_17_PX,
                            p.on_surface_variant,
                        ))
                        .child(
                            div()
                                .text_size(px(TEXT_14_PX))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if battery {
                                    t("On battery")
                                } else {
                                    t("On mains power")
                                }),
                        ),
                )
                .child(lock)
                .child(screens)
                .child(sleep)
        };
        let ac = side(false, cfg.idle.ac, cx);
        let bat = side(true, cfg.idle.battery, cx);
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(group_title(t("Timeouts"), p))
            .child(super::grid::pair(
                self.page.column_w,
                TIMEOUT_CARD_MIN_W_PX,
                SPACE_14_PX,
                ac,
                bat,
            ))
            .into_any_element()
    }

    // ── Your idle commands ──────────────────────────────────────────────────

    fn idle_behaviors(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let stack = self.stack_rows;
        let mut list = div().row().flex_col();
        for (i, b) in cfg.idle.behaviors.iter().enumerate() {
            let name = self.list_field(
                format!("idle-b-{i}-name"),
                &b.name,
                t("Name"),
                Rc::new(move |c, v| {
                    if let Some(b) = c.idle.behaviors.get_mut(i) {
                        b.name = v
                    }
                }),
                cx,
            );
            let after = self.list_field(
                format!("idle-b-{i}-after"),
                &b.timeout_s.to_string(),
                t("seconds"),
                Rc::new(move |c, v| {
                    if let (Some(b), Ok(n)) = (c.idle.behaviors.get_mut(i), v.trim().parse::<u32>())
                    {
                        b.timeout_s = n;
                    }
                }),
                cx,
            );
            let command = self.list_field(
                format!("idle-b-{i}-cmd"),
                &b.command,
                t("command, e.g. brightnessctl set 10%"),
                Rc::new(move |c, v| {
                    if let Some(b) = c.idle.behaviors.get_mut(i) {
                        b.command = v
                    }
                }),
                cx,
            );
            let resume = self.list_field(
                format!("idle-b-{i}-resume"),
                &b.resume_command,
                t("on return (optional), e.g. brightnessctl -r"),
                Rc::new(move |c, v| {
                    if let Some(b) = c.idle.behaviors.get_mut(i) {
                        b.resume_command = v
                    }
                }),
                cx,
            );
            let mut sources = div().row().gap(px(SPACE_4_PX));
            for (src, label) in [
                (PowerSource::Any, tk("Always")),
                (PowerSource::Ac, tk("Mains")),
                (PowerSource::Battery, tk("Battery")),
            ] {
                sources = sources.child(
                    chip(
                        SharedString::from(format!("idle-b-{i}-src-{label}")),
                        tr(label),
                        b.power == src,
                        p,
                    )
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        update_config(cx, move |c| {
                            if let Some(b) = c.idle.behaviors.get_mut(i) {
                                b.power = src;
                            }
                        })
                    })),
                );
            }
            let on = b.enabled;
            list = list.child(
                list_row(i, p)
                    .child(
                        div()
                            .row()
                            .when(stack, |el| el.flex_col())
                            .gap(px(SPACE_8_PX))
                            .items_center()
                            .child(
                                super::keyboard::switch(SharedString::from(format!("idle-b-{i}-on")), if b.name.trim().is_empty() { SharedString::from(t("Behaviour")) } else { SharedString::from(b.name.clone()) }, on, p)
                                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                        update_config(cx, move |c| {
                                            if let Some(b) = c.idle.behaviors.get_mut(i) {
                                                b.enabled = !on;
                                            }
                                        })
                                    })),
                            )
                            .child(div().w(px(DIM_180_PX)).child(name))
                            .child(
                                div()
                                    .row()
                                    .items_center()
                                    .gap(px(SPACE_6_PX))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_12_PX))
                                            .text_color(p.on_surface_variant.hsla())
                                            .child(t("after")),
                                    )
                                    .child(div().w(px(DIM_76_PX)).child(after))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_12_PX))
                                            .text_color(p.on_surface_variant.hsla())
                                            .child(t("s idle")),
                                    ),
                            )
                            .child(sources)
                            .child(div().flex_1())
                            .child(
                                delete_button(SharedString::from(format!("idle-b-{i}-del")), p)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.list_fields.clear();
                                        update_config(cx, move |c| {
                                            if i < c.idle.behaviors.len() {
                                                c.idle.behaviors.remove(i);
                                            }
                                        });
                                    })),
                            ),
                    )
                    .child(command)
                    .child(resume),
            );
        }
        list = list.child(div().row().pt(px(SPACE_8_PX)).child(
            add_button("idle-b-add", t("Add an idle command"), p).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.list_fields.clear();
                    update_config(cx, |c| {
                        c.idle.behaviors.push(IdleBehavior {
                            name: t("Dim the keyboard").into(),
                            timeout_s: 120,
                            command: "brightnessctl --device='*::kbd_backlight' set 0".into(),
                            resume_command: "brightnessctl --device='*::kbd_backlight' -r".into(),
                            ..Default::default()
                        })
                    });
                },
            )),
        ));
        section(
            t("Your idle commands"),
            t(
                "Run anything after some idle time, and something else when you're back. Commands run directly, without a shell — write sh -c '…' for pipes.",
            ),
            list,
            p,
        )
    }

    // ── Session menu ───────────────────────────────────────────────────────

    fn session_menu_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entries = cfg.session_menu.entries.clone();
        let n = entries.len();
        let boot = st(cx).boot.clone();
        let mut list = div().row().flex_col();
        for (i, e) in entries.iter().enumerate() {
            let label = self.list_field(
                format!("menu-{i}-label"),
                &e.label,
                kind_label(e.kind),
                Rc::new(move |c, v| {
                    if let Some(e) = c.session_menu.entries.get_mut(i) {
                        e.label = v
                    }
                }),
                cx,
            );
            let on = e.enabled;
            let arrow = |id: String,
                         glyph: &'static str,
                         enabled: bool,
                         to: usize,
                         cx: &mut Context<Self>| {
                div()
                    .id(SharedString::from(id))
                    .size(px(DIM_28_PX))
                    .flex_none()
                    .rounded_full()
                    .row()
                    .items_center()
                    .justify_center()
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(p.on_surface.with_alpha(ALPHA_8).hsla()))
                    })
                    .when(!enabled, |el| el.opacity(ALPHA_30))
                    .child(icon(glyph, ICON_14_PX, p.on_surface_variant))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if !enabled {
                            return;
                        }
                        this.list_fields.clear();
                        update_config(cx, move |c| {
                            if i < c.session_menu.entries.len() && to < c.session_menu.entries.len()
                            {
                                c.session_menu.entries.swap(i, to);
                            }
                        });
                    }))
            };
            let up = arrow(
                format!("menu-{i}-up"),
                "arrow-up",
                i > 0,
                i.saturating_sub(1),
                cx,
            );
            let down = arrow(format!("menu-{i}-down"), "arrow-down", i + 1 < n, i + 1, cx);
            let removable = matches!(
                e.kind,
                SessionEntryKind::Custom | SessionEntryKind::BootEntry
            );
            let mut row = list_row(i, p).child(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(up)
                    .child(down)
                    .child(super::grouped::mark_any(
                        &entry_icon(e),
                        if e.kind.is_destructive() { p.urgent_coral } else { p.on_surface_variant },
                    ))
                    .child(div().flex_1().min_w(px(DIM_120_PX)).child(label))
                    // Renamed entries keep showing what they do.
                    .when(!e.label.trim().is_empty(), |el| {
                        el.child(badge(tr(kind_label(e.kind)), p.on_surface_variant))
                    })
                    .child(
                        super::keyboard::switch(SharedString::from(format!("menu-{i}-on")), if e.label.trim().is_empty() { SharedString::from(t(kind_label(e.kind))) } else { SharedString::from(e.label.clone()) }, on, p)
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                update_config(cx, move |c| {
                                    if let Some(e) = c.session_menu.entries.get_mut(i) {
                                        e.enabled = !on;
                                    }
                                })
                            })),
                    )
                    .when(removable, |el| {
                        el.child(
                            delete_button(SharedString::from(format!("menu-{i}-del")), p).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.list_fields.clear();
                                    update_config(cx, move |c| {
                                        if i < c.session_menu.entries.len() {
                                            c.session_menu.entries.remove(i);
                                        }
                                    });
                                }),
                            ),
                        )
                    }),
            );
            if e.kind == SessionEntryKind::Custom {
                let command = self.list_field(
                    format!("menu-{i}-cmd"),
                    &e.command,
                    t("command, e.g. systemctl --user restart pipewire"),
                    Rc::new(move |c, v| {
                        if let Some(e) = c.session_menu.entries.get_mut(i) {
                            e.command = v
                        }
                    }),
                    cx,
                );
                row = row.child(command);
            }
            if e.kind == SessionEntryKind::BootEntry {
                let field = self.list_field(
                    format!("menu-{i}-boot"),
                    &e.boot_entry,
                    t("boot entry id, e.g. windows.conf"),
                    Rc::new(move |c, v| {
                        if let Some(e) = c.session_menu.entries.get_mut(i) {
                            e.boot_entry = v.trim().to_string()
                        }
                    }),
                    cx,
                );
                let mut options = div().row().flex_wrap().gap(px(SPACE_4_PX));
                for id in boot
                    .as_ref()
                    .map(|b| b.boot_entries.clone())
                    .unwrap_or_default()
                {
                    let active = id == e.boot_entry;
                    let pick = id.clone();
                    options = options.child(
                        chip(
                            SharedString::from(format!("menu-{i}-boot-{id}")),
                            id.clone(),
                            active,
                            p,
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.list_fields.clear();
                                let pick = pick.clone();
                                update_config(cx, move |c| {
                                    if let Some(e) = c.session_menu.entries.get_mut(i) {
                                        e.boot_entry = pick;
                                    }
                                });
                            },
                        )),
                    );
                }
                row = row.child(field).child(options);
            }
            list = list.child(row);
        }
        let firmware = boot
            .as_ref()
            .map(|b| b.firmware.clone())
            .unwrap_or_default();
        let entries_supported = boot.as_ref().is_some_and(|b| !b.boot_entries.is_empty());
        let adds = div()
            .row()
            .flex_wrap()
            .gap(px(SPACE_8_PX))
            .child(
                add_button("menu-add-cmd", t("Add a command"), p).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.list_fields.clear();
                        update_config(cx, |c| {
                            c.session_menu.entries.push(SessionEntry {
                                kind: SessionEntryKind::Custom,
                                enabled: true,
                                label: t("My command").into(),
                                ..Default::default()
                            })
                        });
                    },
                )),
            )
            .when(entries_supported, |el| {
                el.child(
                    add_button("menu-add-boot", t("Add a boot entry"), p).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.list_fields.clear();
                            update_config(cx, |c| {
                                c.session_menu
                                    .entries
                                    .push(SessionEntry::new(SessionEntryKind::BootEntry, true))
                            });
                        },
                    )),
                )
            })
            .child(
                div()
                    .row()
                    .items_center()
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(match firmware.as_str() {
                        "yes" | "challenge" => {
                            t("Firmware setup restarts are supported here").to_string()
                        }
                        "" => String::new(),
                        _ => t("This machine can't restart into the firmware setup").to_string(),
                    }),
            );
        let (caption, menu) = menu_preview(cfg, p);
        // A standing menu is drawn on the edge of the card, on the side it
        // opens on; one lying in the middle of the screen, across the top.
        let list = div().flex_1().min_w(px(0.0)).child(list);
        let body = match menu_side(cfg) {
            Some(on_left) => {
                let pad = card_padding();
                let rail = div()
                    .flex_none()
                    .self_center()
                    .py(px(SPACE_10_PX))
                    .px(px(SPACE_8_PX))
                    .bg(mandara_ui::glass::recess(p.surface_dim, p).hsla())
                    .map(|el| {
                        if on_left {
                            el.ml(px(-pad)).rounded_r(px(RADIUS_16_PX))
                        } else {
                            el.mr(px(-pad)).rounded_l(px(RADIUS_16_PX))
                        }
                    })
                    .child(menu);
                let row = div().ltr_row().gap(px(SPACE_16_PX));
                if on_left { row.child(rail).child(list) } else { row.child(list).child(rail) }
            }
            None => div()
                .row()
                .flex_col()
                .gap(px(SPACE_12_PX))
                .child(
                    div()
                        .w_full()
                        .py(px(SPACE_14_PX))
                        .rounded(px(RADIUS_16_PX))
                        .bg(mandara_ui::glass::recess(p.surface_dim, p).hsla())
                        .row()
                        .justify_center()
                        .child(menu),
                )
                .child(list),
        };
        section(
            t("Menu entries"),
            t(
                "Choose what the power menu offers and in which order. Built-in entries can be hidden or renamed; your own commands and boot entries can be removed.",
            ),
            div()
                .row()
                .flex_col()
                .gap(px(SPACE_12_PX))
                .child(caption)
                .child(body)
                .child(adds),
            p,
        )
    }

    // ── Hooks ──────────────────────────────────────────────────────────────

    fn hooks_editor(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picking = st(cx).picking_event;
        let history = st(cx).hooks.clone();
        let mut list = div().row().flex_col();
        for (i, rule) in cfg.hooks.rules.iter().enumerate() {
            let command = self.list_field(
                format!("hook-{i}-cmd"),
                &rule.command,
                t("command — e.g. notify-send Locked, mandara:theme mode dark or skill:Focus"),
                Rc::new(move |c, v| {
                    if let Some(r) = c.hooks.rules.get_mut(i) {
                        r.command = v
                    }
                }),
                cx,
            );
            let on = rule.enabled;
            let event = rule.event;
            let mut row = list_row(i, p).child(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(
                        super::keyboard::switch(SharedString::from(format!("hook-{i}-on")), event.id(), on, p)
                            .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                update_config(cx, move |c| {
                                    if let Some(r) = c.hooks.rules.get_mut(i) {
                                        r.enabled = !on;
                                    }
                                })
                            })),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_12_PX))
                            .text_color(p.on_surface_variant.hsla())
                            .child(t("When")),
                    )
                    .child(
                        chip(
                            SharedString::from(format!("hook-{i}-event")),
                            event.id(),
                            picking == Some(i),
                            p,
                        )
                        .child(icon(
                            mandara_ui::bidi::dir_icon("chevron-right"),
                            ICON_11_PX,
                            p.on_surface_variant,
                        ))
                        .on_click(cx.listener(
                            move |_, _: &ClickEvent, _, cx| {
                                let s = st(cx);
                                s.picking_event = if s.picking_event == Some(i) {
                                    None
                                } else {
                                    Some(i)
                                };
                                cx.notify();
                            },
                        )),
                    )
                    .when(event.blocks(), |el| {
                        el.child(badge(t("waits for it"), p.tertiary))
                    })
                    .child(div().flex_1())
                    .child(
                        button(
                            SharedString::from(format!("hook-{i}-test")),
                            "play",
                            t("Test"),
                            false,
                            p,
                        )
                        .on_click(cx.listener(
                            move |_, _: &ClickEvent, _, cx| {
                                // This row's rule only, even while it's switched off.
                                let index = i.to_string();
                                Self::power_command(
                                    &["hooks", "test", event.id(), &index],
                                    tk("Hook ran — see recent runs"),
                                    cx,
                                );
                                st(cx).hooks_at = None;
                            },
                        )),
                    )
                    .child(
                        delete_button(SharedString::from(format!("hook-{i}-del")), p).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.list_fields.clear();
                                st(cx).picking_event = None;
                                update_config(cx, move |c| {
                                    if i < c.hooks.rules.len() {
                                        c.hooks.rules.remove(i);
                                    }
                                });
                            }),
                        ),
                    ),
            );
            if picking == Some(i) {
                row = row.child(self.event_picker(i, event, p, cx));
            }
            list = list.child(row.child(command));
        }
        list = list.child(
            div().row().child(
                add_button("hook-add", t("Add a hook"), p).on_click(cx.listener(
                    |this, _: &ClickEvent, _, cx| {
                        this.list_fields.clear();
                        update_config(cx, |c| {
                            c.hooks.rules.push(HookRule {
                                event: HookEvent::Locked,
                                command: "notify-send Mandara Locked".into(),
                                ..Default::default()
                            })
                        });
                        // Open the new rule's event picker right away.
                        let len = mandara_ui::state::config(cx)
                            .read(cx)
                            .get()
                            .hooks
                            .rules
                            .len();
                        st(cx).picking_event = len.checked_sub(1);
                    },
                )),
            ),
        );

        // After app themes are written: one command per template.
        let mut templates = div().row().flex_col().gap(px(SPACE_6_PX)).child(
            div()
                .text_size(px(TEXT_12_PX))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.on_surface_variant.hsla())
                .child(t("After app themes are written")),
        );
        for (key, command) in cfg.hooks.template_post.clone() {
            let k = key.clone();
            let field = self.list_field(
                format!("tpl-{key}"),
                &command,
                t("command, e.g. pkill -USR1 kitty"),
                Rc::new(move |c, v| {
                    c.hooks.template_post.insert(k.clone(), v);
                }),
                cx,
            );
            let k = key.clone();
            templates = templates.child(
                div()
                    .row()
                    .items_center()
                    .gap(px(SPACE_8_PX))
                    .child(
                        div()
                            .w(px(DIM_90_PX))
                            .flex_none()
                            .child(badge(key.clone(), p.primary)),
                    )
                    .child(div().flex_1().min_w(px(0.0)).child(field))
                    .child(
                        delete_button(SharedString::from(format!("tpl-{key}-del")), p).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.list_fields.clear();
                                let k = k.clone();
                                update_config(cx, move |c| {
                                    c.hooks.template_post.remove(&k);
                                });
                            }),
                        ),
                    ),
            );
        }
        let mut unused = div().row().flex_wrap().gap(px(SPACE_4_PX));
        for key in hooks::TEMPLATE_KEYS
            .iter()
            .copied()
            .filter(|k| !cfg.hooks.template_post.contains_key(*k))
        {
            unused = unused.child(
                chip(SharedString::from(format!("tpl-add-{key}")), key, false, p)
                    .child(icon("plus", ICON_11_PX, p.primary))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.list_fields.clear();
                        update_config(cx, move |c| {
                            c.hooks.template_post.insert(key.to_string(), String::new());
                        });
                    })),
            );
        }
        templates = templates.child(unused);

        // Recent runs.
        let runs: Vec<Value> = history
            .as_ref()
            .and_then(Value::as_array)
            .map(|a| a.iter().take(RECENT_RUNS).cloned().collect())
            .unwrap_or_default();
        let recent = (!runs.is_empty()).then(|| {
            let mut col = div().row().flex_col().gap(px(SPACE_4_PX)).child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.on_surface_variant.hsla())
                    .child(t("Recent runs")),
            );
            for r in runs {
                let ok = r.get("code").and_then(Value::as_i64) == Some(0);
                let timed_out = r.get("timed_out").and_then(Value::as_bool).unwrap_or(false);
                let (glyph, color, note) = if ok {
                    ("check", p.success_emerald, String::new())
                } else if timed_out {
                    ("timer", p.warning_amber, t("timed out").to_string())
                } else {
                    (
                        "alert",
                        p.urgent_coral,
                        r.get("error")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| {
                                tf(
                                    "exit {code}",
                                    &[("code", &r.get("code").cloned().unwrap_or(Value::Null))],
                                )
                            }),
                    )
                };
                col = col.child(
                    div()
                        .row()
                        .items_center()
                        .gap(px(SPACE_8_PX))
                        .text_size(px(TEXT_12_PX))
                        .child(icon(glyph, ICON_13_PX, color))
                        .child(
                            div()
                                .w(px(DIM_150_PX))
                                .flex_none()
                                .text_color(p.on_surface_variant.hsla())
                                .child(
                                    r.get("event")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_string(),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .font_family("monospace")
                                .child(
                                    r.get("command")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_string(),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_features(mandara_ui::fonts::tabular_nums())
                                .text_color(p.on_surface_variant.hsla())
                                .child(format!(
                                    "{} ms",
                                    r.get("duration_ms").and_then(Value::as_u64).unwrap_or(0)
                                )),
                        )
                        .when(!note.is_empty(), |el| {
                            el.child(div().flex_none().text_color(color.hsla()).child(note))
                        }),
                );
            }
            col
        });
        section(
            t("Your hooks"),
            t(
                "Run a command when something happens. Event details arrive as environment variables (MANDARA_EVENT, MANDARA_WALLPAPER, MANDARA_BATTERY_PERCENT…), never inside the command line. Before-logout, restart, shutdown and sleep hooks finish before the action.",
            ),
            div()
                .row()
                .flex_col()
                .gap(px(SPACE_16_PX))
                .child(list)
                .child(templates)
                .when_some(recent, |el, r| el.child(r)),
            p,
        )
    }

    fn event_picker(
        &mut self,
        i: usize,
        current: HookEvent,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut col = div()
            .row()
            .flex_col()
            .gap(px(SPACE_8_PX))
            .p(px(SPACE_10_PX))
            .rounded(px(RADIUS_14_PX))
            .bg(mandara_ui::glass::recess(p.surface_dim, p).hsla());
        for (group, events) in EVENT_GROUPS {
            let mut chips = div().row().flex_wrap().gap(px(SPACE_4_PX));
            for e in events.iter().copied() {
                chips = chips.child(
                    chip(
                        SharedString::from(format!("hook-{i}-pick-{}", e.id())),
                        e.id(),
                        e == current,
                        p,
                    )
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        st(cx).picking_event = None;
                        update_config(cx, move |c| {
                            if let Some(r) = c.hooks.rules.get_mut(i) {
                                r.event = e;
                            }
                        });
                    })),
                );
            }
            col = col.child(
                div()
                    .row()
                    .flex_col()
                    .gap(px(SPACE_4_PX))
                    .child(
                        div()
                            .text_size(px(TEXT_11_PX))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.on_surface_variant.hsla())
                            .child(mandara_ui::bidi::paragraph(tr(group))),
                    )
                    .child(chips),
            );
        }
        col.into_any_element()
    }
}

// ── Small building blocks ──────────────────────────────────────────────────

/// Row `i` of an editable list, a hairline between it and the row before.
fn list_row(i: usize, p: &MandaraPalette) -> gpui::Div {
    div()
        .py(px(SPACE_10_PX))
        .when(i > 0, |el| el.border_t_1().border_color(super::grouped::hairline(p)))
        .row()
        .flex_col()
        .gap(px(SPACE_8_PX))
}

fn delete_button(id: SharedString, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    use mandara_ui::components::buttons::{Ink, designed};
    let hover = p.urgent_coral.with_alpha(ALPHA_14);
    let id = gpui::ElementId::from(id);
    let el = div().id(id.clone()).size(px(DIM_32_PX)).flex_none();
    designed(
        el,
        id,
        DIM_32_PX,
        true,
        Ink {
            bg: None,
            hover,
            outline: None,
        },
        Some(p),
        |el| el.rounded_full().hover(move |s| s.bg(hover.hsla())),
    )
    .row()
    .items_center()
    .justify_center()
    .cursor_pointer()
    .child(icon("trash", ICON_15_PX, p.on_surface_variant))
}

fn add_button(id: &'static str, label: &str, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    use mandara_ui::components::buttons::{Ink, designed};
    let fill = p.primary.with_alpha(ALPHA_14);
    // The classic button has no hover; the designs deepen its tint.
    let el = div().id(id).h(px(DIM_34_PX)).px(px(SPACE_14_PX));
    designed(
        el,
        id,
        DIM_34_PX,
        false,
        Ink {
            bg: Some(fill),
            hover: fill.mix(p.primary, ALPHA_8),
            outline: None,
        },
        Some(p),
        |el| el.rounded_full().bg(fill.hsla()),
    )
    .row()
    .items_center()
    .gap(px(SPACE_6_PX))
    .cursor_pointer()
    .text_color(p.primary.hsla())
    .font_weight(FontWeight::MEDIUM)
    .child(icon("plus", ICON_14_PX, p.primary))
    .child(label.to_string())
}

/// A titled group: title, then a card with a help line and the body.
fn section(title: &str, help: &str, body: gpui::Div, p: &MandaraPalette) -> AnyElement {
    div()
        .row()
        .flex_col()
        .gap(px(SPACE_10_PX))
        .child(group_title(title.to_string(), p))
        .child(
            card(p)
                .child(
                    div()
                        .text_size(px(TEXT_12_PX))
                        .line_height(px(LEADING_17_PX))
                        .text_color(p.on_surface_variant.hsla())
                        .child(mandara_ui::bidi::paragraph(help.to_string())),
                )
                .child(body),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_naturally() {
        assert_eq!(duration_label(0), "Never");
        assert_eq!(duration_label(45), "45 s");
        assert_eq!(duration_label(600), "10 min");
        assert_eq!(duration_label(90), "1 min 30 s");
        assert_eq!(duration_label(7200), "2 h");
        assert_eq!(clock_label(125), "2:05");
    }

    #[test]
    fn every_hook_event_is_pickable_once() {
        let mut seen: Vec<HookEvent> = EVENT_GROUPS
            .iter()
            .flat_map(|(_, e)| e.iter().copied())
            .collect();
        let total = seen.len();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), total, "an event is listed twice");
        assert_eq!(
            total,
            HookEvent::ALL.len(),
            "an event is missing from the picker"
        );
    }

    #[test]
    fn timeout_chips_are_sorted_and_start_with_never() {
        assert_eq!(TIMEOUT_CHOICES_S[0], 0);
        assert!(TIMEOUT_CHOICES_S.windows(2).all(|w| w[0] < w[1]));
    }
}

/// The menu as it will open, in miniature: what to say about it, and its
/// drawing.
fn menu_preview(cfg: &ShellConfig, p: &MandaraPalette) -> (AnyElement, AnyElement) {
    let menu = &cfg.session_menu;
    let visible: Vec<&SessionEntry> = menu.visible().collect();
    let tiles = visible.iter().enumerate().map(|(i, e)| {
        let selected = e.kind.id() == menu.default_action;
        let (bg, fg) = if selected {
            if e.kind.is_destructive() {
                (p.urgent_coral, p.on_primary)
            } else {
                (p.primary, p.on_primary)
            }
        } else {
            (p.surface_container_high, p.on_surface)
        };
        div()
            .relative()
            .size(px(MINI_TILE_PX))
            .flex_none()
            .rounded(px(RADIUS_10_PX))
            .bg(bg.hsla())
            .row()
            .items_center()
            .justify_center()
            .child(any_icon(&entry_icon(e), MINI_ICON_PX, fg))
            .when(menu.show_shortcuts && i < 9, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(1.0))
                        .inset_end(px(SPACE_3_PX))
                        .text_size(px(TEXT_9_5_PX))
                        .text_color(fg.with_alpha(ALPHA_70).hsla())
                        .child((i + 1).to_string()),
                )
            })
    });
    let grid = menu.style == SessionMenuStyle::Grid;
    let cards = menu.style == SessionMenuStyle::Cards;
    let cols = usize::from(menu.grid_columns).clamp(1, visible.len().max(1));
    // Cards: separate tiles with wider gaps, up to five to a line.
    let per_line = visible.len().clamp(1, MINI_CARDS_PER_LINE);
    let line_px = |count: usize| count as f32 * (MINI_TILE_PX + SPACE_10_PX) - SPACE_10_PX;
    let body = match menu.style {
        SessionMenuStyle::Grid => div()
            .w(px(cols as f32 * (MINI_TILE_PX + SPACE_6_PX)))
            .row()
            .flex_wrap()
            .gap(px(SPACE_6_PX))
            .children(tiles),
        SessionMenuStyle::Cards if menu.cards_layout == SessionCardsLayout::Row => div()
            .w(px(line_px(per_line)))
            .row()
            .flex_wrap()
            .justify_center()
            .gap(px(SPACE_10_PX))
            .children(tiles),
        SessionMenuStyle::Cards => div()
            .h(px(line_px(per_line)))
            .row()
            .flex_col()
            .flex_wrap()
            .justify_center()
            .gap(px(SPACE_10_PX))
            .children(tiles),
        SessionMenuStyle::Dock => div().row().flex_col().gap(px(SPACE_6_PX)).children(tiles),
    };
    let hint = match visible.iter().find(|e| e.kind.id() == menu.default_action) {
        Some(e) => tf("Opens on “{entry}”", &[("entry", &entry_label(e))]),
        None => t("Opens on the first entry").to_string(),
    };
    let title = if grid {
        t("Grid").to_string()
    } else if cards {
        let layout = registry::MENU_CARD_LAYOUTS
            .iter()
            .find(|(id, _)| *id == menu.cards_layout.id())
            .map_or("", |(_, label)| t(label));
        format!("{} · {layout}", t("Cards"))
    } else {
        let position = registry::MENU_POSITIONS
            .iter()
            .find(|(id, _)| *id == menu.position.id())
            .map_or("", |(_, label)| t(label));
        format!("{} · {position}", t("Edge dock"))
    };
    let place = (menu.style == SessionMenuStyle::Dock)
        .then(|| position_note(cfg, menu.position))
        .flatten();
    let caption = div()
        .row()
        .flex_col()
        .gap(px(SPACE_4_PX))
        .child(
            div()
                .text_size(px(TEXT_13_PX))
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .child(
            div()
                .text_size(px(TEXT_12_PX))
                .text_color(p.on_surface_variant.hsla())
                .child(hint),
        )
        .when_some(place, |el, note| {
            el.child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(t(note)),
            )
        })
        .when(menu.hold_to_confirm, |el| {
            el.child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(tf(
                        "Hold {ms} ms to log out, restart or shut down",
                        &[("ms", &menu.hold_ms)],
                    )),
            )
        });
    (caption.into_any_element(), body.into_any_element())
}

/// The side of the screen a standing menu opens on (`true`: left); `None`
/// for a grid or a row of cards, which open in the middle. A menu hanging
/// from the top or bottom centre stands too, and is drawn on the far edge.
fn menu_side(cfg: &ShellConfig) -> Option<bool> {
    let menu = &cfg.session_menu;
    match menu.style {
        SessionMenuStyle::Grid => None,
        SessionMenuStyle::Cards => (menu.cards_layout != SessionCardsLayout::Row).then_some(false),
        SessionMenuStyle::Dock => Some(match menu.position {
            SessionMenuPosition::Left => true,
            SessionMenuPosition::Side => cfg.sidebar_on_right(),
            SessionMenuPosition::Right | SessionMenuPosition::Top | SessionMenuPosition::Bottom => false,
        }),
    }
}

/// How a top or bottom dock meets `cfg`'s bar (`tk` text for the preview),
/// so the choice explains itself when the bar can't take it: joined, a card
/// under a floating bar, or the bare screen edge when the bar is elsewhere.
fn position_note(cfg: &ShellConfig, position: SessionMenuPosition) -> Option<&'static str> {
    use mandara_config::BarPosition;
    let edge = match position {
        SessionMenuPosition::Top => BarPosition::Top,
        SessionMenuPosition::Bottom => BarPosition::Bottom,
        _ => return None,
    };
    Some(
        if edge == BarPosition::Bottom && cfg.dock_bottom_clearance().is_some() {
            tk("The dock holds the bottom edge; popups there stay cards")
        } else if cfg.bar().position != edge {
            if edge == BarPosition::Top {
                tk("The bar isn't at the top, so the dock hangs from the screen edge")
            } else {
                tk("The bar isn't at the bottom, so the dock rises from the screen edge")
            }
        } else if cfg.bar_layout().is_attached() {
            tk("Joined to the bar, as one piece with it")
        } else {
            tk("A floating bar has no edge to join, so the dock opens as a card next to it")
        },
    )
}

#[cfg(test)]
mod position_tests {
    use super::*;
    use mandara_config::{BarLayout, BarPosition};

    #[test]
    fn a_standing_menu_is_drawn_on_the_side_it_opens_on() {
        let mut cfg = ShellConfig::default();
        cfg.session_menu.style = SessionMenuStyle::Dock;
        for (position, left) in [(SessionMenuPosition::Left, true), (SessionMenuPosition::Right, false), (SessionMenuPosition::Side, cfg.sidebar_on_right())] {
            cfg.session_menu.position = position;
            assert_eq!(menu_side(&cfg), Some(left), "{position:?}");
        }
        cfg.session_menu.style = SessionMenuStyle::Grid;
        assert_eq!(menu_side(&cfg), None, "a grid lies across the top");
        cfg.session_menu.style = SessionMenuStyle::Cards;
        cfg.session_menu.cards_layout = SessionCardsLayout::Row;
        assert_eq!(menu_side(&cfg), None);
    }

    #[test]
    fn the_preview_says_how_a_centred_dock_meets_the_bar() {
        let mut cfg = ShellConfig::default();
        cfg.bar_mut().position = BarPosition::Top;
        cfg.bar_mut().layout = BarLayout::MinimalEdge;
        assert_eq!(position_note(&cfg, SessionMenuPosition::Side), None);
        assert_eq!(
            position_note(&cfg, SessionMenuPosition::Top),
            Some("Joined to the bar, as one piece with it")
        );
        assert_eq!(
            position_note(&cfg, SessionMenuPosition::Bottom),
            Some("The bar isn't at the bottom, so the dock rises from the screen edge")
        );
        cfg.bar_mut().layout = BarLayout::FloatingPills;
        assert_eq!(
            position_note(&cfg, SessionMenuPosition::Top),
            Some("A floating bar has no edge to join, so the dock opens as a card next to it")
        );
        cfg.bar_mut().position = BarPosition::Left;
        assert_eq!(
            position_note(&cfg, SessionMenuPosition::Top),
            Some("The bar isn't at the top, so the dock hangs from the screen edge")
        );
        cfg.bar_mut().position = BarPosition::Bottom;
        cfg.bar_mut().layout = BarLayout::MinimalEdge;
        cfg.plugins.enabled.push("dock".into());
        assert_eq!(
            position_note(&cfg, SessionMenuPosition::Bottom),
            Some("The dock holds the bottom edge; popups there stay cards")
        );
        // Every position has a label in the Studio choice.
        for p in SessionMenuPosition::ALL {
            assert!(
                registry::MENU_POSITIONS.iter().any(|(id, _)| *id == p.id()),
                "{p:?}"
            );
        }
    }

    #[test]
    fn the_cards_style_locks_the_position_and_unlocks_its_layout() {
        use mandara_config::power::SessionCardsLayout;
        let setting = |path: &str| {
            registry::settings()
                .iter()
                .find(|s| s.path == path)
                .unwrap_or_else(|| panic!("{path}"))
        };
        let (position, layout) = (
            setting("/session_menu/position"),
            setting("/session_menu/cards_layout"),
        );
        let mut cfg = ShellConfig::default();
        assert_eq!(
            registry::locked(position, &cfg),
            None,
            "the dock picks its position"
        );
        assert_eq!(registry::locked(layout, &cfg), Some("For the Cards style"));
        cfg.session_menu.style = SessionMenuStyle::Cards;
        assert_eq!(
            registry::locked(position, &cfg),
            Some("The cards always open in the middle of the screen")
        );
        assert_eq!(registry::locked(layout, &cfg), None);
        cfg.session_menu.style = SessionMenuStyle::Grid;
        assert_eq!(
            registry::locked(position, &cfg),
            Some("The grid always opens in the middle")
        );
        for l in SessionCardsLayout::ALL {
            assert!(
                registry::MENU_CARD_LAYOUTS
                    .iter()
                    .any(|(id, _)| *id == l.id()),
                "{l:?}"
            );
        }
    }
}
