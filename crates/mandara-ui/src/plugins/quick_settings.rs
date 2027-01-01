//! Quick settings: toggle tiles for the sidebar (Wi-Fi, Bluetooth,
//! light/dark appearance, keep-awake, night light, mute all sound,
//! presentation mode when its plugin is on, and
//! KeePassXC when it's installed), a screen brightness slider (laptop
//! backlight or DDC/CI monitors), an optional brightness chip for the bar,
//! plus the keep-awake command.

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

use std::rc::Rc;

use gpui::{App, Bounds, Global, InteractiveElement as _, IntoElement, ParentElement, ScrollDelta, ScrollEvent, Styled, canvas, div, point, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui as _;
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, PluginInstance, PluginManifest, PluginRegistry};
use mandara_services::{BluetoothCommand, NetworkCommand};
use mandara_theme::MandaraPalette;
use serde_json::json;

use super::model_view;
use crate::bidi::Bidi as _;
use crate::display_brightness::Own;
use crate::hub::{Domains, hub};
use crate::fonts::tabular_nums;
use crate::kit::{text, tile, tile_shape, tokens};
use crate::state::{config, update_config};

pub const ID: &str = "quick-settings";

/// The brightness slider's id (its drag state in [`crate::slider_model`]).
const BRIGHTNESS_SLIDER: &str = "qs-brightness";
/// Gap between the brightness label line and its slider.
const BRIGHTNESS_ROW_GAP_PX: f32 = 6.0;
const PERCENT: f32 = 100.0;
/// Scrolling on the bar chip moves the brightness by this much a notch,
/// like the brightness keys' default step.
const CHIP_SCROLL_STEP: f32 = 0.05;
/// The bar chip's brightness writes, coalesced like a slider's.
const CHIP_SCROLL_KEY: &str = "quick-settings-brightness-chip";
/// Scroll smaller than this (a touchpad's settle) changes nothing.
const CHIP_SCROLL_DEAD_ZONE: f32 = 0.01;
/// Ink of the band over the software part of the brightness track: visible
/// against both the fill and the rest of the track without hiding either.
const SOFTWARE_BAND_ALPHA: f32 = 0.14;
/// Width of the hairline where hardware dimming ends and the overlay starts.
const SOFTWARE_TICK_W_PX: f32 = 2.0;
/// The bar chip's icon size and its gap to the percentage.
const BAR_ICON_PX: f32 = 15.0;
const BAR_GAP_PX: f32 = 5.0;

/// X offsets of a slider's software zone, from value 0 to `zone`, measured
/// from the slider's start. Mirrored with the track in right-to-left layouts.
fn software_zone_x(track: crate::slider_model::Track, zone: f32, width: f32, rtl: bool) -> (f32, f32) {
    (track.position_of(0.0, 0.0, width, rtl), track.position_of(zone, 0.0, width, rtl))
}

/// Percent of the current dimming the overlay supplies, when the displayed
/// value is inside the software zone. Derived from `shown` so a drag shows
/// the chip at once, without waiting for the write's echo, and hides it as
/// soon as the value is back above the ceiling. This is the same continuous
/// overlay opacity the shell paints, not the width of the software range.
fn software_chip(shown: f32, zone: Option<f32>, floor: f32) -> Option<u32> {
    zone.and_then(|z| (shown < z).then(|| (crate::soft_brightness::alpha_for(shown, floor, z) * PERCENT).round() as u32))
}

/// Holds the logind idle/sleep inhibitor while keep-awake is on.
#[derive(Default)]
pub struct KeepAwake(Option<mandara_services::session::Inhibitor>);
impl Global for KeepAwake {}

pub fn keep_awake_active(cx: &App) -> bool {
    cx.try_global::<KeepAwake>().is_some_and(|k| k.0.is_some())
}

