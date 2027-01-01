//! Network plugin (NetworkManager): connectivity icon in the bar (or a chip
//! with the network's name and / or its signal, `bar_style`); a panel
//! with the current connection as a hero (signal, band, live throughput),
//! the Wi-Fi radio switch, rescan, saved VPNs with a connect switch, and
//! nearby networks with signal bars, lock badges and connect / disconnect
//! actions.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::SharedString;
use gpui::{AnyElement, App, Bounds, FontWeight, InteractiveElement as _, IntoElement, ParentElement, StatefulInteractiveElement as _, Styled, UniformListScrollHandle, div, prelude::FluentBuilder as _, px, size, uniform_list};
use mandara_config::ShellConfig;
use mandara_config::bar_display::{BarDisplay, NETWORK_BAR_WIDTH, NETWORK_BAR_WIDTH_RANGE, NetworkBar};
use mandara_core::{ToGpui, oklab_gradient};
use mandara_i18n::{Lang, t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PanelCx, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::nm_admin::{self, DbusNm, VpnInfo};
use mandara_services::network::{AccessPoint, Connectivity, NetworkCommand, NetworkState, strength_tier};
use mandara_theme::MandaraPalette;
use serde_json::json;

use super::bar_chip;
use super::panel_fx::{
    self, ANGLE_DIAGONAL_DEG, Cached, header_h, PanelShape, section_h_px, WASH_SOFT, empty_state, header, partner, percent_text, pill_button, readable, section,
    signal_bars, wash,
};
use super::settings_cache::{ConfigSettings, SettingsCache};
use crate::bidi::Bidi as _;
use crate::hub::Domains;
use super::{domain_view, domain_view_observing, json, on_panel_shown};
use crate::fonts::tabular_nums;
use crate::hub::hub;
use crate::icons::icon;
use crate::kit::{icon_button, reveal, reveal_box, text};
use crate::state::update_config;
use crate::widgets::system::format_bytes;

mod material;

pub const ID: &str = "network";

const PANEL_W: f32 = 372.0;
/// Panel height before the first layout pass.
const INITIAL_PANEL_H: f32 = 360.0;
const PAD: f32 = 14.0;
const HERO_H: f32 = 96.0;
const ROW_H: f32 = 48.0;
/// Network rows kept in view when the screen is too low for all that
/// `networks_shown` asks for; below that, the VPNs scroll with them.
const MIN_NETWORKS_IN_VIEW: usize = 3;
/// Other Wi-Fi network rows visible at once (`networks_shown`); every network
/// in range stays reachable by scrolling the list.
pub const DEFAULT_NETWORKS_SHOWN: i64 = 7;
pub const NETWORKS_SHOWN_RANGE: (i64, i64) = (1, 20);
/// Saved VPNs listed (`vpns_shown`).
pub const DEFAULT_VPNS_SHOWN: i64 = 4;
pub const VPNS_SHOWN_RANGE: (i64, i64) = (1, 20);
/// While the panel is open, saved VPNs are read again this often, so
/// profiles imported or removed elsewhere show up (a change in the
/// connected set reloads at once).
const VPN_REFRESH: Duration = Duration::from_secs(5);
/// Opening the panel looks for networks at most this often.
const SCAN_COOLDOWN: Duration = Duration::from_secs(15);
const GAP: f32 = 12.0;
/// Height of the "no networks" empty state.
const EMPTY_LIST_H: f32 = 96.0;
/// Gap between the networks section label and its list.
const LIST_LABEL_GAP_PX: f32 = 4.0;
/// Gap between the header controls.
const CONTROLS_GAP_PX: f32 = 6.0;
/// Rescan button side.
const SCAN_BUTTON_PX: f32 = 30.0;
/// Bar status glyph and its alpha while disconnected.
const BAR_ICON_PX: f32 = 15.0;
const BAR_OFFLINE_ALPHA: f32 = 0.6;
/// Fixed width of a chip's strength figure, so `9%` → `10%` never shifts
/// its neighbours.
const BAR_STRENGTH_W_PX: f32 = 28.0;
/// Signal strength is reported in percent.
const PERCENT: f32 = 100.0;

/// Lower bounds of the 6 GHz and 5 GHz Wi-Fi bands.
const BAND_6GHZ_FROM_MHZ: u32 = 5900;
const BAND_5GHZ_FROM_MHZ: u32 = 4900;

/// Throughput sampling cadence while the panel is visible.
const RATE_EVERY: Duration = Duration::from_secs(1);
/// Shortest interval used to divide byte deltas (guards tiny `dt`).
const RATE_MIN_DT_S: f64 = 0.1;

// Hero card.
/// Hero background: OKLCH lightness of the primary / tertiary stops and
/// `(share of chroma kept, chroma cap)` per stop, on dark and light themes.
const HERO_DARK_L: (f32, f32) = (0.29, 0.22);
const HERO_DARK_CHROMA: ((f32, f32), (f32, f32)) = ((0.55, 0.07), (0.5, 0.055));
const HERO_LIGHT_L: (f32, f32) = (0.93, 0.955);
const HERO_LIGHT_CHROMA: ((f32, f32), (f32, f32)) = ((0.35, 0.045), (0.3, 0.035));
/// Hero gradient angle.
const HERO_ANGLE_DEG: f32 = 125.0;
const HERO_PAD_X_PX: f32 = 14.0;
const HERO_GAP_PX: f32 = 14.0;
const HERO_GLYPH_PX: f32 = 52.0;
const HERO_ICON_PX: f32 = 24.0;
/// Disconnected glyph wash `(start, end)` alphas.
const HERO_IDLE_WASH: (f32, f32) = (0.1, 0.06);
const HERO_TITLE_PX: f32 = 16.0;
const HERO_LINE_GAP_PX: f32 = 2.0;
const RATES_TOP_PX: f32 = 4.0;
const RATES_GAP_PX: f32 = 12.0;
const RATE_ARROW_GAP_PX: f32 = 4.0;

// Access point rows.
const ROW_PAD_X_PX: f32 = 10.0;
/// End padding on rows: keeps the trailing Connect control and VPN switch
/// clear of the scrollbar beside them. One lane: the sections' own bar takes
/// its room from the list's width.
const ROW_END_PAD_PX: f32 = ROW_PAD_X_PX.max(crate::scrollbar::HIT_W_PX + crate::kit::tokens::XS);
const ROW_RADIUS_PX: f32 = 12.0;
const ROW_GAP_PX: f32 = 12.0;
const ROW_BARS_W_PX: f32 = 18.0;
const ROW_DETAIL_GAP_PX: f32 = 4.0;
const LOCK_ICON_PX: f32 = 10.0;
/// VPN row glyph, centred in the signal-bars column.
const VPN_ICON_PX: f32 = 16.0;

pub fn status_icon(state: &NetworkState) -> &'static str {
    match state.connectivity {
        Connectivity::Ethernet => "ethernet",
        Connectivity::Wifi => {
            const TIERS: [&str; 5] = ["wifi-0", "wifi-1", "wifi-2", "wifi-3", "wifi-4"];
            TIERS[usize::from(strength_tier(state.strength)).min(TIERS.len() - 1)]
        }
        _ if !state.wifi_enabled => "wifi-off",
        _ => "wifi-0",
    }
}

fn request(cx: &mut App, command: NetworkCommand) -> Result<Output, String> {
    let service = hub(cx).read(cx).network_service.clone().ok_or("network service unavailable")?;
    Ok(Output::Pending(service.request(command)))
}

