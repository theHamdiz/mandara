//! The Network panel in Material 3: the connection in a container of its
//! own, then VPNs and nearby networks as expressive lists.

// AI agents: follow the rules for plugin code in docs/performance.md.

use super::*;
use crate::components::shapes::Shape;
use crate::m3::{self, Button, ButtonKind, Item, Tone};

const BADGE_PX: f32 = 56.0;
const ITEM_BADGE_PX: f32 = 40.0;
const ROW_GAP: f32 = 16.0;

/// What the panel keeps between frames.
pub(super) struct Panel {
    sheet: m3::Sheet,
    networks: UniformListScrollHandle,
    networks_bar: Rc<crate::scrollbar::ScrollbarState>,
}

impl Panel {
    pub(super) fn new(size: Rc<Cell<gpui::Size<gpui::Pixels>>>) -> Self {
        Self { sheet: m3::Sheet::new(size), networks: UniformListScrollHandle::new(), networks_bar: crate::scrollbar::ScrollbarState::new() }
    }

    pub(super) fn draw(&self, panel: &PanelCx, rates: &Rc<RefCell<Rates>>, vpns: &Rc<RefCell<Vpns>>, p: &MandaraPalette, window: &mut gpui::Window, cx: &mut App) -> AnyElement {
        let view = window.current_view();
        if panel.progress() > 0.0 {
            watch_rates(rates, vpns, panel, window, cx);
            load_vpns(vpns, view, cx);
        }
        let hub = hub(cx);
        let state = &hub.read(cx).network;
        let plugins = &crate::state::config(cx).read(cx).snapshot().plugins;
        let limit = |key: &str, default: i64, (lo, hi): (i64, i64)| plugins.setting(ID, key, default).clamp(lo, hi) as usize;
        let (visible, vpn_limit) = (limit("networks_shown", DEFAULT_NETWORKS_SHOWN, NETWORKS_SHOWN_RANGE), limit("vpns_shown", DEFAULT_VPNS_SHOWN, VPNS_SHOWN_RANGE));
        let wifi = state.wifi_enabled;
        let mut actions = Vec::with_capacity(2);
        if wifi {
            actions.push(m3::icon_button("net-scan", "refresh", 40.0, None, p, |_, cx| send(cx, NetworkCommand::Scan)).into_any_element());
        }
        if wifi || state.wifi_hardware {
            actions.push(div().id("net-wifi-switch").px(px(crate::kit::tokens::XS)).cursor_pointer().child(m3::switch(wifi, p)).on_click(move |_, _, cx| send(cx, NetworkCommand::SetWifi(!wifi))).into_any_element());
        }
        let mut blocks = Vec::with_capacity(4);
        blocks.push(reveal(panel, 0, m3::top_bar(t("Network"), None, actions, p)));
        blocks.push(reveal(panel, 1, connection(state, &mut rates.borrow_mut(), p)));
        let list = &vpns.borrow().list;
        let shown = list.len().min(vpn_limit);
        if shown > 0 {
            let rows = list.iter().take(shown).enumerate().map(|(i, vpn)| vpn_item(i, shown, vpn, vpns, view, p));
            blocks.push(reveal(panel, 2, div().flex().flex_col().child(m3::subheader(t("VPN"), None, p)).child(div().flex().flex_col().gap(px(m3::LIST_GAP)).children(rows))));
        }
        if wifi {
            let count = state.access_points.iter().filter(|a| !a.active).count();
            let total = (count > 0).then(|| m3::figure(count.to_string(), m3::LABEL_LARGE, p.on_surface_variant).into_any_element());
            blocks.push(reveal(panel, 3, div().flex().flex_col().child(m3::subheader(t("Nearby networks"), total, p)).child(self.nearby(count, visible, hub.clone(), p))));
        }
        self.sheet.draw(m3::PANEL_W, blocks, p)
    }

    /// The networks in range: only the rows in view are built.
    fn nearby(&self, count: usize, visible: usize, hub: gpui::Entity<crate::hub::Hub>, p: &MandaraPalette) -> AnyElement {
        if count == 0 {
            return m3::card(p).child(empty_state("wifi-0", t("No networks found"), t("Rescan or move closer to an access point"), EMPTY_LIST_H, p)).into_any_element();
        }
        let step = m3::item_height(true) + m3::LIST_GAP;
        let (palette, lang) = (p.clone(), mandara_i18n::language());
        let rows = move |range: std::ops::Range<usize>, _: &mut gpui::Window, cx: &mut App| {
            let _lang = mandara_i18n::scoped(Some(lang));
            let nearby = hub.read(cx).network.access_points.iter().filter(|a| !a.active).enumerate();
            nearby.skip(range.start).take(range.len()).map(|(i, ap)| network_item(i, count, ap, &palette)).collect::<Vec<_>>()
        };
        let list = uniform_list("m3-networks", count, rows).w_full().h(px(visible.min(count) as f32 * step)).track_scroll(&self.networks);
        let base = self.networks.0.borrow().base_handle.clone();
        crate::scrollbar::with_scrollbar(list, &base, &self.networks_bar, p).into_any_element()
    }
}