pub fn set_keep_awake(on: bool, cx: &mut App) -> Result<bool, String> {
    if !cx.has_global::<KeepAwake>() {
        cx.set_global(KeepAwake::default());
    }
    if on && !keep_awake_active(cx) {
        let inhibitor = mandara_services::session::inhibit_idle("Keep awake")?;
        cx.global_mut::<KeepAwake>().0 = Some(inhibitor);
    } else if !on {
        // Dropping the inhibitor's fd releases the lock.
        cx.global_mut::<KeepAwake>().0 = None;
    }
    cx.refresh_windows();
    Ok(on)
}

/// Keep toggle behavior shared while a menu supplies only its frame.
fn decorated_toggle(
    decorate: &impl Fn(gpui::Stateful<gpui::Div>, &'static str, bool) -> gpui::Stateful<gpui::Div>,
    id: &'static str,
    icon: &'static str,
    label: impl Into<gpui::SharedString>,
    detail: Option<String>,
    active: bool,
    palette: &MandaraPalette,
    on_click: impl Fn(&mut gpui::Window, &mut App) + 'static,
) -> gpui::AnyElement {
    tile_shape(decorate(tile(id, icon, label, detail, active, palette, on_click), id, active), id, active)
}

/// What the tiles show besides the settings. Not all of it tells its own
/// changes, so views compare it when the hub reports something.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shown {
    services: u64,
    awake: bool,
    night: bool,
    presenting: bool,
    /// KeePassXC is offered, and unlocked.
    keepass: (bool, bool),
}

impl Shown {
    fn of(cx: &App) -> Self {
        Self {
            services: hub(cx).read(cx).revision(Domains::NETWORK.union(Domains::BLUETOOTH).union(Domains::AUDIO)),
            awake: keep_awake_active(cx),
            night: crate::night_light::active(cx),
            presenting: super::presentation::active(cx),
            keepass: (crate::keepassxc_prompt::available(cx), crate::keepassxc_prompt::unlocked(cx)),
        }
    }
}

/// Redraws `view`, which holds the [`tiles`], when one of them changed.
pub(super) fn follow_tiles(view: &gpui::AnyView, cx: &mut App) {
    let hub = hub(cx);
    let mut seen = Shown::of(cx);
    super::follow_with(view, &hub, move |_, cx| {
        let now = Shown::of(cx);
        std::mem::replace(&mut seen, now) != now
    }, cx);
    // It tells its changes itself, also when nothing else happens.
    let presentation = super::presentation::model(cx);
    super::follow(view, &presentation, cx);
}

/// The toggle tiles (Wi-Fi, Bluetooth, appearance, keep awake, night
/// light, mute all, presentation, KeePassXC) and the brightness slider: the sidebar card,
/// and the main menu's home page.
/// `output` is the display they are on, which the brightness slider changes.
pub fn tiles(palette: &MandaraPalette, output: &str, cx: &mut App) -> gpui::AnyElement {
    tiles_with(palette, output, false, cx, |tile, _, _| tile)
}