/// Whether opening the panel looks for networks again.
/// When a Network panel last looked for networks: one time for the panels of
/// every bar, which all hear of an opening.
#[derive(Default)]
struct LastScan(Option<Instant>);

impl gpui::Global for LastScan {}

/// The panel opened or closed: opening it looks for networks.
fn panel_shown(open: bool, cx: &mut App) {
    let now = Instant::now();
    if open && hub(cx).read(cx).network.wifi_enabled && scan_due(cx.default_global::<LastScan>().0, now) {
        cx.set_global(LastScan(Some(now)));
        send(cx, NetworkCommand::Scan);
    }
}

fn scan_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.saturating_duration_since(last) >= SCAN_COOLDOWN)
}

fn send(cx: &mut App, command: NetworkCommand) {
    if let Some(s) = hub(cx).read(cx).network_service.clone() {
        s.send(command);
    }
}

/// Joins `ssid`, and says so when that fails.
fn join(ssid: String, cx: &mut App) {
    let Some(service) = hub(cx).read(cx).network_service.clone() else { return };
    let answer = service.request(NetworkCommand::Connect { ssid: ssid.clone(), password: None });
    cx.spawn(async move |cx| {
        if let Ok(Err(why)) = answer.recv().await {
            cx.update(|cx| {
                let summary = tf("Couldn't connect to {host}", &[("host", &ssid)]);
                super::notifications::send(cx, mandara_services::NotificationCommand::Post { app: t("Network").into(), icon: "wifi-off".into(), summary, body: why });
            });
        }
    })
    .detach();
}

/// A small pill switch (shared with other plugins).
pub fn switch(on: bool, palette: &MandaraPalette) -> impl IntoElement {
    panel_fx::switch(on, palette)
}

fn band(ap: &AccessPoint) -> &'static str {
    if ap.frequency_mhz > BAND_6GHZ_FROM_MHZ {
        "6 GHz"
    } else if ap.frequency_mhz > BAND_5GHZ_FROM_MHZ {
        "5 GHz"
    } else {
        "2.4 GHz"
    }
}

// ── Live throughput (from sysfs counters of the default-route interface) ─

#[derive(Default)]
struct Rates {
    iface: Option<String>,
    last: Option<(u64, u64, Instant)>,
    down: f64,
    up: f64,
    /// [`watch_rates`] is reading them.
    watched: bool,
    down_text: Cached<u64>,
    up_text: Cached<u64>,
}

#[cfg(target_os = "freebsd")]
fn default_iface() -> Option<String> {
    mandara_services::freebsd::net::default_interface()
}

#[cfg(target_os = "freebsd")]
fn counters(iface: &str) -> Option<(u64, u64)> {
    mandara_services::freebsd::net::traffic().into_iter().find(|(name, _, _)| name == iface).map(|(_, rx, tx)| (rx, tx))
}

#[cfg(not(target_os = "freebsd"))]
fn default_iface() -> Option<String> {
    std::fs::read_to_string("/proc/net/route")
        .ok()?
        .lines()
        .skip(1)
        .find(|l| l.split_whitespace().nth(1) == Some("00000000"))
        .and_then(|l| l.split_whitespace().next())
        .map(str::to_string)
}

#[cfg(not(target_os = "freebsd"))]
fn counters(iface: &str) -> Option<(u64, u64)> {
    let read = |f: &str| std::fs::read_to_string(format!("/sys/class/net/{iface}/statistics/{f}")).ok()?.trim().parse::<u64>().ok();
    Some((read("rx_bytes")?, read("tx_bytes")?))
}

/// One blocking read of the default-route interface and its counters.
fn read_counters() -> (Option<String>, Option<(u64, u64)>) {
    let iface = default_iface();
    let counters = iface.as_deref().and_then(counters);
    (iface, counters)
}

impl Rates {
    /// Folds a read taken at `now` into the rates; whether they read
    /// differently, or can be shown for the first time.
    fn apply(&mut self, (iface, counters): (Option<String>, Option<(u64, u64)>), now: Instant) -> bool {
        let before = (self.down as u64, self.up as u64);
        if iface != self.iface {
            self.iface = iface;
            self.last = None;
        }
        let Some((rx, tx)) = counters else { return false };
        let first = self.last.is_none();
        if let Some((prx, ptx, at)) = self.last {
            let dt = now.duration_since(at).as_secs_f64().max(RATE_MIN_DT_S);
            self.down = rx.saturating_sub(prx) as f64 / dt;
            self.up = tx.saturating_sub(ptx) as f64 / dt;
        }
        self.last = Some((rx, tx, now));
        let now = (self.down as u64, self.up as u64);
        first || before != now && (rate(&before.0) != rate(&now.0) || rate(&before.1) != rate(&now.1))
    }
}

/// Reads the throughput every [`RATE_EVERY`] while the panel `shows`, off
/// the UI thread (sysfs reads never block a frame), and the saved VPNs when
/// they are due. The calling view is drawn again only for a number that
/// reads differently.
fn watch_rates(rates: &Rc<RefCell<Rates>>, vpns: &Rc<RefCell<Vpns>>, panel: &PanelCx, window: &gpui::Window, cx: &mut App) {
    if std::mem::replace(&mut rates.borrow_mut().watched, true) {
        return;
    }
    let (view, panel) = (window.current_view(), panel.downgrade());
    let (rates, vpns) = (rates.clone(), vpns.clone());
    cx.spawn(async move |cx| {
        while panel.progress().is_some_and(|p| p > 0.0) {
            let read = cx.background_executor().spawn(async { read_counters() }).await;
            let changed = rates.borrow_mut().apply(read, Instant::now());
            cx.update(|cx| {
                load_vpns(&vpns, view, cx);
                if changed {
                    cx.notify(view);
                }
            });
            cx.background_executor().timer(RATE_EVERY).await;
        }
        rates.borrow_mut().watched = false;
    })
    .detach();
}

fn rate(bytes_per_sec: &u64) -> String {
    tf("{size}/s", &[("size", &format_bytes(*bytes_per_sec))])
}

// ── VPNs (saved NetworkManager VPN and WireGuard profiles) ───────────────

/// The panel's VPN list, read off the UI thread while the panel is open.
#[derive(Default)]
struct Vpns {
    list: Vec<VpnInfo>,
    /// When the list was last read, and the connected VPNs it was read for.
    read: Option<(Instant, Vec<String>)>,
    in_flight: bool,
    /// Profiles (uuids) being switched.
    busy: HashSet<String>,
    /// The last failed switch: `(uuid, message)`, shown on its row.
    error: Option<(String, String)>,
}

/// Runs blocking NetworkManager work on its own thread (as the `network vpn`
/// commands do) and hands the result to `done` on the UI thread.
fn nm_work<T: Send + 'static>(cx: &mut App, f: impl FnOnce(&DbusNm) -> anyhow::Result<T> + Send + 'static, done: impl FnOnce(anyhow::Result<T>, &mut App) + 'static) {
    let (tx, rx) = async_channel::bounded(1);
    // A thread that fails to start drops `tx`, which ends the wait below.
    let _ = std::thread::Builder::new().name("mandara-nm".into()).spawn(move || {
        let _ = tx.send_blocking(DbusNm::connect().and_then(|nm| f(&nm)));
    });
    cx.spawn(async move |cx| {
        let result = rx.recv().await.unwrap_or_else(|_| Err(anyhow::anyhow!(t("The service did not reply"))));
        cx.update(|cx| done(result, cx));
    })
    .detach();
}

