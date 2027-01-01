//! Bluetooth plugin (BlueZ): status in the bar (or a chip with the
//! connected device and its battery, `bar_style`); a panel with the adapter
//! power switch and discovery, connected devices as cards (battery when the
//! device reports it), then paired and nearby devices with connect /
//! disconnect actions.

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
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, App, SharedString, FontWeight, InteractiveElement as _, IntoElement, ParentElement, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px, size};
use mandara_config::ShellConfig;
use mandara_config::bar_display::{BLUETOOTH_BAR_WIDTH, BLUETOOTH_BAR_WIDTH_RANGE, BarDisplay, BluetoothBar};
use mandara_core::{ToGpui, oklab_gradient};
use mandara_i18n::{Lang, t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PanelCx, PanelSpec, PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_services::BluetoothCommand;
use mandara_services::bluetooth::{BluetoothDevice, BluetoothState};
use mandara_theme::MandaraPalette;

use super::bar_chip;
use super::panel_fx::{
    self, ANGLE_DIAGONAL_DEG, Cached, header_h, PanelShape, section_h_px, WASH_SOFT, WASH_TRACK, empty_state, glass_card, header, partner, percent_text, pill_button, readable,
    section, wash,
};
use super::settings_cache::{ConfigSettings, SettingsCache};
use crate::bidi::Bidi as _;
use crate::hub::Domains;
use super::{domain_view, domain_view_observing, json, on_panel_shown};
use crate::fonts::tabular_nums;
use crate::hub::hub;
use crate::icons::{icon, ring};
use crate::kit::{icon_button, reveal, text};

mod material;

pub const ID: &str = "bluetooth";

const PANEL_W: f32 = 372.0;
const PAD: f32 = 14.0;
const CARD_H: f32 = 64.0;
const ROW_H: f32 = 46.0;
const GAP: f32 = 12.0;
/// Gap between a section label and its list.
const SECTION_GAP_PX: f32 = 4.0;
fn section_px() -> f32 {
    section_h_px() + SECTION_GAP_PX
}
const MAX_LIST: usize = 6;
/// Nearby devices always get at least this many rows.
const MIN_NEARBY: usize = 2;
const EMPTY_H: f32 = 150.0;
/// Room under an empty state for its action button.
const EMPTY_ACTION_H: f32 = 40.0;
/// Panel height before the first layout pass.
const INITIAL_PANEL_H: f32 = 260.0;
/// Gap between connected-device cards.
const CARD_GAP_PX: f32 = 8.0;
const CONTROLS_GAP_PX: f32 = 6.0;
const SCAN_BUTTON_PX: f32 = 30.0;
/// Fill behind the scan button while discovering.
const SCANNING_FILL_ALPHA: f32 = 0.14;

// Connected-device card.
const CARD_PAD_X_PX: f32 = 12.0;
const CARD_GAP_X_PX: f32 = 12.0;
const CARD_GLYPH_PX: f32 = 40.0;
const CARD_ICON_PX: f32 = 19.0;
const CARD_LINE_GAP_PX: f32 = 2.0;
/// Battery ring: diameter, stroke, track alpha and gap to the value.
const BATTERY_RING_PX: f32 = 16.0;
const BATTERY_RING_STROKE_PX: f32 = 2.5;
const BATTERY_TRACK_ALPHA: f32 = 0.12;
const BATTERY_GAP_PX: f32 = 5.0;
/// Battery percent at or below which the ring turns coral / amber.
/// Coral at or below Power → peripheral low battery (`power.peripheral_low_percent`);
/// amber at or below `battery_warn_percent`.
pub const DEFAULT_BATTERY_WARN_PERCENT: i64 = 30;
pub const BATTERY_WARN_RANGE: (i64, i64) = (5, 90);

/// `(critical, warn)` battery levels of the device rings.
fn battery_levels(cx: &App) -> (u8, u8) {
    let cfg = crate::state::config(cx).read(cx).snapshot();
    let critical = cfg.power.peripheral_low_percent;
    let warn = cfg.plugins.setting(ID, "battery_warn_percent", DEFAULT_BATTERY_WARN_PERCENT).clamp(BATTERY_WARN_RANGE.0, BATTERY_WARN_RANGE.1) as u8;
    (critical, warn.max(critical))
}
/// Battery levels are reported in percent.
const PERCENT: f32 = 100.0;

// Device rows.
const ROW_PAD_X_PX: f32 = 10.0;
const ROW_RADIUS_PX: f32 = 12.0;
const ROW_GAP_PX: f32 = 12.0;
const ROW_GLYPH_PX: f32 = 30.0;
const ROW_ICON_PX: f32 = 15.0;

// Bar item.
const BAR_ICON_PX: f32 = 15.0;
const BAR_GAP_PX: f32 = 4.0;
const BAR_OFF_ALPHA: f32 = 0.6;
/// A chip's battery ring, its gap to the figure and the figure's fixed
/// width (so `9%` → `10%` never shifts its neighbours).
const BAR_BATTERY_RING_PX: f32 = 12.0;
const BAR_BATTERY_GAP_PX: f32 = 4.0;
const BAR_BATTERY_W_PX: f32 = 28.0;

/// Device-kind keywords (BlueZ `Icon` names) → glyph, first match wins.
const DEVICE_ICONS: &[(&[&str], &str)] = &[
    (&["audio", "headset", "headphone"], "headphones"),
    (&["keyboard"], "keyboard"),
    (&["mouse", "input"], "pointer"),
    (&["phone"], "monitor"),
];

fn request(cx: &mut App, command: BluetoothCommand) -> Result<Output, String> {
    let service = hub(cx).read(cx).bluetooth_service.clone().ok_or("bluetooth service unavailable")?;
    Ok(Output::Pending(service.request(command)))
}

fn send(cx: &mut App, command: BluetoothCommand) {
    if let Some(s) = hub(cx).read(cx).bluetooth_service.clone() {
        s.send(command);
    }
}

/// ASCII case-insensitive substring test (no allocation per row / frame).
fn contains_ci(hay: &str, needle: &str) -> bool {
    hay.as_bytes().windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

fn device_icon(kind: &str) -> &'static str {
    DEVICE_ICONS.iter().find(|(keys, _)| keys.iter().any(|k| contains_ci(kind, k))).map_or("bluetooth", |(_, icon)| icon)
}

fn subtitle(s: &BluetoothState) -> SharedString {
    if !s.available {
        t("No adapter found").into()
    } else if !s.powered {
        t("Off").into()
    } else if s.discovering {
        t("Searching for devices…").into()
    } else {
        match s.connected_count() {
            0 => t("On · nothing connected").into(),
            n => tf("{n} connected", &[("n", &n)]).into(),
        }
    }
}

fn connected_card(i: usize, d: &BluetoothDevice, (critical, warn): (u8, u8), palette: &MandaraPalette, radius: f32) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let address = d.address.clone();
    glass_card(palette)
        .rounded(px(radius))
        .h(px(CARD_H))
        .px(px(CARD_PAD_X_PX))
        .row()
        .items_center()
        .gap(px(CARD_GAP_X_PX))
        .child(
            div()
                .size(px(CARD_GLYPH_PX))
                .flex_none()
                .rounded_full()
                .bg(oklab_gradient(ANGLE_DIAGONAL_DEG, palette.primary, partner(palette.primary).with_lightness(palette.primary.lightness())))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(device_icon(&d.icon), CARD_ICON_PX, palette.on_primary)),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(CARD_LINE_GAP_PX))
                .child(div().text_size(px(text::body())).font_weight(FontWeight::SEMIBOLD).truncate().child(d.name.clone()))
                .child(div().text_size(px(text::label())).text_color(accent.hsla()).child(t("Connected"))),
        )
        .when_some(d.battery, |el, b| {
            let level = f32::from(b) / PERCENT;
            let color = if b <= critical {
                palette.urgent_coral
            } else if b <= warn {
                palette.warning_amber
            } else {
                palette.success_emerald
            };
            el.child(
                div()
                    .row()
                    .items_center()
                    .gap(px(BATTERY_GAP_PX))
                    .child(ring(level, BATTERY_RING_PX, BATTERY_RING_STROKE_PX, readable(color, palette), palette.on_surface.with_alpha(BATTERY_TRACK_ALPHA)))
                    .child(div().text_size(px(text::body_s())).font_weight(FontWeight::MEDIUM).font_features(tabular_nums()).child(percent_text(level))),
            )
        })
        .child(pill_button(("bt-disconnect", i), None, t("Disconnect"), palette.on_surface_variant, palette, move |_, cx| send(cx, BluetoothCommand::Disconnect(address.clone()))))
        .into_any_element()
}