/// Reuse the same controls with the containing surface's card decoration.
/// Sidebar callers retain the ordinary quick-toggle appearance.
///
/// `grow`: the rows share the height they are given, level with what stands
/// beside them; `decorate` then lets the tiles grow with their rows.
pub(super) fn tiles_with(
    palette: &MandaraPalette,
    output: &str,
    grow: bool,
    cx: &mut App,
    decorate: impl Fn(gpui::Stateful<gpui::Div>, &'static str, bool) -> gpui::Stateful<gpui::Div>,
) -> gpui::AnyElement {
                let hub = hub(cx).read(cx);
                let (net, bt) = (&hub.network, &hub.bluetooth);
                let (wifi_on, bt_on) = (net.wifi_enabled, bt.powered);
                let dark = config(cx).read(cx).get().theme.mode.is_dark();
                let awake = keep_awake_active(cx);
                let row1 = div()
                    .row()
                    .gap(px(tokens::SM))
                    .child(decorated_toggle(
                        &decorate,
                        "qs-wifi",
                        super::network::status_icon(net),
                        mandara_i18n::t("Wi-Fi"),
                        Some(if net.wifi_enabled && !net.primary.is_empty() { net.primary.clone() } else if net.wifi_enabled { mandara_i18n::t("On").into() } else { mandara_i18n::t("Off").into() }),
                        net.wifi_enabled,
                        palette,
                        move |_, cx| {
                            if let Some(s) = super::hub_network(cx) {
                                s.send(NetworkCommand::SetWifi(!wifi_on));
                            }
                        },
                    ))
                    .child(decorated_toggle(
                        &decorate,
                        "qs-bt",
                        if bt.powered { "bluetooth" } else { "bluetooth-off" },
                        mandara_i18n::t("Bluetooth"),
                        // FreeBSD has no BlueZ: the tile says so and does nothing.
                        Some(if cfg!(target_os = "freebsd") {
                            mandara_i18n::t("Not available here").into()
                        } else if !bt.powered {
                            mandara_i18n::t("Off").into()
                        } else if bt.connected_count() > 0 {
                            mandara_i18n::tf("{count} connected", &[("count", &bt.connected_count())])
                        } else {
                            mandara_i18n::t("On").into()
                        }),
                        bt.powered,
                        palette,
                        move |_, cx| {
                            if let Some(s) = super::hub_bluetooth(cx).filter(|_| !cfg!(target_os = "freebsd")) {
                                s.send(BluetoothCommand::SetPower(!bt_on));
                            }
                        },
                    ));
                let row2 = div()
                    .row()
                    .gap(px(tokens::SM))
                    .child(decorated_toggle(
                        &decorate,
                        "qs-theme",
                        if dark { "moon" } else { "sun" },
                        if dark { mandara_i18n::t("Dark") } else { mandara_i18n::t("Light") },
                        Some(mandara_i18n::t("Appearance").into()),
                        dark,
                        palette,
                        |_, cx| {
                            let mode = config(cx).read(cx).get().theme.mode.toggled();
                            update_config(cx, |c| c.theme.mode = mode);
                        },
                    ))
                    .child(decorated_toggle(
                        &decorate,
                        "qs-awake",
                        "coffee",
                        mandara_i18n::t("Keep awake"),
                        Some(if awake { mandara_i18n::t("On").into() } else { mandara_i18n::t("Off").into() }),
                        awake,
                        palette,
                        move |_, cx| {
                            let _ = set_keep_awake(!awake, cx);
                        },
                    ));
                let night = crate::night_light::active(cx);
                let all_muted = crate::hub::hub(cx).read(cx).audio.all_muted;
                let row3 = div()
                    .row()
                    .gap(px(tokens::SM))
                    .child(decorated_toggle(
                        &decorate,
                        "qs-night-light",
                        "sunset",
                        mandara_i18n::t("Night light"),
                        Some(if night { mandara_i18n::t("Warm").into() } else { mandara_i18n::t("Off").into() }),
                        night,
                        palette,
                        |_, cx| {
                            crate::night_light::toggle(cx);
                            cx.refresh_windows();
                        },
                    ))
                    // Global mute (every output and app; `audio mute-all`).
                    .child(decorated_toggle(
                        &decorate,
                        "qs-mute-all",
                        if all_muted { "volume-off" } else { "volume-high" },
                        mandara_i18n::t("Mute all"),
                        Some(if all_muted { mandara_i18n::t("All sound muted").into() } else { mandara_i18n::t("Off").into() }),
                        all_muted,
                        palette,
                        |_, cx| {
                            if let Some(s) = crate::hub::hub(cx).read(cx).audio_service.clone() {
                                s.send(mandara_services::AudioCommand::ToggleMuteAll);
                            }
                        },
                    ));
                // Presentation mode (when its plugin is on) and KeePassXC (when
                // it's installed and Mandara's dialog is on) share a row.
                let presentation = {
                    let cfg = config(cx).read(cx).snapshot();
                    cx.global::<mandara_plugins::PluginRegistry>().is_enabled(super::presentation::ID, &cfg.plugins)
                }
                .then(|| {
                    let on = super::presentation::active(cx);
                    decorated_toggle(
                        &decorate,
                        "qs-presentation",
                        "monitor",
                        mandara_i18n::t("Presenting"),
                        Some(if on { mandara_i18n::t("On").into() } else { mandara_i18n::t("Off").into() }),
                        on,
                        palette,
                        move |_, cx| super::presentation::set(!on, false, cx),
                    )
                });
                let keepass = crate::keepassxc_prompt::available(cx).then(|| {
                    let open = crate::keepassxc_prompt::unlocked(cx);
                    decorated_toggle(
                        &decorate,
                        "qs-keepassxc",
                        if open { "lock-open" } else { "key" },
                        mandara_i18n::t("KeePassXC"),
                        Some(if open { mandara_i18n::t("Unlocked").into() } else { mandara_i18n::t("Unlock").into() }),
                        open,
                        palette,
                        |_, cx| {
                            if let Err(e) = crate::keepassxc_prompt::open(None, cx) {
                                tracing::warn!("keepassxc: {e}");
                            }
                        },
                    )
                });
                let row4 = (presentation.is_some() || keepass.is_some()).then(|| div().row().gap(px(tokens::SM)).children(presentation).children(keepass));
                // Screen brightness, when this machine can change it.
                let own = crate::display_brightness::own(output, cx).map(|own| own_brightness(own, output, palette));
                let brightness = own.or_else(|| crate::osd::brightness_level(cx).map(|level| {
                    let held = crate::slider_model::held(&BRIGHTNESS_SLIDER.into());
                    let shown = held.unwrap_or(level);
                    let soft = crate::soft_brightness::software(cx);
                    let zone = crate::soft_brightness::software_zone(cx);
                    let chip = (soft || held.is_some()).then(|| software_chip(shown, zone, crate::soft_brightness::effective_floor(cx))).flatten();
                    // A tint over the software part of the track and a tick at
                    // the hardware floor: the one slider reads as two ranges.
                    let marker = zone.map(|zone| {
                        let track = crate::slider::Size::Large.track();
                        let d = crate::slider::Size::Large.drawn();
                        let rtl = crate::bidi::rtl();
                        let band = palette.primary.with_alpha(SOFTWARE_BAND_ALPHA).hsla();
                        let tick = palette.primary.hsla();
                        canvas(|_, _, _| {}, move |bounds, _, window, _| {
                            let (a, b) = software_zone_x(track, zone, f32::from(bounds.size.width), rtl);
                            let (left, right) = (a.min(b), a.max(b));
                            let y = (d.h - d.track_h) / 2.0;
                            window.paint_quad(gpui::fill(
                                Bounds::new(point(bounds.origin.x + px(left), bounds.origin.y + px(y)), gpui::size(px(right - left), px(d.track_h))),
                                band,
                            ).corner_radii(px(d.track_h / 2.0)));
                            window.paint_quad(gpui::fill(
                                Bounds::new(point(bounds.origin.x + px(b - SOFTWARE_TICK_W_PX / 2.0), bounds.origin.y + px(y)), gpui::size(px(SOFTWARE_TICK_W_PX), px(d.track_h))),
                                tick,
                            ).corner_radii(px(SOFTWARE_TICK_W_PX / 2.0)));
                        })
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                    });
                    div()
                        .pt(px(tokens::XS))
                        .flex()
                        .flex_col()
                        .gap(px(BRIGHTNESS_ROW_GAP_PX))
                        .child(brightness_head(chip, Some(shown), palette))
                        .child(super::panel_fx::big_slider(BRIGHTNESS_SLIDER, level, "sun", false, palette, |v, _, cx| crate::osd::set_brightness(v, cx)).children(marker))
                        .children(zone.map(|z| div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(format!("{} 0–{}%", mandara_i18n::t("Software dimming"), (z * PERCENT).round()))))
                        .when(soft, |el| el.child(div().text_size(px(text::label())).text_color(palette.on_surface_variant.hsla()).child(mandara_i18n::t("Below the hardware floor, dimming is software-based"))))
                }));
                let rows = [Some(row1), Some(row2), Some(row3), row4].into_iter().flatten().map(|row| row.when(grow, |row| row.flex_grow(1.0)));
                div().when(grow, |el| el.flex_grow(1.0)).flex().flex_col().gap(px(tokens::SM)).children(rows).children(brightness).into_any_element()
}

/// The line over a brightness slider: its name, how much of the dimming is
/// software and the level (none while the monitor is still being asked).
fn brightness_head(software: Option<u32>, shown: Option<f32>, palette: &MandaraPalette) -> gpui::Div {
    div()
        .row()
        .items_center()
        .gap(px(tokens::SM))
        .child(div().flex_1().min_w(px(0.0)).truncate().text_size(px(text::body_s())).child(mandara_i18n::t("Brightness")))
        .children(software.map(|amount| div().font_features(tabular_nums()).text_size(px(text::label())).text_color(palette.primary.hsla()).child(format!("{} {}%", mandara_i18n::t("Software dimming"), amount))))
        .children(shown.map(|shown| div().font_features(tabular_nums()).text_size(px(text::body_s())).text_color(palette.on_surface_variant.hsla()).child(format!("{}%", (shown * PERCENT).round()))))
}

/// The slider of the external monitor `output` alone.
fn own_brightness(own: Own, output: &str, palette: &MandaraPalette) -> gpui::Div {
    // By monitor, so a drag on one never shows on another's slider.
    let id = gpui::ElementId::from((gpui::ElementId::from(BRIGHTNESS_SLIDER), output.to_owned()));
    let level = match own {
        Own::Asking => None,
        Own::Level(level) => Some(level),
    };
    let shown = crate::slider_model::held(&id).or(level);
    let output = output.to_owned();
    div()
        .pt(px(tokens::XS))
        .flex()
        .flex_col()
        .gap(px(BRIGHTNESS_ROW_GAP_PX))
        .child(brightness_head(None, shown, palette))
        .child(super::panel_fx::big_slider(id, level.unwrap_or_default(), "sun", false, palette, move |v, _, cx| crate::display_brightness::set(&output, v, cx)))
}

/// The bar chip's readout, kept pure for the test.
fn brightness_chip_text(level: f32) -> String {
    format!("{}%", (level * PERCENT).round())
}

/// The brightness after scrolling `notches` (up is brighter) from `level`.
fn scrolled_brightness(level: f32, notches: f32) -> Option<f32> {
    (notches.abs() > CHIP_SCROLL_DEAD_ZONE).then(|| (level + notches.signum() * CHIP_SCROLL_STEP).clamp(0.0, 1.0))
}

/// A small bar chip so brightness is reachable without opening the sidebar:
/// scroll on it to change the brightness. The sun turns accent-coloured
/// while part of the dimming is software-based.
fn brightness_chip(palette: &MandaraPalette, cx: &App) -> gpui::AnyElement {
    // The level scrolled to while the hardware catches up.
    let level = crate::slider_model::shown(&gpui::ElementId::from(CHIP_SCROLL_KEY), crate::osd::brightness_level(cx).unwrap_or(0.0));
    let soft = crate::soft_brightness::software(cx);
    let ink = if soft { palette.primary } else { palette.on_surface };
    div()
        .row()
        .items_center()
        .gap(px(BAR_GAP_PX))
        .child(crate::icons::icon("sun", BAR_ICON_PX, ink))
        .child(div().font_features(tabular_nums()).text_size(px(text::label())).text_color(palette.on_surface.hsla()).child(brightness_chip_text(level)))
        .on_scroll(|e: &ScrollEvent, window, cx| {
            let notches = match e.delta {
                ScrollDelta::Lines(l) => l.y,
                ScrollDelta::Pixels(p) => f32::from(p.y) / super::audio::SCROLL_PX_PER_LINE,
            };
            let key = gpui::ElementId::from(CHIP_SCROLL_KEY);
            // From the level last stepped to, so notches faster than the
            // hardware reports back still add up.
            let current = crate::osd::brightness_level(cx).map(|level| crate::slider_model::target(&key, level));
            if let Some(level) = current.and_then(|level| scrolled_brightness(level, notches)) {
                crate::slider_model::nudge(&key, level, Rc::new(|level, _, cx| crate::osd::set_brightness(level, cx)), window, cx);
            }
        })
        .into_any_element()
}

pub fn register(r: &mut PluginRegistry) {
    r.register(PluginManifest::builtin(ID, mandara_i18n::tk("Quick settings"), mandara_i18n::tk("Toggles for the sidebar"),None), |window, cx, panel_cx| {
        // The bar view reads only statics and the config snapshot; `set_level`
        // refreshes windows, so no timer is needed to keep it current.
        let bar = model_view(None, |palette, _, cx| brightness_chip(palette, cx), window, cx);
        // A card is built each time the sidebar opens on its display.
        if panel_cx.is_card() {
            crate::display_brightness::look(panel_cx.monitor(), cx);
        }
        let sidebar = model_view(None, move |palette, _, cx| tiles(palette, panel_cx.monitor(), cx), window, cx);
        follow_tiles(&sidebar, cx);
        PluginInstance {
            bar: Some(bar),
            sidebar: Some(sidebar),
            on_click: Some(Rc::new(|_, cx| crate::state::shell(cx).update(cx, |s, cx| s.set_sidebar(true, cx)))),
            ..PluginInstance::empty()
        }
    });
    // The tiles read the hub and settings; nothing outside the view.
    r.sidebar_card(ID, mandara_plugins::CardRelease::Views);
    r.command(
        ID,
        CommandSpec::new("keep-awake", mandara_i18n::tk("Block idle and sleep (logind inhibitor)"), |a, cx| {
            let on = match a.str(0)? {
                "toggle" => !keep_awake_active(cx),
                other => matches!(other, "on" | "true" | "1"),
            };
            Ok(json!({ "keep_awake": set_keep_awake(on, cx)? }))
        })
        .arg(ArgSpec::required("state", ArgKind::Enum, mandara_i18n::tk("on / off / toggle")).choices(&["on", "off", "toggle"])),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_chip_rounds_the_brightness_percentage() {
        assert_eq!(brightness_chip_text(0.5), "50%");
        assert_eq!(brightness_chip_text(0.0), "0%");
        assert_eq!(brightness_chip_text(1.0), "100%");
    }

    #[test]
    fn scrolling_the_chip_steps_the_brightness() {
        let percent = |level: f32, notches: f32| scrolled_brightness(level, notches).map(|v| (v * PERCENT).round());
        assert_eq!(percent(0.5, 1.0), Some(55.0));
        assert_eq!(percent(0.5, -3.0), Some(45.0), "one step per scroll event, whatever its size");
        assert_eq!(percent(0.98, 1.0), Some(100.0));
        assert_eq!(percent(0.02, -1.0), Some(0.0));
        assert_eq!(scrolled_brightness(0.5, 0.005), None, "a touchpad's settle changes nothing");
    }

    /// The chip tracks the displayed value, not a delayed hardware echo.
    #[test]
    fn the_chip_follows_the_displayed_value() {
        let floor = 0.2 / 3.0;
        assert_eq!(software_chip(0.1, Some(0.2), floor), Some(25));
        assert_eq!(software_chip(0.0, Some(0.2), floor), Some(100));
        assert_eq!(software_chip(0.2, Some(0.2), floor), None);
        assert_eq!(software_chip(0.3, Some(0.2), floor), None);
        assert_eq!(software_chip(0.1, None, floor), None);
    }

    /// The marker follows the handle's travel and mirrors with the slider.
    #[test]
    fn the_software_zone_follows_the_track_and_its_mirror() {
        let track = crate::slider::Size::Large.track();
        let width = 260.0;
        let (start, end) = software_zone_x(track, 0.2, width, false);
        assert!((start - track.start_inset).abs() < 1e-3);
        assert!((end - track.position_of(0.2, 0.0, width, false)).abs() < 1e-3);
        let (rtl_start, rtl_end) = software_zone_x(track, 0.2, width, true);
        assert!((width - rtl_start - track.start_inset).abs() < 1e-3);
        assert!(((rtl_start - rtl_end).abs() - (start - end).abs()).abs() < 1e-3);
    }
}