/// Reads the saved VPNs when the connected set changed or the list is
/// older than [`VPN_REFRESH`]; re-renders the calling view when it lands.
fn load_vpns(vpns: &Rc<RefCell<Vpns>>, view: gpui::EntityId, cx: &mut App) {
    {
        let connected = &hub(cx).read(cx).network.vpns;
        let mut v = vpns.borrow_mut();
        if v.in_flight || v.read.as_ref().is_some_and(|(at, seen)| seen == connected && at.elapsed() < VPN_REFRESH) {
            return;
        }
        v.in_flight = true;
        v.read = Some((Instant::now(), connected.clone()));
    }
    let vpns = vpns.clone();
    nm_work(cx, |nm| nm_admin::vpns(nm), move |result, cx| {
        {
            let mut v = vpns.borrow_mut();
            v.in_flight = false;
            // Without NetworkManager the section stays hidden.
            let list = result.unwrap_or_default();
            if v.list == list {
                return;
            }
            v.list = list;
        }
        cx.notify(view);
    });
}

/// Connects a VPN that is off, or disconnects one that is on or connecting;
/// connecting remembers it for `network vpn up`. Runs from a click, so the
/// panel's `view` is captured at render time: `Window::current_view` only
/// answers while a view renders and panics in an event handler.
fn switch_vpn(vpns: &Rc<RefCell<Vpns>>, vpn: &VpnInfo, view: gpui::EntityId, cx: &mut App) {
    let uuid = vpn.uuid.clone();
    {
        let mut v = vpns.borrow_mut();
        if !v.busy.insert(uuid.clone()) {
            return;
        }
        v.error = None;
    }
    let up = !(vpn.active || vpn.connecting);
    if up {
        let name = vpn.name.clone();
        update_config(cx, move |c| c.network.last_vpn = Some(name));
    }
    // Show "Connecting…" on the row right away.
    cx.notify(view);
    let vpns = vpns.clone();
    let id = uuid.clone();
    nm_work(cx, move |nm| nm_admin::vpn_set(nm, &id, up), move |result, cx| {
        {
            let mut v = vpns.borrow_mut();
            v.busy.remove(&uuid);
            // Read again at once: the profile is now connecting or off.
            v.read = None;
            if let Err(e) = result {
                v.error = Some((uuid, format!("{e:#}")));
            }
        }
        cx.notify(view);
    });
}

/// What a VPN's plugin is called on its row.
fn vpn_kind_label(kind: &str) -> &str {
    match kind {
        "wireguard" => "WireGuard",
        "openvpn" => "OpenVPN",
        other => other,
    }
}

fn vpn_row(i: usize, vpn: &VpnInfo, vpns: &Rc<RefCell<Vpns>>, view: gpui::EntityId, palette: &MandaraPalette) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let hover = wash(WASH_SOFT, palette);
    let (busy, error) = {
        let v = vpns.borrow();
        (v.busy.contains(&vpn.uuid), v.error.as_ref().filter(|(u, _)| *u == vpn.uuid).map(|(_, e)| e.clone()))
    };
    let status: SharedString = match (&error, vpn.active, vpn.connecting || busy) {
        (Some(e), _, _) => e.clone().into(),
        (None, true, _) => t("Connected").into(),
        (None, false, true) => t("Connecting…").into(),
        (None, false, false) => t("Off").into(),
    };
    let on = vpn.active || vpn.connecting;
    let (vpn, vpns) = (vpn.clone(), vpns.clone());
    div()
        .id(("vpn", i))
        .w_full()
        .h(px(ROW_H))
        .pad_start(px(ROW_PAD_X_PX))
        .pad_end(px(ROW_END_PAD_PX))
        .rounded(px(crate::components::lists::radius(crate::style::radius(ROW_RADIUS_PX))))
        .row()
        .items_center()
        .gap(px(ROW_GAP_PX))
        .cursor_pointer()
        .hover(move |s| s.bg(hover.hsla()))
        .child(div().w(px(ROW_BARS_W_PX)).flex().justify_center().child(icon("shield", VPN_ICON_PX, if vpn.active { accent } else { palette.on_surface_variant })))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(div().text_size(px(text::body())).font_weight(FontWeight::MEDIUM).truncate().child(vpn.name.clone()))
                .child(
                    div()
                        .text_size(px(text::label()))
                        .text_color(if error.is_some() { palette.urgent_coral.hsla() } else { palette.on_surface_variant.hsla() })
                        .truncate()
                        .child(format!("{} · {status}", vpn_kind_label(&vpn.kind))),
                ),
        )
        .child(panel_fx::switch(on, palette))
        .on_click(move |_, _, cx| switch_vpn(&vpns, &vpn, view, cx))
        .into_any_element()
}

// ── Views ────────────────────────────────────────────────────────────────

fn subtitle(state: &NetworkState) -> &'static str {
    match state.connectivity {
        Connectivity::Wifi => t("Connected · Wi-Fi"),
        Connectivity::Ethernet => t("Connected · Wired"),
        Connectivity::Connecting => t("Connecting…"),
        Connectivity::Disconnected if !state.wifi_enabled => t("Wi-Fi is off"),
        Connectivity::Disconnected => t("Not connected"),
    }
}

/// The connection's name, and what there is to say about it.
fn connection_words(state: &NetworkState) -> (SharedString, SharedString) {
    let active_ap = state.access_points.iter().find(|a| a.active);
    let (title, detail): (SharedString, SharedString) = match state.connectivity {
        Connectivity::Wifi => (
            state.primary.clone().into(),
            match active_ap {
                Some(ap) => format!("{} · {} · {}%", if ap.secured { t("Secured") } else { t("Open network") }, band(ap), state.strength).into(),
                None => format!("Wi-Fi · {}%", state.strength).into(),
            },
        ),
        Connectivity::Ethernet => (state.primary.clone().into(), t("Wired connection").into()),
        Connectivity::Connecting => (t("Connecting…").into(), state.primary.clone().into()),
        Connectivity::Disconnected if !state.wifi_enabled => (t("Wi-Fi is off").into(), t("Turn it on to see nearby networks").into()),
        Connectivity::Disconnected => (t("Not connected").into(), t("Pick a network below").into()),
    };
    // VPNs and the hotspot ride along on the detail line.
    let detail: SharedString = match (state.vpns.is_empty(), state.hotspot) {
        (true, false) => detail,
        (vpn_off, hotspot) => {
            let mut parts = vec![detail.to_string()];
            if !vpn_off {
                parts.push(tf("VPN {name}", &[("name", &state.vpns.join(", "))]));
            }
            if hotspot {
                parts.push(t("Hotspot on").into());
            }
            parts.join(" · ").into()
        }
    };
    (title, detail)
}