fn device_row(key: &'static str, i: usize, d: &BluetoothDevice, palette: &MandaraPalette) -> AnyElement {
    let accent = readable(palette.primary, palette);
    let address = d.address.clone();
    let hover = wash(WASH_SOFT, palette);
    div()
        .id((key, i))
        .h(px(ROW_H))
        .px(px(ROW_PAD_X_PX))
        .rounded(px(crate::components::lists::radius(crate::style::radius(ROW_RADIUS_PX))))
        .row()
        .items_center()
        .gap(px(ROW_GAP_PX))
        .cursor_pointer()
        .hover(move |s| s.bg(hover.hsla()))
        .child(crate::components::badges::badge(crate::style::badge_shape(), device_icon(&d.icon), device_icon(&d.icon), palette.secondary, ROW_GLYPH_PX, palette).unwrap_or_else(|| {
            div()
                .size(px(ROW_GLYPH_PX))
                .flex_none()
                .rounded_full()
                .bg(palette.on_surface.with_alpha(if palette.is_dark { WASH_TRACK.0 } else { WASH_SOFT.0 }).hsla())
                .flex()
                .items_center()
                .justify_center()
                .child(icon(device_icon(&d.icon), ROW_ICON_PX, palette.on_surface_variant))
        }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(div().text_size(px(text::body())).font_weight(FontWeight::MEDIUM).truncate().child(d.name.clone()))
                .child(div().text_size(px(text::label())).font_features(tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(match (d.paired, d.battery) {
                    (true, Some(b)) => SharedString::from(tf("Paired · {level}%", &[("level", &b)])),
                    (true, None) => t("Paired").into(),
                    (false, _) => t("Available").into(),
                })),
        )
        .child(div().text_size(px(text::label())).font_weight(FontWeight::SEMIBOLD).text_color(accent.hsla()).child(t("Connect")))
        .on_click(move |_, _, cx| send(cx, BluetoothCommand::Connect(address.clone())))
        .into_any_element()
}

/// Whether opening the panel starts a search by itself: only with nothing
/// connected, because searching makes a connected headset stutter.
fn searches_on_open(s: &BluetoothState) -> bool {
    s.powered && !s.discovering && !s.devices.iter().any(|d| d.connected)
}

/// Whether the search running was started by a panel, which ends it as it
/// closes; another program's, or one started by a command, goes on. One
/// answer for the panels of every bar, kept while a bar is rebuilt.
#[derive(Default)]
struct PanelSearch(bool);

impl gpui::Global for PanelSearch {}

/// The panel opened or closed.
fn panel_shown(open: bool, cx: &mut App) {
    let searching = cx.default_global::<PanelSearch>().0;
    if let Some(on) = search_change(open, searching, &hub(cx).read(cx).bluetooth) {
        search(on, cx);
    }
}

/// Whether a panel that opened (`open`) or closed starts or stops a search.
fn search_change(open: bool, searching: bool, s: &BluetoothState) -> Option<bool> {
    match (open, searching) {
        (true, false) => searches_on_open(s).then_some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// Starts or stops a search from the panel.
fn search(on: bool, cx: &mut App) {
    cx.set_global(PanelSearch(on));
    send(cx, BluetoothCommand::SetDiscovery(on));
}

fn panel_view(p: PanelCx, size_cell: Rc<Cell<gpui::Size<gpui::Pixels>>>) -> impl Fn(&MandaraPalette, &mut gpui::Window, &mut App) -> AnyElement {
    let sheet = crate::m3::Sheet::new(size_cell.clone());
    move |palette, _, cx| {
        let shape = PanelShape::of(cx);
        let levels = battery_levels(cx);
        // Borrow this frame's hub state instead of cloning the device list.
        let hub = hub(cx);
        let s = &hub.read(cx).bluetooth;
        if crate::m3::on() {
            return material::draw(&p, &sheet, s, levels, palette);
        }
        let r = shape.inner(PAD);
        let accent = readable(palette.primary, palette);
        let connected: Vec<&BluetoothDevice> = s.devices.iter().filter(|d| d.connected).collect();
        let paired: Vec<&BluetoothDevice> = s.devices.iter().filter(|d| !d.connected && d.paired).take(MAX_LIST).collect();
        let nearby: Vec<&BluetoothDevice> = s.devices.iter().filter(|d| !d.connected && !d.paired).take(MAX_LIST.saturating_sub(paired.len()).max(MIN_NEARBY)).collect();

        let controls = div()
            .row()
            .items_center()
            .gap(px(CONTROLS_GAP_PX))
            .when(s.powered, |el| {
                let fill = s.discovering.then(|| accent.with_alpha(SCANNING_FILL_ALPHA));
                el.child(icon_button("bt-scan", "refresh", SCAN_BUTTON_PX, if s.discovering { accent } else { palette.on_surface_variant }, fill, {
                    let on = s.discovering;
                    move |_, cx| search(!on, cx)
                }))
            })
            .when(s.available, |el| {
                el.child(div().id("bt-power").cursor_pointer().child(panel_fx::switch(s.powered, palette)).on_click({
                    let on = s.powered;
                    move |_, _, cx| send(cx, BluetoothCommand::SetPower(!on))
                }))
            });
        let mut h = PAD * 2.0 + header_h();
        let mut col = div()
            .size_full()
            .p(px(PAD))
            .flex()
            .flex_col()
            .child(reveal(&p, 0, header(if s.powered { "bluetooth" } else { "bluetooth-off" }, accent, t("Bluetooth"), subtitle(s), palette, Some(controls.into_any_element()))));
        if !s.available || !s.powered {
            h += GAP + EMPTY_H;
            let (title, hint) = if s.available {
                (t("Bluetooth is off"), t("Turn it on to connect your devices"))
            } else {
                (t("No Bluetooth adapter"), t("Plug in an adapter or enable it in firmware"))
            };
            let mut block = div().flex().flex_col().items_center().child(empty_state("bluetooth-off", title, hint, EMPTY_H - EMPTY_ACTION_H, palette));
            if s.available {
                block = block.child(pill_button("bt-on", Some("bluetooth"), t("Turn on"), accent, palette, |_, cx| send(cx, BluetoothCommand::SetPower(true))));
            }
            col = col.child(div().h(px(GAP))).child(reveal(&p, 1, block));
        } else if s.devices.is_empty() {
            h += GAP + EMPTY_H;
            let mut block = div().flex().flex_col().items_center().child(empty_state("bluetooth", t("No devices yet"), t("Put a device in pairing mode, then search"), EMPTY_H - EMPTY_ACTION_H, palette));
            if !s.discovering {
                block = block.child(pill_button("bt-search", Some("search"), t("Search"), accent, palette, move |_, cx| search(true, cx)));
            }
            col = col.child(div().h(px(GAP))).child(reveal(&p, 1, block));
        } else {
            let mut idx = 1;
            if !connected.is_empty() {
                h += GAP + connected.len() as f32 * CARD_H + (connected.len() as f32 - 1.0) * CARD_GAP_PX;
                col = col.child(div().h(px(GAP))).child(reveal(
                    &p,
                    idx,
                    div().flex().flex_col().gap(px(CARD_GAP_PX)).children(connected.iter().enumerate().map(|(i, d)| connected_card(i, d, levels, palette, r))),
                ));
                idx += 1;
            }
            for (label, key, list) in [(t("PAIRED"), "bt-paired", &paired), (t("NEARBY"), "bt-nearby", &nearby)] {
                if list.is_empty() {
                    continue;
                }
                h += GAP + section_px() + list.len() as f32 * ROW_H;
                col = col.child(div().h(px(GAP))).child(reveal(
                    &p,
                    idx,
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(SECTION_GAP_PX))
                        .child(section(label, palette, None))
                        .child(div().flex().flex_col().children(list.iter().enumerate().map(|(i, d)| crate::components::lists::item(i, list.len(), palette, device_row(key, i, d, palette))))),
                ));
                idx += 1;
            }
        }
        size_cell.set(size(px(PANEL_W), px(h)));
        col.into_any_element()
    }
}

// ── Bar item: the glyph and count, or a chip with the device ─────────────

/// The bar item's look (`bar_style`, `bar_width`), resolved once per
/// config snapshot.
#[derive(Copy, Clone, Debug, PartialEq)]
struct BarLook {
    style: BluetoothBar,
    width: f32,
}

impl ConfigSettings for BarLook {
    type Scope = ();

    fn resolve(config: &ShellConfig, _: Lang, _: ()) -> Self {
        let p = &config.plugins;
        let w = p.setting(ID, "bar_width", BLUETOOTH_BAR_WIDTH).clamp(BLUETOOTH_BAR_WIDTH_RANGE.0, BLUETOOTH_BAR_WIDTH_RANGE.1);
        Self { style: BluetoothBar::parse(p.setting_str(ID, "bar_style")), width: w as f32 }
    }
}

thread_local! {
    static BAR_LOOK: RefCell<SettingsCache<BarLook>> = const { RefCell::new(SettingsCache::new()) };
}

fn bar_look(config: &Arc<ShellConfig>) -> BarLook {
    *BAR_LOOK.with(|l| l.borrow_mut().get(config, mandara_i18n::language(), ()))
}

/// What a chip shows: the one connected device, or how many are.
#[derive(Debug, PartialEq)]
enum Shown<'a> {
    Nothing,
    One(&'a BluetoothDevice),
    Several(usize),
}

fn shown(s: &BluetoothState) -> Shown<'_> {
    let mut connected = s.devices.iter().filter(|d| d.connected);
    match (connected.next(), connected.count()) {
        (None, _) => Shown::Nothing,
        (Some(d), 0) => Shown::One(d),
        (Some(_), more) => Shown::Several(more + 1),
    }
}

/// The text of a chip, kept between renders: re-made only when the
/// device's name or the count changes.
#[derive(Default)]
struct BarText {
    name: bar_chip::TextSlot,
    several: Cached<usize>,
}

fn bar_view(text_slot: &RefCell<BarText>, palette: &MandaraPalette, cx: &App) -> AnyElement {
    let hub = hub(cx);
    let s = &hub.read(cx).bluetooth;
    if !s.available {
        return div().into_any_element();
    }
    let connected = s.connected_count();
    let tint = if connected > 0 {
        palette.primary
    } else if s.powered {
        palette.on_surface
    } else {
        palette.on_surface_variant.with_alpha(BAR_OFF_ALPHA)
    };
    let size = crate::style::bar_icon(BAR_ICON_PX);
    let adapter = icon(if s.powered { "bluetooth" } else { "bluetooth-off" }, size, tint);
    let look = bar_look(&crate::state::config(cx).read(cx).snapshot());
    // A side bar has no room for names: the classic glyph and count there.
    if look.style == BluetoothBar::Icon || crate::bar::vertical(cx) {
        return div()
            .flex()
            .items_center()
            .gap(px(BAR_GAP_PX))
            .child(adapter)
            .when(connected > 0, |el| el.child(div().text_size(px(text::label())).font_features(tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(crate::bar::badge::label(connected))))
            .into_any_element();
    }
    // Tabular figures only where numbers change (the battery figure), not on names.
    let row = bar_chip::text_row(bar_chip::GLYPH_GAP_PX);
    match shown(s) {
        Shown::Nothing => row.child(adapter).into_any_element(),
        Shown::Several(n) => {
            let label = text_slot.borrow_mut().several.get(n, |n| tf("{n} devices", &[("n", n)]));
            row.child(adapter).child(bar_chip::label(label, look.width, palette.on_surface)).into_any_element()
        }
        Shown::One(d) => {
            let name = text_slot.borrow_mut().name.get(d.name.trim());
            let battery = d.battery.filter(|_| look.style == BluetoothBar::Battery);
            let (critical, warn) = battery_levels(cx);
            row.child(icon(device_icon(&d.icon), size, palette.primary))
                .child(bar_chip::label(name, look.width, palette.on_surface))
                .when_some(battery, |el, b| {
                    let color = if b <= critical { palette.urgent_coral } else if b <= warn { palette.warning_amber } else { palette.success_emerald };
                    let frac = f32::from(b) / PERCENT;
                    el.child(
                        div()
                            .row()
                            .items_center()
                            .gap(px(BAR_BATTERY_GAP_PX))
                            .flex_none()
                            .child(ring(frac, BAR_BATTERY_RING_PX, BATTERY_RING_STROKE_PX, readable(color, palette), palette.on_surface.with_alpha(BATTERY_TRACK_ALPHA)))
                            .child(div().w(px(BAR_BATTERY_W_PX)).font_features(tabular_nums()).text_color(palette.on_surface_variant.hsla()).child(percent_text(frac))),
                    )
                })
                .into_any_element()
        }
    }
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, tk("Bluetooth"), tk("Bluetooth devices"), Some(Zone::Right)), |window, cx, panel_cx| {
        let text_slot = RefCell::new(BarText::default());
        let bar = domain_view(Domains::BLUETOOTH, None, move |palette, _, cx| bar_view(&text_slot, palette, cx), window, cx);
        let size_cell = Rc::new(Cell::new(size(px(PANEL_W), px(INITIAL_PANEL_H))));
        let panel = domain_view_observing(Domains::BLUETOOTH, None, move |cx| on_panel_shown(ID, cx, panel_shown), panel_view(panel_cx.clone(), size_cell.clone()), window, cx);
        PluginInstance {
            bar: Some(bar),
            panel: Some(PanelSpec { view: panel, size: size_cell }),
            on_secondary_click: Some(Rc::new(|_, cx| {
                let on = hub(cx).read(cx).bluetooth.powered;
                send(cx, BluetoothCommand::SetPower(!on));
            })),
            ..PluginInstance::empty()
        }
    });

    r.command(ID, CommandSpec::new("bluetooth status", tk("Adapter state and devices"), |_, cx| Ok(json(&hub(cx).read(cx).bluetooth))));
    r.command(ID, CommandSpec::new_output("bluetooth refresh", tk("Refresh Bluetooth state without restarting the shell"), |_, cx| request(cx, BluetoothCommand::Refresh)));
    r.command(
        ID,
        CommandSpec::new_output("bluetooth power", tk("Turn the adapter on or off"), |a, cx| request(cx, BluetoothCommand::SetPower(a.bool(0)?)))
            .arg(ArgSpec::required("state", ArgKind::Bool, tk("on / off"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("bluetooth scan", tk("Start or stop discovery"), |a, cx| {
            let on = a.bool(0)?;
            // The command's search now, which no closing panel ends.
            cx.set_global(PanelSearch(false));
            request(cx, BluetoothCommand::SetDiscovery(on))
        })
            .arg(ArgSpec::required("state", ArgKind::Bool, tk("on / off"))),
    );
    r.command(
        ID,
        CommandSpec::new_output("bluetooth connect", tk("Connect a device by name or address"), |a, cx| request(cx, BluetoothCommand::Connect(a.rest(0))))
            .arg(ArgSpec::required("device", ArgKind::String, tk("device name or MAC address")))
            .example("bluetooth connect WH-1000XM5"),
    );
    r.command(
        ID,
        CommandSpec::new_output("bluetooth disconnect", tk("Disconnect a device by name or address"), |a, cx| request(cx, BluetoothCommand::Disconnect(a.rest(0))))
            .arg(ArgSpec::required("device", ArgKind::String, tk("device name or MAC address"))),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_icons() {
        assert_eq!(device_icon("audio-headset"), "headphones");
        assert_eq!(device_icon("input-keyboard"), "keyboard");
        assert_eq!(device_icon("input-mouse"), "pointer");
        assert_eq!(device_icon(""), "bluetooth");
        assert_eq!(device_icon("Audio-Card"), "headphones");
        assert!(contains_ci("input-Gaming", "gaming") && !contains_ci("ab", "abc"));
    }

    #[test]
    fn chips_show_the_one_device_or_how_many() {
        let device = |name: &str, connected| {
            let mut d = BluetoothDevice::default();
            d.name = name.into();
            d.connected = connected;
            d
        };
        let mut s = BluetoothState { available: true, powered: true, devices: vec![device("Keyboard", false)], ..Default::default() };
        assert_eq!(shown(&s), Shown::Nothing);
        s.devices.push(device("Buds", true));
        assert!(matches!(shown(&s), Shown::One(d) if d.name == "Buds"));
        s.devices.push(device("Mouse", true));
        s.devices.push(device("Pad", true));
        assert_eq!(shown(&s), Shown::Several(3));
    }

    /// Every bar's panel hears of an opening and a closing; one search
    /// starts, and only the panel's own is stopped.
    #[test]
    fn panels_start_one_search_and_stop_only_their_own() {
        let s = BluetoothState { available: true, powered: true, ..Default::default() };
        assert_eq!(search_change(true, false, &s), Some(true));
        assert_eq!(search_change(true, true, &s), None, "a second bar's panel");
        assert_eq!(search_change(false, true, &s), Some(false));
        assert_eq!(search_change(false, false, &s), None, "a command's search goes on");
        assert_eq!(search_change(true, false, &BluetoothState { discovering: true, ..s.clone() }), None);
        assert_eq!(search_change(true, false, &BluetoothState { powered: false, ..s }), None);
    }

    #[test]
    fn the_bar_keeps_its_glyph_until_a_chip_is_picked() {
        let l = bar_look(&Arc::new(ShellConfig::default()));
        assert_eq!(l, BarLook { style: BluetoothBar::Icon, width: BLUETOOTH_BAR_WIDTH as f32 });
        let mut c = ShellConfig::default();
        c.plugins.settings.insert(ID.into(), toml::from_str("bar_style = \"battery\"\nbar_width = 9999").unwrap());
        assert_eq!(bar_look(&Arc::new(c)), BarLook { style: BluetoothBar::Battery, width: BLUETOOTH_BAR_WIDTH_RANGE.1 as f32 });
    }
}
