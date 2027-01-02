//! The Bluetooth panel in Material 3: what is connected in containers of
//! their own, then paired and nearby devices as expressive lists.

// AI agents: follow the rules for plugin code in docs/performance.md.

use super::*;
use crate::components::shapes::Shape;
use crate::m3::{self, Button, ButtonKind, Item, Tone};

const BADGE_PX: f32 = 48.0;
const ITEM_BADGE_PX: f32 = 36.0;
const ROW_GAP: f32 = 12.0;
const RING_PX: f32 = 20.0;
const RING_STROKE_PX: f32 = 3.0;

pub(super) fn draw(panel: &PanelCx, sheet: &m3::Sheet, s: &BluetoothState, levels: (u8, u8), p: &MandaraPalette) -> AnyElement {
    let mut actions = Vec::with_capacity(2);
    if s.powered {
        let on = s.discovering;
        actions.push(m3::icon_button("bt-scan", "refresh", 40.0, on.then(|| Tone::secondary_container(p)), p, move |_, cx| search(!on, cx)).into_any_element());
    }
    if s.available {
        let on = s.powered;
        actions.push(div().id("bt-power").px(px(crate::kit::tokens::XS)).cursor_pointer().child(m3::switch(on, p)).on_click(move |_, _, cx| send(cx, BluetoothCommand::SetPower(!on))).into_any_element());
    }
    let status = (s.powered && s.discovering).then(|| subtitle(s));
    let mut blocks = Vec::with_capacity(5);
    blocks.push(reveal(panel, 0, m3::top_bar(t("Bluetooth"), status, actions, p)));
    if !s.available || !s.powered {
        let (title, hint) = if s.available { (t("Bluetooth is off"), t("Turn it on to connect your devices")) } else { (t("No Bluetooth adapter"), t("Plug in an adapter or enable it in firmware")) };
        let action = s.available.then(|| m3::button("bt-on", Button::new(ButtonKind::Filled, Some("bluetooth"), t("Turn on")), p, |_, cx| send(cx, BluetoothCommand::SetPower(true))).into_any_element());
        blocks.push(reveal(panel, 1, nothing("bluetooth-off", title, hint, action, p)));
    } else if s.devices.is_empty() {
        let action = (!s.discovering).then(|| m3::button("bt-search", Button::new(ButtonKind::Filled, Some("search"), t("Search")), p, |_, cx| search(true, cx)).into_any_element());
        blocks.push(reveal(panel, 1, nothing("bluetooth", t("No devices yet"), t("Put a device in pairing mode, then search"), action, p)));
    } else {
        let connected = s.devices.iter().filter(|d| d.connected).enumerate().map(|(i, d)| connected(i, d, levels, p));
        let heroes: smallvec::SmallVec<[AnyElement; 2]> = connected.collect();
        if !heroes.is_empty() {
            blocks.push(reveal(panel, 1, div().flex().flex_col().gap(px(crate::kit::tokens::SM)).children(heroes)));
        }
        let paired = s.devices.iter().filter(|d| !d.connected && d.paired).count().min(MAX_LIST);
        let nearby = MAX_LIST.saturating_sub(paired).max(MIN_NEARBY);
        for (index, label, key, is_paired, most) in [(2, t("PAIRED"), "bt-paired", true, MAX_LIST), (3, t("NEARBY"), "bt-nearby", false, nearby)] {
            let list = || s.devices.iter().filter(move |d| !d.connected && d.paired == is_paired).take(most);
            let count = list().count();
            if count > 0 {
                let rows = list().enumerate().map(|(i, d)| device(key, i, count, d, p));
                blocks.push(reveal(panel, index, div().flex().flex_col().child(m3::subheader(m3::label(label), None, p)).child(div().flex().flex_col().gap(px(m3::LIST_GAP)).children(rows))));
            }
        }
    }
    sheet.draw(m3::PANEL_W, blocks, p)
}

/// Why there is nothing to list, and what to do about it.
fn nothing(glyph: &'static str, title: &'static str, hint: &'static str, action: Option<AnyElement>, p: &MandaraPalette) -> AnyElement {
    m3::card(p)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(ROW_GAP))
        .child(m3::badge(Shape::Cookie, BADGE_PX, Tone::secondary_container(p), glyph))
        .child(div().flex().flex_col().items_center().text_center().child(m3::line(title, m3::TITLE_MEDIUM, p.on_surface)).child(m3::set(div(), m3::BODY_MEDIUM).text_color(p.on_surface_variant.hsla()).child(hint)))
        .children(action)
        .into_any_element()
}

fn connected(i: usize, d: &BluetoothDevice, (critical, warn): (u8, u8), p: &MandaraPalette) -> AnyElement {
    let tone = Tone::primary_container(p);
    let address = d.address.clone();
    let battery = d.battery.map(|b| {
        let level = f32::from(b) / PERCENT;
        let color = if b <= critical { p.urgent_coral } else if b <= warn { p.warning_amber } else { tone.fg };
        div().flex_1().row().items_center().gap(px(crate::kit::tokens::SM)).child(ring(level, RING_PX, RING_STROKE_PX, color, tone.fg.with_alpha(BATTERY_TRACK_ALPHA))).child(m3::figure(percent_text(level), m3::TITLE_MEDIUM, tone.fg))
    });
    m3::hero(tone)
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
        .child(
            div()
                .row()
                .items_center()
                .gap(px(ROW_GAP))
                .child(m3::badge(Shape::Cookie, BADGE_PX, Tone::primary(p), device_icon(&d.icon)))
                .child(div().flex_1().min_w(px(0.0)).flex().flex_col().child(m3::line(d.name.clone(), m3::TITLE_LARGE, tone.fg)).child(m3::line(t("Connected"), m3::BODY_MEDIUM, tone.fg))),
        )
        .child(
            div()
                .h(px(m3::BUTTON_H))
                .row()
                .items_center()
                .child(battery.unwrap_or_else(|| div().flex_1()))
                .child(m3::button(("bt-disconnect", i), Button::new(ButtonKind::Filled, None, t("Disconnect")), p, move |_, cx| send(cx, BluetoothCommand::Disconnect(address.clone())))),
        )
        .into_any_element()
}

fn device(key: &'static str, i: usize, count: usize, d: &BluetoothDevice, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let address = d.address.clone();
    let status: SharedString = match (d.paired, d.battery) {
        (true, Some(b)) => tf("Paired · {level}%", &[("level", &b)]).into(),
        (true, None) => t("Paired").into(),
        (false, _) => t("Available").into(),
    };
    Item::new((key, i), d.name.clone())
        .supporting(status)
        .leading(m3::badge(Shape::Circle, ITEM_BADGE_PX, Tone::secondary_container(p), device_icon(&d.icon)))
        .trailing(m3::line(t("Connect"), m3::LABEL_LARGE, p.primary))
        .at(i, count, p, move |_, cx| send(cx, BluetoothCommand::Connect(address.clone())))
}