fn hero(state: &NetworkState, rates: &mut Rates, palette: &MandaraPalette, radius: f32) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let connected = matches!(state.connectivity, Connectivity::Wifi | Connectivity::Ethernet);
    let tone = |c: mandara_theme::Color, l: f32, (share, cap): (f32, f32)| c.with_lightness(l).with_chroma((c.chroma() * share).min(cap));
    let (bg_a, bg_b) = if palette.is_dark {
        (tone(palette.primary, HERO_DARK_L.0, HERO_DARK_CHROMA.0), tone(palette.tertiary, HERO_DARK_L.1, HERO_DARK_CHROMA.1))
    } else {
        (tone(palette.primary, HERO_LIGHT_L.0, HERO_LIGHT_CHROMA.0), tone(palette.tertiary, HERO_LIGHT_L.1, HERO_LIGHT_CHROMA.1))
    };
    let (title, detail) = connection_words(state);
    let glyph = div()
        .size(px(HERO_GLYPH_PX))
        .flex_none()
        .rounded_full()
        .bg(if connected {
            oklab_gradient(ANGLE_DIAGONAL_DEG, palette.primary, partner(palette.primary).with_lightness(palette.primary.lightness()))
        } else {
            oklab_gradient(ANGLE_DIAGONAL_DEG, palette.on_surface.with_alpha(HERO_IDLE_WASH.0), palette.on_surface.with_alpha(HERO_IDLE_WASH.1))
        })
        .flex()
        .items_center()
        .justify_center()
        .child(icon(status_icon(state), HERO_ICON_PX, if connected { palette.on_primary } else { palette.on_surface_variant }));
    let trailing: Option<AnyElement> = match state.connectivity {
        Connectivity::Wifi => Some(pill_button("net-disconnect", None, t("Disconnect"), accent, palette, |_, cx| send(cx, NetworkCommand::Disconnect)).into_any_element()),
        Connectivity::Disconnected if !state.wifi_enabled && state.wifi_hardware => {
            Some(pill_button("net-on", Some("wifi-4"), t("Turn on"), accent, palette, |_, cx| send(cx, NetworkCommand::SetWifi(true))).into_any_element())
        }
        _ => None,
    };
    let show_rates = connected && rates.last.is_some();
    let (down, up) = if show_rates {
        // Formatted only when the whole-byte rate changes.
        let (d, u) = (rates.down as u64, rates.up as u64);
        (rates.down_text.get(d, rate), rates.up_text.get(u, rate))
    } else {
        Default::default()
    };
    div()
        .h(px(HERO_H))
        .rounded(px(radius))
        .bg(oklab_gradient(HERO_ANGLE_DEG, bg_a, bg_b))
        .shadow(panel_fx::rim(palette))
        .px(px(HERO_PAD_X_PX))
        .row()
        .items_center()
        .gap(px(HERO_GAP_PX))
        .child(glyph)
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(HERO_LINE_GAP_PX))
                .child(div().text_size(px(HERO_TITLE_PX)).font_weight(FontWeight::SEMIBOLD).truncate().child(title))
                .child(div().text_size(px(text::body_s())).text_color(palette.on_surface_variant.hsla()).truncate().child(detail))
                .when(show_rates, |el| {
                    el.child(
                        div()
                            .mt(px(RATES_TOP_PX))
                            .row()
                            .gap(px(RATES_GAP_PX))
                            .font_features(tabular_nums())
                            .text_size(px(text::label()))
                            .text_color(palette.on_surface_variant.hsla())
                            .child(div().row().items_center().gap(px(RATE_ARROW_GAP_PX)).child(div().text_color(accent.hsla()).child("↓")).child(down))
                            .child(div().row().items_center().gap(px(RATE_ARROW_GAP_PX)).child(div().text_color(readable(palette.tertiary, palette).hsla()).child("↑")).child(up)),
                    )
                }),
        )
        .when_some(trailing, |el, t| el.child(t))
        .into_any_element()
}

