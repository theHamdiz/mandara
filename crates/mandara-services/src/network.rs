//! NetworkManager actor (system bus): connectivity, Wi-Fi radio, the active
//! access point and nearby networks; connect / disconnect / toggle commands.
//! FreeBSD has no NetworkManager: [`freebsd`] reads `ifconfig` and
//! wpa_supplicant instead.
//!
//! Event-driven: NetworkManager's signals (state, radio, active connection,
//! access-point strength) trigger a debounced re-read;
//! a slow fallback poll covers anything a signal missed.

#[cfg(not(target_os = "freebsd"))]
use std::collections::HashMap;
#[cfg(not(target_os = "freebsd"))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_os = "freebsd"))]
use std::time::Duration;

#[cfg(not(target_os = "freebsd"))]
use anyhow::Result;
use serde::Serialize;
#[cfg(not(target_os = "freebsd"))]
use zbus::Connection;
#[cfg(not(target_os = "freebsd"))]
use zbus::proxy::MethodFlags;
#[cfg(not(target_os = "freebsd"))]
use zbus::zvariant::{OwnedObjectPath, Value};

use crate::actor::ServiceHandle;
#[cfg(not(target_os = "freebsd"))]
use crate::actor::{Envelope, Wake, drain_signals, next_wake, proxy, reply, signals_from};
use crate::runtime;