/// The connection: what it is, how fast it is right now, and its one action.
fn connection(state: &NetworkState, rates: &mut Rates, p: &MandaraPalette) -> AnyElement {
    let connected = matches!(state.connectivity, Connectivity::Wifi | Connectivity::Ethernet);
    let (tone, badge) = if connected { (Tone::primary_container(p), Tone::primary(p)) } else { (Tone::surface(p), Tone::surface_highest(p)) };
    let (title, detail) = connection_words(state);
    let action = match state.connectivity {
        Connectivity::Wifi => Some(m3::button("net-disconnect", Button::new(ButtonKind::Filled, None, t("Disconnect")), p, |_, cx| send(cx, NetworkCommand::Disconnect))),
        Connectivity::Disconnected if !state.wifi_enabled && state.wifi_hardware => {
            Some(m3::button("net-on", Button::new(ButtonKind::Filled, Some("wifi-4"), t("Turn on")), p, |_, cx| send(cx, NetworkCommand::SetWifi(true))))
        }
        _ => None,
    };
    let speed = (connected && rates.last.is_some()).then(|| {
        // Formatted only when the whole-byte rate changes.
        let (down, up) = (rates.down as u64, rates.up as u64);
        let (down, up) = (rates.down_text.get(down, rate), rates.up_text.get(up, rate));
        let one = |arrow, text: SharedString| div().row().items_center().gap(px(crate::kit::tokens::XS)).child(icon(arrow, 18.0, tone.fg)).child(m3::figure(text, m3::LABEL_LARGE, tone.fg));
        div().flex_1().min_w(px(0.0)).row().items_center().gap(px(ROW_GAP)).child(one("arrow-down", down)).child(one("arrow-up", up))
    });
    let foot = (speed.is_some() || action.is_some()).then(|| div().h(px(m3::BUTTON_H)).row().items_center().child(speed.unwrap_or_else(|| div().flex_1())).children(action));
    m3::hero(tone)
        .flex()
        .flex_col()
        .gap(px(ROW_GAP))
        .child(
            div()
                .row()
                .items_center()
                .gap(px(ROW_GAP))
                .child(m3::badge(if connected { Shape::Cookie } else { Shape::Circle }, BADGE_PX, badge, status_icon(state)))
                .child(div().flex_1().min_w(px(0.0)).flex().flex_col().child(m3::line(title, m3::HEADLINE_SMALL, tone.fg)).child(m3::line(detail, m3::BODY_MEDIUM, tone.fg))),
        )
        .children(foot)
        .into_any_element()
}

fn network_item(i: usize, count: usize, ap: &AccessPoint, p: &MandaraPalette) -> AnyElement {
    const TIERS: [&str; 5] = ["wifi-0", "wifi-1", "wifi-2", "wifi-3", "wifi-4"];
    let signal = TIERS[usize::from(strength_tier(ap.strength)).min(TIERS.len() - 1)];
    let ssid = ap.ssid.clone();
    let row = Item::new(("m3-ap", i), ap.ssid.clone())
        .supporting(format!("{} · {}", if ap.secured { t("Secured") } else { t("Open network") }, band(ap)))
        .leading(m3::badge(Shape::Circle, ITEM_BADGE_PX, Tone::secondary_container(p), signal))
        .trailing(div().when(ap.secured, |el| el.child(icon("lock", 20.0, p.on_surface_variant))))
        .at(i, count, p, move |_, cx| send(cx, NetworkCommand::Connect { ssid: ssid.clone(), password: None }));
    // Every row of a uniform list is as tall as the first: the gap is part of it.
    div().w_full().pb(px(m3::LIST_GAP)).child(row).into_any_element()
}

fn vpn_item(i: usize, count: usize, vpn: &VpnInfo, vpns: &Rc<RefCell<Vpns>>, view: gpui::EntityId, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let (busy, error) = {
        let v = vpns.borrow();
        (v.busy.contains(&vpn.uuid), v.error.as_ref().filter(|(u, _)| *u == vpn.uuid).map(|(_, e)| e.clone()))
    };
    let on = vpn.active || vpn.connecting;
    let item = Item::new(("m3-vpn", i), vpn.name.clone()).leading(m3::badge(Shape::Circle, ITEM_BADGE_PX, if vpn.active { Tone::primary(p) } else { Tone::surface_highest(p) }, "shield")).trailing(m3::switch(on, p));
    let item = match error {
        Some(e) => item.supporting_in(e, p.urgent_coral),
        None => {
            let status = if vpn.active { t("Connected") } else if vpn.connecting || busy { t("Connecting…") } else { t("Off") };
            item.supporting(format!("{} · {status}", vpn_kind_label(&vpn.kind)))
        }
    };
    let (vpn, vpns) = (vpn.clone(), vpns.clone());
    item.at(i, count, p, move |_, cx| switch_vpn(&vpns, &vpn, view, cx))
}