/// `on_children` lets a test read the laid-out Connect child's bounds without
/// adding a flex child to the row.
fn ap_row(
    i: usize,
    ap: &AccessPoint,
    palette: &MandaraPalette,
    on_children: Option<Box<dyn Fn(Vec<Bounds<gpui::Pixels>>, &mut gpui::Window, &mut App) + 'static>>,
) -> gpui::Stateful<gpui::Div> {
    let accent = readable(palette.primary, palette);
    let ssid = ap.ssid.clone();
    let hover = wash(WASH_SOFT, palette);
    div()
        .when_some(on_children, |el, f| el.on_children_prepainted(f))
        .id(("ap", i))
        .w_full()
        .h(px(ROW_H))
        .pad_start(px(ROW_PAD_X_PX))
        .pad_end(px(ROW_END_PAD_PX))
        .rounded(px(crate::components::lists::radius(crate::style::radius(ROW_RADIUS_PX))))
        .row()
        .items_center()
        .gap(px(ROW_GAP_PX))
        .cursor_pointer()
        .hover(move |s| s.bg(hover.hsla()))
        .child(div().w(px(ROW_BARS_W_PX)).flex_none().flex().justify_center().child(signal_bars(ap.strength, accent, palette)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(div().min_w(px(0.0)).text_size(px(text::body())).font_weight(FontWeight::MEDIUM).truncate().child(ap.ssid.clone()))
                .child(
                    div()
                        .min_w(px(0.0))
                        .row()
                        .items_center()
                        .gap(px(ROW_DETAIL_GAP_PX))
                        .text_size(px(text::label()))
                        .text_color(palette.on_surface_variant.hsla())
                        .truncate()
                        .when(ap.secured, |el| el.child(icon("lock", LOCK_ICON_PX, palette.on_surface_variant)))
                        .child(crate::bidi::paragraph(format!("{} · {}", if ap.secured { t("Secured") } else { t("Open network") }, band(ap)))),
                ),
        )
        .child(div().flex_none().text_size(px(text::label())).font_weight(FontWeight::SEMIBOLD).text_color(accent.hsla()).child(t("Connect")))
        .on_click(move |_, _, cx| join(ssid.clone(), cx))
}

/// Height of the networks scroller: at most `visible` rows, or all of them
/// when fewer are around, so a short list never reserves empty space.
fn list_view_h(visible: usize, count: usize) -> f32 {
    if count == 0 {
        EMPTY_LIST_H
    } else {
        (visible as f32).min(count as f32) * ROW_H
    }
}

/// The network rows in their own bounded, virtualized viewport. `uniform_list`
/// builds only the rows in view while scrolling reaches every network, so a
/// busy place with a hundred access points stays light as rates redraw. On a
/// low screen it gives way, down to [`MIN_NETWORKS_IN_VIEW`] rows.
fn network_list(
    count: usize,
    view_h: f32,
    rows: impl 'static + Fn(std::ops::Range<usize>, &mut gpui::Window, &mut App) -> Vec<AnyElement>,
    scroll: &gpui::UniformListScrollHandle,
    scroll_bar: &Rc<crate::scrollbar::ScrollbarState>,
    palette: &MandaraPalette,
) -> AnyElement {
    let list = uniform_list("network-list-rows", count, rows).min_h(px(0.0)).w_full().h(px(view_h)).track_scroll(scroll);
    let base = scroll.0.borrow().base_handle.clone();
    crate::scrollbar::with_scrollbar(list, &base, scroll_bar, palette).min_h(px(list_view_h(MIN_NETWORKS_IN_VIEW, count).min(view_h))).flex().flex_col().into_any_element()
}

fn panel_view(p: PanelCx, size_cell: Rc<Cell<gpui::Size<gpui::Pixels>>>) -> impl Fn(&MandaraPalette, &mut gpui::Window, &mut App) -> AnyElement {
    let rates = Rc::new(RefCell::new(Rates::default()));
    let vpns = Rc::new(RefCell::new(Vpns::default()));
    let sections_scroll = gpui::ScrollHandle::new();
    let sections_bar = crate::scrollbar::ScrollbarState::new();
    let list_scroll = UniformListScrollHandle::new();
    let list_bar = crate::scrollbar::ScrollbarState::new();
    let material = material::Panel::new(size_cell.clone());
    move |palette, window, cx| {
        if crate::m3::on() {
            return material.draw(&p, &rates, &vpns, palette, window, cx);
        }
        let shape = PanelShape::of(cx);
        // Borrow this frame's hub state instead of cloning its lists.
        let hub = hub(cx);
        if p.progress() > 0.0 {
            watch_rates(&rates, &vpns, &p, window, cx);
            load_vpns(&vpns, window.current_view(), cx);
        }
        let state = &hub.read(cx).network;
        let plugins = &crate::state::config(cx).read(cx).snapshot().plugins;
        let visible: i64 = plugins.setting(ID, "networks_shown", DEFAULT_NETWORKS_SHOWN);
        let visible = visible.clamp(NETWORKS_SHOWN_RANGE.0, NETWORKS_SHOWN_RANGE.1) as usize;
        let vpn_limit: i64 = plugins.setting(ID, "vpns_shown", DEFAULT_VPNS_SHOWN);
        let vpn_limit = vpn_limit.clamp(VPNS_SHOWN_RANGE.0, VPNS_SHOWN_RANGE.1) as usize;
        let vpn_rows = vpns.borrow().list.len().min(vpn_limit);
        let vpn_block = if vpn_rows > 0 { GAP + section_h_px() + LIST_LABEL_GAP_PX + vpn_rows as f32 * ROW_H } else { 0.0 };
        let count = state.access_points.iter().filter(|a| !a.active).count();
        let list_h = if state.wifi_enabled { list_view_h(visible, count) } else { 0.0 };
        let list_block = if state.wifi_enabled { GAP + section_h_px() + LIST_LABEL_GAP_PX + list_h } else { 0.0 };
        size_cell.set(size(px(PANEL_W), px(panel_height(vpn_block + list_block))));
        let accent = readable(palette.primary, palette);
        let controls = div()
            .row()
            .items_center()
            .gap(px(CONTROLS_GAP_PX))
            .when(state.wifi_enabled, |el| el.child(icon_button("net-scan", "refresh", SCAN_BUTTON_PX, palette.on_surface_variant, None, |_, cx| send(cx, NetworkCommand::Scan))))
            .when(state.wifi_hardware || state.wifi_enabled, |el| {
                el.child(div().id("net-wifi-switch").cursor_pointer().child(panel_fx::switch(state.wifi_enabled, palette)).on_click({
                    let on = state.wifi_enabled;
                    move |_, _, cx| send(cx, NetworkCommand::SetWifi(!on))
                }))
            });
        // Header and hero never shrink or scroll away. On a screen shorter
        // than the panel the network list gives way first, then the sections
        // scroll.
        let col = div()
            .relative()
            .size_full()
            .p(px(PAD))
            .flex()
            .flex_col()
            .child(div().flex_none().child(reveal(&p, 0, header(status_icon(state), accent, t("Network"), subtitle(state), palette, Some(controls.into_any_element())))))
            .child(div().flex_none().h(px(GAP)))
            .child(div().flex_none().child(reveal(&p, 1, hero(state, &mut rates.borrow_mut(), palette, shape.inner(PAD)))));
        let mut body = div().w_full().flex().flex_col();
        if vpn_rows > 0 {
            let view = window.current_view();
            let rows: Vec<AnyElement> = vpns.borrow().list.iter().take(vpn_rows).enumerate().map(|(i, v)| crate::components::lists::item(i, vpn_rows, palette, vpn_row(i, v, &vpns, view, palette))).collect();
            body = body.child(div().flex_none().h(px(GAP))).child(div().flex_none().child(reveal(
                &p,
                2,
                div().flex().flex_col().gap(px(LIST_LABEL_GAP_PX)).child(section(t("VPN"), palette, None)).child(div().flex().flex_col().children(rows)),
            )));
        }
        if state.wifi_enabled {
            let list = if count == 0 {
                empty_state("wifi-0", t("No networks found"), t("Rescan or move closer to an access point"), list_h, palette).into_any_element()
            } else {
                // The list's render closure is 'static, so it borrows the hub
                // entity rather than copying the access-point list per frame.
                let hub = hub.clone();
                let row_palette = palette.clone();
                let lang = mandara_i18n::language();
                network_list(
                    count,
                    list_h,
                    move |range: std::ops::Range<usize>, _: &mut gpui::Window, cx: &mut App| {
                        let _lang = mandara_i18n::scoped(Some(lang));
                        hub.read(cx)
                            .network
                            .access_points
                            .iter()
                            .filter(|a| !a.active)
                            .enumerate()
                            .filter(|(i, _)| range.contains(i))
                            .map(|(i, ap)| crate::components::lists::item(i, count, &row_palette, ap_row(i, ap, &row_palette, None)))
                            .collect()
                    },
                    &list_scroll,
                    &list_bar,
                    palette,
                )
            };
            body = body.child(div().flex_none().h(px(GAP))).child(
                reveal_box(&p, 3)
                    .min_h(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(LIST_LABEL_GAP_PX))
                    .child(div().flex_none().child(section(
                        t("NETWORKS"),
                        palette,
                        (count > 0).then(|| div().text_size(px(text::label())).font_features(tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(count.to_string()).into_any_element()),
                    )))
                    .child(list),
            );
        }
        let least = vpn_block + if state.wifi_enabled { list_block - list_h + list_view_h(MIN_NETWORKS_IN_VIEW, count).min(list_h) } else { 0.0 };
        col.child(sections_view(body, least, &sections_scroll, &sections_bar, palette)).into_any_element()
    }
}

/// The sections below the hero: they shrink to `least` and scroll below that,
/// beside a scroll bar of their own (the list's keeps clear of it).
fn sections_view(body: gpui::Div, least: f32, scroll: &gpui::ScrollHandle, bar: &Rc<crate::scrollbar::ScrollbarState>, palette: &MandaraPalette) -> gpui::Div {
    let scrolls = scroll.max_offset().y > px(0.0);
    let body = body.min_h(px(least)).when(scrolls, |el| el.pad_end(px(crate::scrollbar::HIT_W_PX)));
    let scroller = div().id("network-sections-scroll").flex_1().min_h(px(0.0)).flex().flex_col().overflow_y_scroll().track_scroll(scroll).child(body);
    crate::scrollbar::with_scrollbar(scroller, scroll, bar, palette).flex_1().min_h(px(0.0)).flex().flex_col()
}

/// The panel with nothing left out; the bar keeps it within the screen.
fn panel_height(body_h: f32) -> f32 {
    PAD * 2.0 + header_h() + GAP + HERO_H + body_h
}

// ── Bar item: the glyph, or a chip with the name and / or the signal ─────

/// The bar item's look (`bar_style`, `bar_width`), resolved once per
/// config snapshot.
#[derive(Copy, Clone, Debug, PartialEq)]
struct BarLook {
    style: NetworkBar,
    width: f32,
}

impl ConfigSettings for BarLook {
    type Scope = ();

    fn resolve(config: &ShellConfig, _: Lang, _: ()) -> Self {
        let p = &config.plugins;
        let w = p.setting(ID, "bar_width", NETWORK_BAR_WIDTH).clamp(NETWORK_BAR_WIDTH_RANGE.0, NETWORK_BAR_WIDTH_RANGE.1);
        Self { style: NetworkBar::parse(p.setting_str(ID, "bar_style")), width: w as f32 }
    }
}

thread_local! {
    static BAR_LOOK: RefCell<SettingsCache<BarLook>> = const { RefCell::new(SettingsCache::new()) };
}

fn bar_look(config: &Arc<ShellConfig>) -> BarLook {
    *BAR_LOOK.with(|l| l.borrow_mut().get(config, mandara_i18n::language(), ()))
}

/// What a chip calls the connection: its name, or the state it is in.
fn bar_name(state: &NetworkState) -> &str {
    let named = |fallback: &'static str| if state.primary.trim().is_empty() { fallback } else { state.primary.trim() };
    match state.connectivity {
        Connectivity::Wifi => named(t("Wi-Fi")),
        Connectivity::Ethernet => named(t("Wired")),
        Connectivity::Connecting => t("Connecting…"),
        Connectivity::Disconnected if !state.wifi_enabled => t("Wi-Fi is off"),
        Connectivity::Disconnected => t("Offline"),
    }
}

fn bar_view(name: &RefCell<bar_chip::TextSlot>, palette: &MandaraPalette, cx: &App) -> AnyElement {
    let hub = hub(cx);
    let state = &hub.read(cx).network;
    let offline = state.connectivity == Connectivity::Disconnected;
    let color = if offline { palette.on_surface_variant.with_alpha(BAR_OFFLINE_ALPHA) } else { palette.on_surface };
    let glyph = || icon(status_icon(state), crate::style::bar_icon(BAR_ICON_PX), color);
    let look = bar_look(&crate::state::config(cx).read(cx).snapshot());
    // A side bar has no room for text: the classic glyph there.
    if look.style == NetworkBar::Icon || crate::bar::vertical(cx) {
        return div().flex().items_center().child(glyph()).into_any_element();
    }
    let wifi = state.connectivity == Connectivity::Wifi;
    let label = name.borrow_mut().get(bar_name(state));
    let ink = if offline { palette.on_surface_variant } else { palette.on_surface };
    // Tabular figures only on the percentage: on names they space out
    // hyphens and letters ("Wi-Fi").
    bar_chip::text_row(bar_chip::GLYPH_GAP_PX)
        .map(|el| match (look.style, wifi) {
            // Bars read left to right in every language.
            (NetworkBar::Signal, true) => el.child(div().ltr_row().child(signal_bars(state.strength, ink, palette))),
            _ => el.child(glyph()),
        })
        // Without Wi-Fi the Signal look names the link or its state instead.
        .when(look.style.name() || !wifi, |el| el.child(bar_chip::label(label, look.width, ink)))
        .when(look.style.strength() && wifi, |el| {
            el.child(div().w(px(BAR_STRENGTH_W_PX)).flex_none().font_features(tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(percent_text(f32::from(state.strength) / PERCENT)))
        })
        .into_any_element()
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Network"), tk("Wi-Fi and wired connectivity"), Some(Zone::Right)), |window, cx, panel_cx| {
        let name = RefCell::new(bar_chip::TextSlot::default());
        let bar = domain_view(Domains::NETWORK, None, move |palette, _, cx| bar_view(&name, palette, cx), window, cx);
        let size_cell = Rc::new(Cell::new(size(px(PANEL_W), px(INITIAL_PANEL_H))));
        let panel = domain_view_observing(Domains::NETWORK, None, move |cx| on_panel_shown(ID, cx, panel_shown), panel_view(panel_cx.clone(), size_cell.clone()), window, cx);
        PluginInstance {
            bar: Some(bar),
            panel: Some(PanelSpec { view: panel, size: size_cell }),
            on_secondary_click: Some(Rc::new(|_, cx| {
                let on = hub(cx).read(cx).network.wifi_enabled;
                send(cx, NetworkCommand::SetWifi(!on));
            })),
            ..PluginInstance::empty()
        }
    });

    r.command(ID, CommandSpec::new("network status", tk("Connectivity, Wi-Fi radio and signal"), |_, cx| {
        let s = &hub(cx).read(cx).network;
        Ok(json!({ "connectivity": s.connectivity, "primary": s.primary, "wifi_enabled": s.wifi_enabled, "strength": s.strength, "interface": default_iface() }))
    }));
    r.command(ID, CommandSpec::new("network wifi list", tk("Nearby Wi-Fi networks"), |_, cx| Ok(json(&hub(cx).read(cx).network.access_points))));
    r.command(
        ID,
        CommandSpec::new_output("network wifi power", tk("Turn the Wi-Fi radio on or off"), |a, cx| request(cx, NetworkCommand::SetWifi(a.bool(0)?)))
            .arg(ArgSpec::required("state", ArgKind::Bool, tk("on / off")))
            .example("network wifi power off"),
    );
    r.command(ID, CommandSpec::new_output("network wifi scan", tk("Rescan for networks"), |_, cx| request(cx, NetworkCommand::Scan)));
    r.command(ID, CommandSpec::new_output("network wifi disconnect", tk("Disconnect Wi-Fi"), |_, cx| request(cx, NetworkCommand::Disconnect)));
    r.command(
        ID,
        CommandSpec::new_output("network wifi connect", tk("Connect to a network (saved profile, or with a password)"), |a, cx| {
            let ssid = a.str(0)?.to_string();
            let password = a.get(1).map(str::to_string);
            request(cx, NetworkCommand::Connect { ssid, password })
        })
        .arg(ArgSpec::required("ssid", ArgKind::String, tk("network name (quote if it has spaces)")))
        .arg(ArgSpec::optional("password", ArgKind::String, tk("WPA passphrase for new networks")))
        .example("network wifi connect Home-5G"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Bounds, Render, canvas, point};

    #[test]
    fn bands_and_rates() {
        let ap = |f| AccessPoint { ssid: "x".into(), strength: 50, secured: true, active: false, frequency_mhz: f };
        assert_eq!(band(&ap(2412)), "2.4 GHz");
        assert_eq!(band(&ap(5180)), "5 GHz");
        assert_eq!(band(&ap(5955)), "6 GHz");
        let mut r = Rates::default();
        let t0 = Instant::now();
        assert!(!r.apply((Some("wlan0".into()), None), t0));
        assert!(r.apply((Some("wlan0".into()), Some((1000, 500))), t0), "the first count brings the row");
        assert!(r.apply((Some("wlan0".into()), Some((3000, 1500))), t0 + Duration::from_secs(2)));
        assert_eq!((r.down, r.up), (1000.0, 500.0));
        assert!(!r.apply((Some("wlan0".into()), Some((5000, 2500))), t0 + Duration::from_secs(4)), "the same speed again draws nothing");
        assert_eq!(r.down_text.get(r.down as u64, rate).as_ref(), rate(&1000).as_str());
    }

    #[test]
    fn opening_the_panel_scans_again_after_a_while() {
        let now = Instant::now();
        assert!(scan_due(None, now));
        assert!(!scan_due(Some(now), now + SCAN_COOLDOWN / 2));
        assert!(scan_due(Some(now), now + SCAN_COOLDOWN));
    }

    #[test]
    fn panel_height_keeps_the_fixed_chrome_and_seven_visible_rows() {
        let visible = DEFAULT_NETWORKS_SHOWN as usize;
        let rows_h = visible as f32 * ROW_H;
        let vpn_block = GAP + section_h_px() + LIST_LABEL_GAP_PX + DEFAULT_VPNS_SHOWN as f32 * ROW_H;
        let list_block = GAP + section_h_px() + LIST_LABEL_GAP_PX + rows_h;
        let chrome_h = PAD * 2.0 + header_h() + GAP + HERO_H;

        assert_eq!(visible, 7);
        assert_eq!(panel_height(vpn_block + list_block), chrome_h + vpn_block + list_block);
        assert_eq!(list_view_h(visible, 26), rows_h, "26 networks show 7 rows at a time");
        assert_eq!(list_view_h(visible, 3), 3.0 * ROW_H, "a short list reserves no empty space");
    }

    #[derive(Default)]
    struct Seen {
        header: Option<Bounds<gpui::Pixels>>,
        last_row: Option<Bounds<gpui::Pixels>>,
        built_rows: usize,
    }

    struct Fixture {
        palette: MandaraPalette,
        scroll: UniformListScrollHandle,
        bar: Rc<crate::scrollbar::ScrollbarState>,
        aps: Rc<Vec<AccessPoint>>,
        /// Height of what stands above the list in the sections.
        above: f32,
        sections: gpui::ScrollHandle,
        seen: Rc<RefCell<Seen>>,
    }

    impl Render for Fixture {
        fn render(&mut self, _window: &mut gpui::Window, _cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
            let row_seen = self.seen.clone();
            let header_seen = self.seen.clone();
            let aps = self.aps.clone();
            let palette = self.palette.clone();
            let last = aps.len() - 1;
            let lang = mandara_i18n::language();
            let rows = move |range: std::ops::Range<usize>, _: &mut gpui::Window, _: &mut App| {
                let _lang = mandara_i18n::scoped(Some(lang));
                row_seen.borrow_mut().built_rows = range.len();
                range
                    .filter_map(|i| aps.get(i).map(|ap| (i, ap)))
                    .map(|(i, ap)| {
                        let mut row = ap_row(i, ap, &palette, None);
                        if i == last {
                            let seen = row_seen.clone();
                            row = row.child(canvas(move |bounds, _, _| seen.borrow_mut().last_row = Some(bounds), |_, _, _, _| {}).w(px(0.0)).h(px(ROW_H)));
                        }
                        row.into_any_element()
                    })
                    .collect::<Vec<_>>()
            };
            let view_h = list_view_h(DEFAULT_NETWORKS_SHOWN as usize, self.aps.len());
            div()
                .relative()
                .size_full()
                .p(px(PAD))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex_none()
                        .h(px(header_h()))
                        .child(canvas(move |bounds, _, _| header_seen.borrow_mut().header = Some(bounds), |_, _, _, _| {}).size_full()),
                )
                .child(div().flex_none().h(px(GAP)))
                .child(sections_view(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .child(div().flex_none().h(px(self.above)))
                        .child(network_list(self.aps.len(), view_h, rows, &self.scroll, &self.bar, &self.palette)),
                    self.above + list_view_h(MIN_NETWORKS_IN_VIEW, self.aps.len()),
                    &self.sections,
                    &self.bar,
                    &self.palette,
                ))
        }
    }

    fn networks() -> Rc<Vec<AccessPoint>> {
        Rc::new((0..26).map(|i| AccessPoint { ssid: format!("Net-{i:02}"), strength: 80, secured: true, active: false, frequency_mhz: 5180 }).collect())
    }

    /// Drives the real virtualized list in a headless GPUI window: with 26
    /// networks the header stays put, 7 rows are visible and built, and
    /// scrolling the list reaches row 26. The old truncation / capped-height
    /// layout failed this even though its arithmetic test passed.
    #[gpui::test]
    fn twenty_six_networks_scroll_to_the_last_row_under_a_fixed_header(cx: &mut gpui::TestAppContext) {
        let aps = networks();
        let visible = DEFAULT_NETWORKS_SHOWN as usize;
        let view_h = list_view_h(visible, aps.len());
        let height = panel_height(GAP + section_h_px() + LIST_LABEL_GAP_PX + view_h);
        let seen = Rc::new(RefCell::new(Seen::default()));
        let scroll = UniformListScrollHandle::new();
        let bar = crate::scrollbar::ScrollbarState::new();
        let sections = gpui::ScrollHandle::new();
        let window = cx
            .open_window(gpui::size(px(PANEL_W), px(height)), |_, _| Fixture {
                palette: mandara_theme::engine::default_palette(true),
                scroll: scroll.clone(),
                bar,
                aps,
                above: 0.0,
                sections: sections.clone(),
                seen: seen.clone(),
            })
            .into();
        let draw = |cx: &mut gpui::TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.draw(cx).clear(cx);
            })
            .unwrap();
        };
        draw(cx);

        let viewport = scroll.0.borrow().base_handle.bounds();
        assert_eq!(viewport.size.height, px(view_h), "exactly 7 rows are visible");
        assert_eq!(scroll.0.borrow().base_handle.max_offset().y, px(26.0 * ROW_H - view_h), "the scroll range covers all 26 rows");
        assert!(seen.borrow().built_rows <= visible + 2, "only the rows in view are built: {}", seen.borrow().built_rows);
        assert_eq!(sections.max_offset().y, px(0.0), "one scroller alone when everything fits");
        let header_before = seen.borrow().header.unwrap();
        assert!(seen.borrow().last_row.is_none(), "row 26 is not built while outside the viewport");

        scroll.0.borrow().base_handle.set_offset(point(px(0.0), -scroll.0.borrow().base_handle.max_offset().y));
        draw(cx);

        assert_eq!(seen.borrow().header.unwrap(), header_before, "the header stays fixed while scrolling");
        assert!(seen.borrow().built_rows <= visible + 2, "still only rows in view are built: {}", seen.borrow().built_rows);
        let last_after = seen.borrow().last_row.unwrap();
        assert!(
            last_after.top() >= viewport.top() && last_after.bottom() <= viewport.bottom() + px(1.0),
            "row 26 is fully in view at the bottom of the scroll: {last_after:?} vs {viewport:?}"
        );
    }

    /// On a screen too low for the panel the list gives up rows first; only
    /// when three rows no longer fit do the sections scroll, and the list's
    /// scroll bar then stands clear of theirs.
    #[gpui::test]
    fn a_low_screen_shortens_the_list_before_the_sections_scroll(cx: &mut gpui::TestAppContext) {
        let chrome = PAD * 2.0 + header_h() + GAP;
        for (above, room, view, sections_scroll) in [(100.0, 400.0, 300.0, 0.0), (400.0, 300.0, 3.0 * ROW_H, 400.0 + 3.0 * ROW_H - 300.0)] {
            let scroll = UniformListScrollHandle::new();
            let sections = gpui::ScrollHandle::new();
            let window = cx
                .open_window(gpui::size(px(PANEL_W), px(chrome + room)), |_, _| Fixture {
                    palette: mandara_theme::engine::default_palette(true),
                    scroll: scroll.clone(),
                    bar: crate::scrollbar::ScrollbarState::new(),
                    aps: networks(),
                    above,
                    sections: sections.clone(),
                    seen: Default::default(),
                })
                .into();
            for _ in 0..2 {
                cx.update_window(window, |root, window, cx| {
                    cx.notify(root.entity_id());
                    window.draw(cx).clear(cx);
                })
                .unwrap();
            }
            let list = scroll.0.borrow().base_handle.bounds();
            assert_eq!((list.size.height, sections.max_offset().y), (px(view), px(sections_scroll)));
            assert_eq!(scroll.0.borrow().base_handle.max_offset().y, px(26.0 * ROW_H - view), "every network is still reached");
            let clear = if sections_scroll > 0.0 { crate::scrollbar::HIT_W_PX } else { 0.0 };
            assert_eq!(sections.bounds().right() - list.right(), px(clear));
        }
    }

    /// With both the sections and the network list overflowing, the list's
    /// scrollbar stands beside the sections' one, so dragging it moves the
    /// list alone, and every row's Connect control lines up on the same edge,
    /// clear of the list's own.
    #[gpui::test]
    fn nested_scrollbars_can_each_be_dragged(cx: &mut gpui::TestAppContext) {
        use crate::scrollbar::{HIT_W_PX, INSET_PX, THUMB_MIN_PX, ScrollbarState, thumb};
        use gpui::{MouseButton, Modifiers};

        struct Nested {
            palette: MandaraPalette,
            sections_scroll: gpui::ScrollHandle,
            sections_bar: Rc<ScrollbarState>,
            list_scroll: UniformListScrollHandle,
            list_bar: Rc<ScrollbarState>,
            aps: Rc<Vec<AccessPoint>>,
            /// Bounds of the existing Connect child of each visible row, by
            /// row index, recorded without adding a child to the row.
            trailing: Rc<RefCell<Vec<(usize, Bounds<gpui::Pixels>)>>>,
        }

        impl Render for Nested {
            fn render(&mut self, _window: &mut gpui::Window, _cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
                let palette = self.palette.clone();
                let aps = self.aps.clone();
                let trailing = self.trailing.clone();
                let lang = mandara_i18n::language();
                let rows = move |range: std::ops::Range<usize>, _: &mut gpui::Window, _: &mut App| {
                    let _lang = mandara_i18n::scoped(Some(lang));
                    range
                        .filter_map(|i| aps.get(i).map(|ap| (i, ap)))
                        .map(|(i, ap)| {
                            let seen = trailing.clone();
                            ap_row(i, ap, &palette, Some(Box::new(move |bounds, _, _| {
                                if let Some(connect) = bounds.last() {
                                    seen.borrow_mut().push((i, *connect));
                                }
                            })))
                            .into_any_element()
                        })
                        .collect::<Vec<_>>()
                };
                let list = network_list(self.aps.len(), list_view_h(DEFAULT_NETWORKS_SHOWN as usize, self.aps.len()), rows, &self.list_scroll, &self.list_bar, &self.palette);
                let vpns_h = GAP + DEFAULT_VPNS_SHOWN as f32 * ROW_H;
                let body = div().w_full().flex().flex_col().child(list).child(div().flex_none().h(px(vpns_h)));
                let least = list_view_h(MIN_NETWORKS_IN_VIEW, self.aps.len()) + vpns_h;
                div()
                    .relative()
                    .size_full()
                    .p(px(PAD))
                    .flex()
                    .flex_col()
                    .child(div().flex_none().h(px(header_h())))
                    .child(div().flex_none().h(px(GAP)))
                    .child(div().flex_none().h(px(HERO_H)))
                    .child(sections_view(body, least, &self.sections_scroll, &self.sections_bar, &self.palette))
            }
        }

        // Vary the SSID length: the trailing control must not shift with it.
        let template = networks();
        let aps: Rc<Vec<AccessPoint>> = Rc::new(
            template
                .iter()
                .enumerate()
                .map(|(i, ap)| AccessPoint {
                    ssid: match i % 3 {
                        0 => "A".into(),
                        1 => "A very long nearby network name that fills the row".into(),
                        _ => ap.ssid.clone(),
                    },
                    ..ap.clone()
                })
                .collect(),
        );
        let short_h = PAD * 2.0 + header_h() + GAP + HERO_H + GAP + 2.0 * ROW_H;
        let sections_scroll = gpui::ScrollHandle::new();
        let list_scroll = UniformListScrollHandle::new();
        let trailing = Rc::new(RefCell::new(Vec::new()));
        let window = cx
            .open_window(gpui::size(px(PANEL_W), px(short_h)), |_, _| Nested {
                palette: mandara_theme::engine::default_palette(true),
                sections_scroll: sections_scroll.clone(),
                sections_bar: ScrollbarState::new(),
                list_scroll: list_scroll.clone(),
                list_bar: ScrollbarState::new(),
                aps,
                trailing: trailing.clone(),
            })
            .into();
        let mut win = gpui::VisualTestContext::from_window(window, cx);
        let draw = |cx: &mut gpui::VisualTestContext| cx.update(|window, cx| window.draw(cx).clear(cx));
        // The room for the sections' bar is known once they were laid out.
        draw(&mut win);
        win.update(|window, cx| window.root::<Nested>().flatten().unwrap().update(cx, |_, cx| cx.notify()));
        trailing.borrow_mut().clear();
        draw(&mut win);

        let list_handle = list_scroll.0.borrow().base_handle.clone();
        let list_max = f32::from(list_handle.max_offset().y);
        let list_viewport = list_handle.bounds();
        assert!(sections_scroll.max_offset().y > px(0.0), "the outer sections scroller overflows");
        assert!(list_max > 0.0, "the inner network list overflows");
        assert_eq!(sections_scroll.bounds().right() - list_viewport.right(), px(HIT_W_PX), "one bar beside the other");
        let edges = trailing.borrow();
        assert!(edges.len() >= 3, "several rows are visible: {}", edges.len());
        let edge = edges[0].1.right();
        assert!(
            edges.iter().all(|(_, b)| b.right() == edge),
            "every row's Connect control aligns to the same trailing edge: {edges:?}"
        );
        assert!(
            edge <= list_viewport.right() - px(HIT_W_PX),
            "the Connect control stays clear of the scrollbar's hit lane: {edge:?} vs {:?}",
            list_viewport.right()
        );
        drop(edges);

        let track = f32::from(list_viewport.size.height) - 2.0 * INSET_PX;
        let (top, len) = thumb(track, f32::from(list_viewport.size.height), list_max, 0.0, THUMB_MIN_PX).unwrap();
        let bar_x = list_viewport.right() - px(HIT_W_PX / 2.0);
        let bar_y = list_viewport.origin.y + px(INSET_PX + top + len / 2.0);
        let start = gpui::point(bar_x, bar_y);
        let drag = gpui::point(bar_x, bar_y + px(track / 3.0));
        let mods = Modifiers::default();

        // GPUI computes its hit test from the mouse position at draw time, so
        // move, draw, then move again for the bar's hover handler to see it.
        win.simulate_mouse_move(start, None, mods);
        draw(&mut win);
        win.simulate_mouse_move(start, None, mods);
        draw(&mut win);
        win.simulate_mouse_down(start, MouseButton::Left, mods);
        win.simulate_mouse_move(drag, Some(MouseButton::Left), mods);
        win.simulate_mouse_up(drag, MouseButton::Left, mods);
        draw(&mut win);

        assert!(list_scroll.0.borrow().base_handle.offset().y < px(0.0), "dragging the inner bar scrolls the network list");
        assert_eq!(sections_scroll.offset().y, px(0.0), "dragging the inner bar does not scroll the outer sections");
    }

    #[test]
    fn chips_name_the_connection_or_its_state() {
        let mut s = NetworkState { connectivity: Connectivity::Wifi, primary: "Home-5G".into(), wifi_enabled: true, strength: 72, ..Default::default() };
        assert_eq!(bar_name(&s), "Home-5G");
        s.primary = " ".into();
        assert_eq!(bar_name(&s), t("Wi-Fi"));
        s.connectivity = Connectivity::Ethernet;
        assert_eq!(bar_name(&s), t("Wired"));
        s.connectivity = Connectivity::Disconnected;
        assert_eq!(bar_name(&s), t("Offline"));
        s.wifi_enabled = false;
        assert_eq!(bar_name(&s), t("Wi-Fi is off"));
    }

    #[test]
    fn the_bar_keeps_its_glyph_until_a_chip_is_picked() {
        let l = bar_look(&Arc::new(ShellConfig::default()));
        assert_eq!(l, BarLook { style: NetworkBar::Icon, width: NETWORK_BAR_WIDTH as f32 });
        let mut c = ShellConfig::default();
        c.plugins.settings.insert(ID.into(), toml::from_str("bar_style = \"both\"\nbar_width = 1").unwrap());
        assert_eq!(bar_look(&Arc::new(c)), BarLook { style: NetworkBar::Both, width: NETWORK_BAR_WIDTH_RANGE.0 as f32 });
    }
}