#[cfg(not(target_os = "freebsd"))]
const NM: &str = "org.freedesktop.NetworkManager";
#[cfg(not(target_os = "freebsd"))]
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
#[cfg(not(target_os = "freebsd"))]
const AP_IFACE: &str = "org.freedesktop.NetworkManager.AccessPoint";
#[cfg(not(target_os = "freebsd"))]
const PROPERTIES_IFACE: &str = "org.freedesktop.DBus.Properties";
/// `NMDeviceType` of a Wi-Fi device.
#[cfg(not(target_os = "freebsd"))]
const DEVICE_TYPE_WIFI: u32 = 2;
/// `NM80211ApFlags`: the AP requires privacy (WEP or better).
#[cfg(not(target_os = "freebsd"))]
const AP_FLAG_PRIVACY: u32 = 0x1;
/// `NM80211ApSecurityFlags`: the AP takes a WPA/WPA2 pre-shared key.
#[cfg(not(target_os = "freebsd"))]
const AP_SEC_KEY_MGMT_PSK: u32 = 0x100;
/// `NMState` bounds: CONNECTING (40) up to, not including, CONNECTED_LOCAL (50);
/// CONNECTED_GLOBAL is 70.
#[cfg(not(target_os = "freebsd"))]
const NM_STATE_CONNECTING: u32 = 40;
#[cfg(not(target_os = "freebsd"))]
const NM_STATE_CONNECTED_LOCAL: u32 = 50;
#[cfg(not(target_os = "freebsd"))]
const NM_STATE_CONNECTED_GLOBAL: u32 = 70;
/// `NMActiveConnectionState`: the connection is going away.
#[cfg(not(target_os = "freebsd"))]
const NM_ACTIVE_CONNECTION_DEACTIVATING: u32 = 3;
/// How long a connection being made is watched, and how often it is read:
/// an address can take NetworkManager 45 s.
#[cfg(not(target_os = "freebsd"))]
const OUTCOME_LIMIT: Duration = Duration::from_secs(50);
#[cfg(not(target_os = "freebsd"))]
const OUTCOME_POLL: Duration = Duration::from_millis(400);
/// `NM_DEVICE_STATE_REASON_USER_REQUESTED`: disconnected on purpose.
#[cfg(not(target_os = "freebsd"))]
const REASON_USER_REQUESTED: u32 = 39;
/// Signals coalesced into one re-read (a scan fires dozens at once).
#[cfg(not(target_os = "freebsd"))]
const DEBOUNCE: Duration = Duration::from_millis(400);
/// Re-read even without signals this often.
#[cfg(not(target_os = "freebsd"))]
const FALLBACK_POLL: Duration = Duration::from_secs(60);
/// State updates buffered for the UI.
const UPDATE_QUEUE: usize = 8;
/// Commands buffered from the UI and CLI.
const COMMAND_QUEUE: usize = 32;
/// Wi-Fi strength tiers: lower bound (percent) of tiers 1–4.
const STRENGTH_TIERS: [u8; 4] = [20, 40, 60, 80];

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct AccessPoint {
    pub ssid: String,
    /// Signal strength `0..=100`.
    pub strength: u8,
    pub secured: bool,
    pub active: bool,
    pub frequency_mhz: u32,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Connectivity {
    #[default]
    Disconnected,
    Connecting,
    Ethernet,
    Wifi,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NetworkState {
    pub available: bool,
    pub connectivity: Connectivity,
    pub wifi_enabled: bool,
    pub wifi_hardware: bool,
    /// Name of the primary connection (SSID or wired profile name).
    pub primary: String,
    /// Active Wi-Fi strength `0..=100` (0 when not on Wi-Fi).
    pub strength: u8,
    /// Nearby networks, strongest first, deduplicated by SSID.
    pub access_points: Vec<AccessPoint>,
    /// Active VPN connections (NetworkManager VPN plugins and WireGuard).
    pub vpns: Vec<String>,
    /// Mandara's hotspot is running.
    pub hotspot: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NetworkCommand {
    SetWifi(bool),
    Scan,
    Connect { ssid: String, password: Option<String> },
    Disconnect,
}

pub type NetworkService = ServiceHandle<NetworkState, NetworkCommand>;

#[cfg(any(test, target_os = "freebsd"))]
mod freebsd;

/// FreeBSD: `ifconfig` and wpa_supplicant ([`freebsd`]).
#[cfg(target_os = "freebsd")]
pub fn spawn_network_service() -> NetworkService {
    let (tx, updates) = async_channel::bounded(UPDATE_QUEUE);
    let (commands, rx) = async_channel::bounded(COMMAND_QUEUE);
    runtime::spawn("network", freebsd::run(tx, rx));
    ServiceHandle::new(updates, commands)
}

#[cfg(not(target_os = "freebsd"))]
pub fn spawn_network_service() -> NetworkService {
    let (tx, updates) = async_channel::bounded(UPDATE_QUEUE);
    let (commands, rx) = async_channel::bounded(COMMAND_QUEUE);
    runtime::spawn("network", async move {
        // A private connection: its signal stream must never stall other
        // actors' method replies on a shared one.
        let conn = match zbus::connection::Builder::system() {
            Ok(b) => runtime::connect(b).await,
            Err(e) => Err(e),
        };
        let conn = match conn {
            Ok(c) => c,
            Err(err) => {
                tracing::warn!("network: no system bus ({err})");
                let _ = tx.send(NetworkState::default()).await;
                return;
            }
        };
        if let Err(err) = run(&conn, &tx, &rx).await {
            tracing::warn!("network: {err:#}");
        }
    });
    ServiceHandle::new(updates, commands)
}

#[cfg(not(target_os = "freebsd"))]
async fn run(conn: &Connection, tx: &async_channel::Sender<NetworkState>, rx: &async_channel::Receiver<Envelope<NetworkCommand>>) -> Result<()> {
    let mut signals = signals_from(conn, NM).await?;
    let mut last: Option<NetworkState> = None;
    loop {
        drain_signals(&mut signals);
        let state = read_state(conn).await.unwrap_or_default();
        if last.as_ref() != Some(&state) {
            if tx.send(state.clone()).await.is_err() {
                return Ok(());
            }
            last = Some(state);
        }
        match next_wake(&mut signals, rx, DEBOUNCE, FALLBACK_POLL).await {
            Wake::Command(Envelope { command, reply: r }) => {
                let joining = match &command {
                    NetworkCommand::Connect { ssid, .. } if r.is_some() => Some(ssid.clone()),
                    _ => None,
                };
                if matches!(command, NetworkCommand::Connect { .. }) {
                    JOINS.fetch_add(1, Ordering::Relaxed);
                }
                let turn = JOINS.load(Ordering::Relaxed);
                let result = execute(conn, command).await.map_err(|e| format!("{e:#}"));
                match (joining, result) {
                    // NetworkManager only starts here: whoever asked hears how it ended.
                    (Some(ssid), Ok(active)) => {
                        let conn = conn.clone();
                        runtime::spawn("network-join", async move { reply(&r, outcome(&conn, &active, &ssid, turn).await) });
                    }
                    (_, result) => reply(&r, result),
                }
            }
            Wake::Refresh => {}
            Wake::Closed => return Ok(()),
        }
    }
}


/// `NM_ACTIVE_CONNECTION_STATE_ACTIVATED`: a VPN counts as connected only
/// then (not while activating — a VPN that then fails would announce
/// "connected" and "disconnected").
#[cfg(not(target_os = "freebsd"))]
const NM_ACTIVE_CONNECTION_ACTIVATED: u32 = 2;

/// Active-connection types that are VPNs.
#[cfg(not(target_os = "freebsd"))]
fn is_vpn_kind(kind: &str) -> bool {
    matches!(kind, "vpn" | "wireguard")
}

#[cfg(not(target_os = "freebsd"))]
fn ssid_from_bytes(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end_matches('\0').to_string()
}

#[cfg(not(target_os = "freebsd"))]
async fn devices(conn: &Connection) -> Result<Vec<(OwnedObjectPath, u32)>> {
    let nm = proxy(conn, NM, NM_PATH, NM).await?;
    let paths: Vec<OwnedObjectPath> = nm.call("GetDevices", &()).await?;
    let mut out = Vec::new();
    for path in paths {
        let dev = proxy(conn, NM, path.as_str(), "org.freedesktop.NetworkManager.Device").await?;
        let kind: u32 = dev.get_property("DeviceType").await.unwrap_or(0);
        out.push((path, kind));
    }
    Ok(out)
}

#[cfg(not(target_os = "freebsd"))]
async fn wifi_device(conn: &Connection) -> Result<Option<OwnedObjectPath>> {
    Ok(devices(conn).await?.into_iter().find(|(_, k)| *k == DEVICE_TYPE_WIFI).map(|(p, _)| p))
}

/// One access point, read with a single `GetAll` round trip, and whether it
/// takes a WPA pre-shared key.
#[cfg(not(target_os = "freebsd"))]
async fn read_ap(conn: &Connection, path: &str) -> Result<(AccessPoint, bool)> {
    let props = proxy(conn, NM, path, PROPERTIES_IFACE).await?;
    let all: HashMap<String, zbus::zvariant::OwnedValue> = props.call("GetAll", &(AP_IFACE,)).await?;
    let get_u32 = |key: &str| all.get(key).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
    let ssid: Vec<u8> = all.get("Ssid").and_then(|v| v.try_clone().ok()).and_then(|v| Vec::<u8>::try_from(v).ok()).unwrap_or_default();
    let ap = AccessPoint {
        ssid: ssid_from_bytes(&ssid),
        strength: all.get("Strength").and_then(|v| u8::try_from(v).ok()).unwrap_or(0),
        secured: get_u32("Flags") & AP_FLAG_PRIVACY != 0 || get_u32("WpaFlags") != 0 || get_u32("RsnFlags") != 0,
        active: false,
        frequency_mhz: get_u32("Frequency"),
    };
    Ok((ap, (get_u32("WpaFlags") | get_u32("RsnFlags")) & AP_SEC_KEY_MGMT_PSK != 0))
}

/// A visible access point of the network being joined.
#[cfg(not(target_os = "freebsd"))]
#[derive(Clone, Debug, PartialEq)]
struct Candidate<P> {
    path: P,
    strength: u8,
    secured: bool,
    /// Takes a WPA/WPA2 pre-shared key (`wpa-psk`).
    psk: bool,
}

/// Every visible access point broadcasting `ssid`.
#[cfg(not(target_os = "freebsd"))]
async fn candidates(conn: &Connection, dev: &OwnedObjectPath, ssid: &str) -> Vec<Candidate<OwnedObjectPath>> {
    let Ok(wifi) = proxy(conn, NM, dev.as_str(), "org.freedesktop.NetworkManager.Device.Wireless").await else { return Vec::new() };
    let paths: Vec<OwnedObjectPath> = wifi.call("GetAllAccessPoints", &()).await.unwrap_or_default();
    let mut found = Vec::new();
    for path in paths {
        if let Ok((ap, psk)) = read_ap(conn, path.as_str()).await
            && ap.ssid == ssid
        {
            found.push(Candidate { path, strength: ap.strength, secured: ap.secured, psk });
        }
    }
    found
}

/// The access point a new profile joins. With a password Mandara writes
/// `wpa-psk`, so only access points taking a pre-shared key qualify (none:
/// NetworkManager picks). Without one, secured access points win over open
/// ones sharing the name (an open twin of a secured network is how traffic
/// gets intercepted), then the strongest.
#[cfg(not(target_os = "freebsd"))]
fn pick_ap<P>(aps: Vec<Candidate<P>>, with_psk: bool) -> Option<Candidate<P>> {
    let any_secured = aps.iter().any(|a| a.secured);
    aps.into_iter().filter(|a| if with_psk { a.psk } else { a.secured == any_secured }).max_by_key(|a| a.strength)
}

/// A saved profile of the network being joined.
#[cfg(not(target_os = "freebsd"))]
#[derive(Clone, Debug, Default, PartialEq)]
struct Profile<P> {
    path: P,
    secured: bool,
    /// NetworkManager can use it on this device right now: made for it, and
    /// its network in range.
    usable: bool,
    priority: i32,
    /// Unix time it last connected.
    last_used: u64,
}

/// The saved profile to activate, of those for the network. A secured one always goes to NetworkManager, whatever the scan
/// shows: it joins only an access point with that security, so an open twin
/// can't downgrade it, and a hidden or unscanned real one still gets its
/// chance. An open one only when nothing for this name is saved as secured
/// nor in range as secured: a profile without security can't join a
/// secured network (NetworkManager fails it before asking for a password;
/// earlier versions saved such profiles), and never joins an open twin of a
/// secured network.
///
/// A network saved more than once: one NetworkManager can use here, then
/// the higher priority, then the one used last, as it chooses itself. An
/// old one (another Wi-Fi card, a former password) used to be taken when it
/// came first in the list (#644).
#[cfg(not(target_os = "freebsd"))]
fn saved_profile<P, A>(profiles: Vec<Profile<P>>, aps: &[Candidate<A>]) -> Option<P> {
    let open_ok = !aps.iter().any(|a| a.secured);
    profiles.into_iter().filter(|p| p.secured || open_ok).max_by_key(|p| (p.secured, p.usable, p.priority, p.last_used)).map(|p| p.path)
}

/// Counts the networks asked for through Mandara: a join that ends because
/// of a later one is no failure.
#[cfg(not(target_os = "freebsd"))]
static JOINS: AtomicU64 = AtomicU64::new(0);

/// How joining `ssid` ended, once NetworkManager knows or [`OUTCOME_LIMIT`]
/// has passed, however slowly it answers. `active`: the connection it
/// started; `turn`: what [`JOINS`] said then.
#[cfg(not(target_os = "freebsd"))]
async fn outcome(conn: &Connection, active: &str, ssid: &str, turn: u64) -> Result<String, String> {
    let ended = runtime::timeout(OUTCOME_LIMIT, ended(conn, active, ssid, turn)).await;
    ended.unwrap_or_else(|| Ok(format!("still connecting to {ssid}")))
}

#[cfg(not(target_os = "freebsd"))]
async fn ended(conn: &Connection, active: &str, ssid: &str, turn: u64) -> Result<String, String> {
    loop {
        let state = async { proxy(conn, NM, active, "org.freedesktop.NetworkManager.Connection.Active").await?.get_property::<u32>("State").await }.await;
        match state {
            Ok(NM_ACTIVE_CONNECTION_ACTIVATED) => return Ok(format!("connected to {ssid}")),
            Ok(state) if state < NM_ACTIVE_CONNECTION_DEACTIVATING => {}
            // Ended, or gone already.
            _ => {
                let (ours, reason) = why_ended(conn, active).await;
                if JOINS.load(Ordering::Relaxed) != turn || reason == REASON_USER_REQUESTED {
                    return Ok(format!("left {ssid}"));
                }
                // NetworkManager fell back to another saved network, or one
                // was chosen in another program. Nothing tells the two apart,
                // and the reason is the other network's by now: say what is
                // true of both.
                if !ours {
                    return Err(mandara_i18n::tf("{network} didn't connect. Another network is in use now.", &[("network", &ssid)]));
                }
                return Err(join_failure(reason));
            }
        }
        async_io::Timer::after(OUTCOME_POLL).await;
    }
}

/// Whether the Wi-Fi device has moved to no other connection than `active`,
/// and why it stopped (`NMDeviceStateReason`).
#[cfg(not(target_os = "freebsd"))]
async fn why_ended(conn: &Connection, active: &str) -> (bool, u32) {
    let Ok(Some(dev)) = wifi_device(conn).await else { return (true, 0) };
    let Ok(dev) = proxy(conn, NM, dev.as_str(), "org.freedesktop.NetworkManager.Device").await else { return (true, 0) };
    let now: OwnedObjectPath = dev.get_property("ActiveConnection").await.unwrap_or_default();
    let (_, reason): (u32, u32) = dev.get_property("StateReason").await.unwrap_or_default();
    (now.as_str() == "/" || now.as_str() == active, reason)
}

/// An `NMDeviceStateReason` in words.
#[cfg(not(target_os = "freebsd"))]
fn join_failure(reason: u32) -> String {
    use mandara_i18n::{t, tf};
    match reason {
        5 | 6 | 15..=17 => t("The network gave this computer no address.").into(),
        7 => t("The network needs a password, and none was given.").into(),
        8..=11 => t("The network turned this computer away. Its password may have changed.").into(),
        53 => t("The network is out of range.").into(),
        _ => tf("NetworkManager gave up (reason {reason}).", &[("reason", &reason)]),
    }
}

/// What a machine with no primary connection shows: connecting only while a
/// device really is connecting. "Connected locally / to the site" (a
/// container or VM bridge, Wi-Fi switched off) is not connecting (#24).
#[cfg(not(target_os = "freebsd"))]
fn without_primary(nm_state: u32) -> Connectivity {
    if (NM_STATE_CONNECTING..NM_STATE_CONNECTED_LOCAL).contains(&nm_state) { Connectivity::Connecting } else { Connectivity::Disconnected }
}

#[cfg(not(target_os = "freebsd"))]
async fn read_state(conn: &Connection) -> Result<NetworkState> {
    let nm = proxy(conn, NM, NM_PATH, NM).await?;
    let nm_state: u32 = nm.get_property("State").await?;
    let mut state = NetworkState {
        available: true,
        wifi_enabled: nm.get_property("WirelessEnabled").await.unwrap_or(false),
        wifi_hardware: nm.get_property("WirelessHardwareEnabled").await.unwrap_or(false),
        ..Default::default()
    };
    let primary: OwnedObjectPath = nm.get_property("PrimaryConnection").await?;
    if primary.as_str() != "/" {
        let active = proxy(conn, NM, primary.as_str(), "org.freedesktop.NetworkManager.Connection.Active").await?;
        state.primary = active.get_property("Id").await.unwrap_or_default();
        let kind: String = active.get_property("Type").await.unwrap_or_default();
        state.connectivity = match kind.as_str() {
            "802-11-wireless" => Connectivity::Wifi,
            "802-3-ethernet" => Connectivity::Ethernet,
            _ if nm_state >= NM_STATE_CONNECTED_GLOBAL => Connectivity::Ethernet,
            _ => Connectivity::Disconnected,
        };
    } else {
        state.connectivity = without_primary(nm_state);
    }

    let active: Vec<OwnedObjectPath> = nm.get_property("ActiveConnections").await.unwrap_or_default();
    for path in active {
        let Ok(a) = proxy(conn, NM, path.as_str(), "org.freedesktop.NetworkManager.Connection.Active").await else { continue };
        let kind: String = a.get_property("Type").await.unwrap_or_default();
        let id: String = a.get_property("Id").await.unwrap_or_default();
        if is_vpn_kind(&kind) {
            let active_state: u32 = a.get_property("State").await.unwrap_or_default();
            if active_state == NM_ACTIVE_CONNECTION_ACTIVATED {
                state.vpns.push(id);
            }
        } else if id == crate::nm_admin::HOTSPOT_ID {
            state.hotspot = true;
        }
    }
    state.vpns.sort();

    if let Some(dev) = wifi_device(conn).await? {
        let wifi = proxy(conn, NM, dev.as_str(), "org.freedesktop.NetworkManager.Device.Wireless").await?;
        let active_ap: OwnedObjectPath = wifi.get_property("ActiveAccessPoint").await.unwrap_or_else(|_| OwnedObjectPath::default());
        let aps: Vec<OwnedObjectPath> = wifi.call("GetAllAccessPoints", &()).await.unwrap_or_default();
        let mut by_ssid: HashMap<String, AccessPoint> = HashMap::new();
        for path in aps {
            let Ok((mut ap, _)) = read_ap(conn, path.as_str()).await else { continue };
            if ap.ssid.is_empty() {
                continue;
            }
            ap.active = path == active_ap;
            if ap.active {
                state.strength = ap.strength;
            }
            let entry = by_ssid.entry(ap.ssid.clone()).or_insert_with(|| ap.clone());
            if ap.active || (ap.strength > entry.strength && !entry.active) {
                *entry = ap;
            }
        }
        let mut list: Vec<AccessPoint> = by_ssid.into_values().collect();
        list.sort_by(|a, b| b.active.cmp(&a.active).then(b.strength.cmp(&a.strength)).then(a.ssid.cmp(&b.ssid)));
        state.access_points = list;
    }
    Ok(state)
}

/// What was done; for [`NetworkCommand::Connect`] the path of the connection
/// NetworkManager started.
#[cfg(not(target_os = "freebsd"))]
async fn execute(conn: &Connection, command: NetworkCommand) -> Result<String> {
    let nm = proxy(conn, NM, NM_PATH, NM).await?;
    match command {
        NetworkCommand::SetWifi(on) => {
            nm.set_property("WirelessEnabled", on).await?;
            Ok(format!("wifi {}", if on { "on" } else { "off" }))
        }
        NetworkCommand::Scan => {
            let dev = wifi_device(conn).await?.ok_or_else(|| anyhow::anyhow!(mandara_i18n::t("No Wi-Fi device")))?;
            let wifi = proxy(conn, NM, dev.as_str(), "org.freedesktop.NetworkManager.Device.Wireless").await?;
            let opts: HashMap<&str, Value<'_>> = HashMap::new();
            let _: () = wifi.call("RequestScan", &(opts,)).await?;
            Ok("scan requested".into())
        }
        NetworkCommand::Disconnect => {
            let dev = wifi_device(conn).await?.ok_or_else(|| anyhow::anyhow!(mandara_i18n::t("No Wi-Fi device")))?;
            let d = proxy(conn, NM, dev.as_str(), "org.freedesktop.NetworkManager.Device").await?;
            let _: () = d.call("Disconnect", &()).await?;
            Ok("disconnected".into())
        }
        NetworkCommand::Connect { ssid, password } => {
            let dev = wifi_device(conn).await?.ok_or_else(|| anyhow::anyhow!(mandara_i18n::t("No Wi-Fi device")))?;
            let aps = candidates(conn, &dev, &ssid).await;
            // Reuse a saved profile for this SSID if one fits the network.
            let settings = proxy(conn, NM, "/org/freedesktop/NetworkManager/Settings", "org.freedesktop.NetworkManager.Settings").await?;
            let saved: Vec<OwnedObjectPath> = settings.call("ListConnections", &()).await?;
            let device = proxy(conn, NM, dev.as_str(), "org.freedesktop.NetworkManager.Device").await?;
            let usable: Vec<OwnedObjectPath> = device.get_property("AvailableConnections").await.unwrap_or_default();
            let mut profiles = Vec::new();
            for path in saved {
                // A profile restricted to another account (or gone since the
                // listing) can't be read: it isn't this user's, so skip it.
                let Ok(c) = proxy(conn, NM, path.as_str(), "org.freedesktop.NetworkManager.Settings.Connection").await else { continue };
                let Ok(cfg) = c.call::<_, _, HashMap<String, HashMap<String, zbus::zvariant::OwnedValue>>>("GetSettings", &()).await else { continue };
                let value = |setting: &str, key: &str| cfg.get(setting).and_then(|s| s.get(key)).and_then(|v| v.try_clone().ok());
                let matches = value("802-11-wireless", "ssid").and_then(|v| Vec::<u8>::try_from(v).ok()).is_some_and(|bytes| ssid_from_bytes(&bytes) == ssid);
                // A hotspot of this computer's own is not a network to join.
                let own = value("802-11-wireless", "mode").and_then(|v| String::try_from(v).ok()).is_some_and(|mode| mode == "ap");
                if matches && !own {
                    profiles.push(Profile {
                        usable: usable.contains(&path),
                        secured: cfg.contains_key("802-11-wireless-security"),
                        priority: value("connection", "autoconnect-priority").and_then(|v| i32::try_from(v).ok()).unwrap_or(0),
                        last_used: value("connection", "timestamp").and_then(|v| u64::try_from(v).ok()).unwrap_or(0),
                        path,
                    });
                }
            }
            if password.is_none()
                && let Some(path) = saved_profile(profiles, &aps)
            {
                let root = OwnedObjectPath::try_from("/")?;
                let active: Option<OwnedObjectPath> = nm.call_with_flags("ActivateConnection", MethodFlags::AllowInteractiveAuth.into(), &(path, dev.clone(), root)).await?;
                return Ok(active.unwrap_or_default().to_string());
            }
            // New connection: NetworkManager fills in the rest (the security
            // type, then asks a secret agent for the password) from the access
            // point. Without one it can only guess a hidden open network.
            let mut wireless: HashMap<&str, Value<'_>> = HashMap::new();
            wireless.insert("ssid", Value::from(ssid.as_bytes().to_vec()));
            let mut conn_settings: HashMap<&str, HashMap<&str, Value<'_>>> = HashMap::new();
            conn_settings.insert("802-11-wireless", wireless);
            if let Some(psk) = &password {
                let mut sec: HashMap<&str, Value<'_>> = HashMap::new();
                sec.insert("key-mgmt", Value::from("wpa-psk"));
                sec.insert("psk", Value::from(psk.as_str()));
                conn_settings.insert("802-11-wireless-security", sec);
            }
            let specific = match pick_ap(aps, password.is_some()) {
                Some(ap) => ap.path,
                None => OwnedObjectPath::try_from("/")?,
            };
            let added: Option<(OwnedObjectPath, OwnedObjectPath)> = nm.call_with_flags("AddAndActivateConnection", MethodFlags::AllowInteractiveAuth.into(), &(conn_settings, dev, specific)).await?;
            Ok(added.map(|(_, active)| active.to_string()).unwrap_or_default())
        }
    }
}

/// Icon tier for a strength value (`0..=4`).
pub fn strength_tier(strength: u8) -> u8 {
    STRENGTH_TIERS.iter().filter(|lower| strength >= **lower).count() as u8
}

#[cfg(all(test, not(target_os = "freebsd")))]
mod bus_tests;

#[cfg(all(test, not(target_os = "freebsd")))]
mod tests {
    use super::*;

    #[test]
    fn ssid_bytes_and_tiers() {
        assert_eq!(ssid_from_bytes(b"Corniche-Main\0\0"), "Corniche-Main");
        assert_eq!(strength_tier(5), 0);
        assert_eq!(strength_tier(65), 3);
        assert_eq!(strength_tier(100), 4);
    }

    fn ap(path: &'static str, strength: u8, secured: bool, psk: bool) -> Candidate<&'static str> {
        Candidate { path, strength, secured, psk }
    }

    fn saved(path: &'static str, secured: bool) -> Profile<&'static str> {
        Profile { path, secured, ..Default::default() }
    }

    /// A saved open profile (what joining a secured network without its
    /// access point left behind) is not reused for a secured network, and
    /// never wins over a profile saved as secured.
    #[test]
    fn saved_profiles_never_downgrade_a_secured_network() {
        let wpa = [ap("a", 60, true, true)];
        let open = [ap("b", 90, false, false)];
        let both = [wpa[0].clone(), open[0].clone()];
        let none: [Candidate<&str>; 0] = [];
        // Open twin in range, secured and open profiles saved, either order.
        assert_eq!(saved_profile(vec![saved("open", false), saved("wpa", true)], &open), Some("wpa"));
        assert_eq!(saved_profile(vec![saved("wpa", true), saved("open", false)], &open), Some("wpa"));
        // A secured profile goes to NetworkManager whatever the scan shows.
        for aps in [&wpa[..], &open, &both, &none] {
            assert_eq!(saved_profile(vec![saved("wpa", true)], aps), Some("wpa"));
        }
        assert_eq!(saved_profile(vec![saved("open", false)], &wpa), None, "open profile, WPA network");
        assert_eq!(saved_profile(vec![saved("open", false)], &both), None, "open profile, secured one in range");
        assert_eq!(saved_profile(vec![saved("open", false)], &open), Some("open"));
        assert_eq!(saved_profile(vec![saved("open", false)], &none), Some("open"), "network out of sight");
        assert_eq!(saved_profile(Vec::<Profile<&str>>::new(), &wpa), None);
    }

    /// A network saved twice: never the one this card can't use, nor the
    /// order the list happens to have.
    #[test]
    fn of_two_saved_profiles_the_usable_one_is_joined() {
        let aps = [ap("a", 60, true, true)];
        let other_card = Profile { priority: 50, last_used: 900, ..saved("other-card", true) };
        let old = Profile { usable: true, last_used: 100, ..saved("old", true) };
        let now = Profile { usable: true, last_used: 200, ..saved("now", true) };
        let first = Profile { priority: 1, ..old.clone() };
        for (profiles, pick) in [([&other_card, &old, &now], "now"), ([&now, &old, &other_card], "now"), ([&now, &first, &other_card], "old")] {
            assert_eq!(saved_profile(profiles.into_iter().cloned().collect(), &aps), Some(pick));
        }
        // None usable (hidden, or not seen yet): NetworkManager still tries.
        assert_eq!(saved_profile(vec![other_card], &aps), Some("other-card"));
    }

    #[test]
    fn new_networks_join_a_compatible_access_point() {
        // An open twin, even stronger, never wins over a secured network.
        let twin = vec![ap("wpa", 60, true, true), ap("open", 90, false, false), ap("wpa2", 70, true, true)];
        assert_eq!(pick_ap(twin, false).map(|a| a.path), Some("wpa2"));
        // A typed password is a WPA pre-shared key: an SAE-only access
        // point can't take it, however strong.
        let mixed = vec![ap("psk", 50, true, true), ap("sae", 90, true, false)];
        assert_eq!(pick_ap(mixed, true).map(|a| a.path), Some("psk"));
        assert_eq!(pick_ap(vec![ap("sae", 90, true, false)], true), None, "none fits: NetworkManager decides");
        assert_eq!(pick_ap(vec![ap("o1", 30, false, false), ap("o2", 80, false, false)], false).map(|a| a.path), Some("o2"));
        assert_eq!(pick_ap(Vec::<Candidate<&str>>::new(), false), None);
    }

    #[test]
    fn only_a_connecting_device_reads_as_connecting() {
        assert_eq!(without_primary(NM_STATE_CONNECTING), Connectivity::Connecting);
        // Wi-Fi off with a container bridge up: connected locally / to the site.
        assert_eq!(without_primary(NM_STATE_CONNECTED_LOCAL), Connectivity::Disconnected);
        assert_eq!(without_primary(60), Connectivity::Disconnected);
        assert_eq!(without_primary(20), Connectivity::Disconnected, "disconnected");
        assert_eq!(without_primary(30), Connectivity::Disconnected, "disconnecting");
    }
}
