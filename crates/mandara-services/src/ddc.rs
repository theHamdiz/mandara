//! External-monitor brightness: through Plasma where it offers it
//! ([`crate::plasma_brightness`]), else over DDC/CI, in pure Rust: the VESA
//! MCCS "get / set VCP feature" messages over Linux `i2c-dev`
//! (`/dev/i2c-N`, `I2C_SLAVE` ioctl through rustix).
//!
//! Access needs the `i2c-dev` kernel module and read/write permission on
//! the bus nodes — on most distributions membership of the `i2c` group
//! (`sudo usermod -aG i2c $USER`, then log in again). Every call blocks for
//! tens of milliseconds (the monitor's mandated reply delays): run them off
//! the UI thread.

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::os::fd::AsFd as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Serialize;

use crate::plasma_brightness::{self as plasma, Connector, Screen};

/// `I2C_SLAVE` ioctl request (linux/i2c-dev.h).
const I2C_SLAVE: rustix::ioctl::Opcode = 0x0703;
/// DDC/CI device address on the bus (7-bit).
const DDC_ADDRESS: usize = 0x37;
/// Destination address byte (0x37 << 1) mixed into request checksums.
const DEST_WRITE: u8 = 0x6E;
/// Source address of host messages.
const HOST_SOURCE: u8 = 0x51;
/// Virtual host address mixed into reply checksums.
const REPLY_CHECKSUM_SEED: u8 = 0x50;
/// Length byte flag.
const LENGTH_FLAG: u8 = 0x80;
/// Opcodes.
const GET_VCP: u8 = 0x01;
const GET_VCP_REPLY: u8 = 0x02;
const SET_VCP: u8 = 0x03;
/// VCP feature: luminance (brightness).
pub const VCP_BRIGHTNESS: u8 = 0x10;
/// A get-VCP reply is 11 bytes (address, length, 8 payload, checksum).
const GET_REPLY_LEN: usize = 11;
/// Payload length of a get-VCP reply.
const GET_REPLY_PAYLOAD: u8 = 8;
/// MCCS timing: wait after a get request before reading, and after a set.
const REPLY_DELAY: Duration = Duration::from_millis(45);
const SET_DELAY: Duration = Duration::from_millis(55);
/// Attempts per request (monitors drop messages under load).
const RETRIES: usize = 3;
/// Pause between retries.
const RETRY_DELAY: Duration = Duration::from_millis(30);
/// Percent per whole.
const PERCENT: f64 = 100.0;

const DRM_ROOT: &str = "/sys/class/drm";
/// The monitor's EDID on the same bus as DDC/CI (7-bit), and the size of its
/// base block, which holds the maker, model and serial number.
const EDID_ADDRESS: usize = 0x50;
const EDID_BLOCK: usize = 128;

/// Where an EDID base block keeps its four descriptors, their size, and the
/// start of the one that names the model.
const EDID_DESCRIPTORS: [usize; 4] = [54, 72, 90, 108];
const EDID_DESCRIPTOR_LEN: usize = 18;
const EDID_MODEL_TAG: [u8; 5] = [0, 0, 0, 0xFC, 0];

/// One external monitor whose brightness can be changed.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DdcMonitor {
    /// Wayland / DRM connector name, e.g. `HDMI-A-2`.
    pub connector: String,
    /// The connector with its graphics card, e.g. `card1-HDMI-A-2`: two cards
    /// can both have a `DP-1`.
    #[serde(skip)]
    pub place: String,
    /// `/dev/i2c-N`; `None` for one Plasma changes.
    pub bus: Option<u32>,
    pub brightness: u16,
    pub max: u16,
}

impl DdcMonitor {
    pub fn percent(&self) -> u32 {
        if self.max == 0 { 0 } else { ((self.brightness as f64 / self.max as f64) * PERCENT).round() as u32 }
    }
}

/// Why DDC/CI isn't usable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Access {
    Ready,
    /// No `/dev/i2c-*` nodes: the `i2c-dev` module isn't loaded.
    NoModule,
    /// Nodes exist but aren't readable and writable by this user.
    NoPermission { group: Option<String> },
}

/// Whether monitors can be reached: through the i2c buses, or Plasma.
/// Blocks for a moment where only Plasma can.
pub fn access() -> Access {
    match i2c_access() {
        Access::Ready => Access::Ready,
        _ if !plasma::screens().is_empty() => Access::Ready,
        closed => closed,
    }
}

/// Whether this user can talk to the i2c buses.
fn i2c_access() -> Access {
    let nodes: Vec<PathBuf> = std::fs::read_dir("/dev").map(|d| d.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("i2c-"))).collect()).unwrap_or_default();
    let Some(first) = nodes.first() else { return Access::NoModule };
    let ok = nodes.iter().any(|p| rustix::fs::access(p, rustix::fs::Access::READ_OK | rustix::fs::Access::WRITE_OK).is_ok());
    if ok { Access::Ready } else { Access::NoPermission { group: group_of(first) } }
}

/// The group owning a device node (from `/etc/group`).
fn group_of(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt as _;
    let gid = std::fs::metadata(path).ok()?.gid();
    let groups = std::fs::read_to_string("/etc/group").ok()?;
    groups.lines().find_map(|l| {
        let mut f = l.split(':');
        let name = f.next()?;
        let _ = f.next();
        (f.next()?.parse::<u32>().ok()? == gid).then(|| name.to_string())
    })
}

fn checksum(seed: u8, bytes: &[u8]) -> u8 {
    bytes.iter().fold(seed, |acc, b| acc ^ b)
}

/// Builds a host → monitor message.
fn message(payload: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(payload.len() + 3);
    m.push(HOST_SOURCE);
    m.push(LENGTH_FLAG | payload.len() as u8);
    m.extend_from_slice(payload);
    m.push(checksum(DEST_WRITE, &m));
    m
}

/// Parses a get-VCP reply: `(current, max)`.
fn parse_get_reply(r: &[u8], vcp: u8) -> Result<(u16, u16), String> {
    if r.len() < GET_REPLY_LEN || r[1] & !LENGTH_FLAG != GET_REPLY_PAYLOAD || r[2] != GET_VCP_REPLY || r[4] != vcp {
        return Err(format!("unexpected DDC/CI reply {r:02x?}"));
    }
    if checksum(REPLY_CHECKSUM_SEED, &r[..GET_REPLY_LEN - 1]) != r[GET_REPLY_LEN - 1] {
        return Err("DDC/CI reply checksum mismatch".into());
    }
    if r[3] != 0 {
        return Err(format!("monitor doesn't support VCP {vcp:#04x}"));
    }
    Ok((u16::from_be_bytes([r[8], r[9]]), u16::from_be_bytes([r[6], r[7]])))
}

fn open(bus: u32, address: usize) -> std::io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new().read(true).write(true).open(format!("/dev/i2c-{bus}"))?;
    // SAFETY: I2C_SLAVE takes the 7-bit address by value.
    unsafe { rustix::ioctl::ioctl(file.as_fd(), rustix::ioctl::IntegerSetter::<I2C_SLAVE>::new_usize(address))? };
    Ok(file)
}

fn retry<T>(mut f: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut last = String::new();
    for attempt in 0..RETRIES {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
        if attempt + 1 < RETRIES {
            std::thread::sleep(RETRY_DELAY);
        }
    }
    Err(last)
}

/// Reads a VCP feature: `(current, max)`.
pub fn get_vcp(bus: u32, vcp: u8) -> Result<(u16, u16), String> {
    retry(|| {
        let mut f = open(bus, DDC_ADDRESS).map_err(|e| e.to_string())?;
        f.write_all(&message(&[GET_VCP, vcp])).map_err(|e| e.to_string())?;
        std::thread::sleep(REPLY_DELAY);
        let mut r = [0u8; GET_REPLY_LEN];
        f.read_exact(&mut r).map_err(|e| e.to_string())?;
        parse_get_reply(&r, vcp)
    })
}

/// Writes a VCP feature.
pub fn set_vcp(bus: u32, vcp: u8, value: u16) -> Result<(), String> {
    let [hi, lo] = value.to_be_bytes();
    retry(|| {
        let mut f = open(bus, DDC_ADDRESS).map_err(|e| e.to_string())?;
        f.write_all(&message(&[SET_VCP, vcp, hi, lo])).map_err(|e| e.to_string())?;
        std::thread::sleep(SET_DELAY);
        Ok(())
    })
}

/// i2c buses a connector's DDC may live on: its `ddc` link first, then the
/// DisplayPort AUX buses listed under it.
fn candidate_buses(connector_dir: &Path) -> Vec<u32> {
    let bus_of = |p: &Path| p.file_name()?.to_str()?.strip_prefix("i2c-")?.parse::<u32>().ok();
    let mut out = Vec::new();
    if let Ok(target) = std::fs::read_link(connector_dir.join("ddc"))
        && let Some(b) = bus_of(&target)
    {
        out.push(b);
    }
    for e in std::fs::read_dir(connector_dir).into_iter().flatten().flatten() {
        if let Some(b) = bus_of(&e.path())
            && !out.contains(&b)
        {
            out.push(b);
        }
    }
    out
}

/// The buses of the graphics card a connector is on, for a driver that ties
/// none to the connector itself (NVIDIA's lists them beside `drm/`, under
/// the card's PCI device). Any of them may be another monitor's.
fn card_buses(connector_dir: &Path) -> Vec<u32> {
    let Ok(device) = std::fs::canonicalize(connector_dir.join("device/device")) else { return Vec::new() };
    let mut out: Vec<u32> = std::fs::read_dir(device)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let bus = e.file_name().to_str()?.strip_prefix("i2c-")?.parse().ok()?;
            // The card's own power management (amdgpu's "SMU" buses) is no
            // monitor, and nothing to talk to.
            let name = std::fs::read_to_string(e.path().join("name")).unwrap_or_default();
            (!name.contains("SMU")).then_some(bus)
        })
        .collect();
    out.sort_unstable();
    out
}

/// The base block of the EDID a monitor gives on `bus`.
fn read_edid(bus: u32) -> Option<[u8; EDID_BLOCK]> {
    let mut f = open(bus, EDID_ADDRESS).ok()?;
    // From its first byte.
    f.write_all(&[0]).ok()?;
    let mut edid = [0u8; EDID_BLOCK];
    f.read_exact(&mut edid).ok()?;
    Some(edid)
}

/// The EDID base block the driver reports for a connector; `None` with no
/// monitor on it.
fn connector_edid(dir: &Path) -> Option<[u8; EDID_BLOCK]> {
    std::fs::read(dir.join("edid")).ok()?.get(..EDID_BLOCK)?.try_into().ok()
}

/// Whether another connector of the same card has an identical monitor (one
/// model, no serial numbers): a bus can't tell the two apart.
fn has_twin(dir: &Path, edid: &[u8; EDID_BLOCK]) -> bool {
    let Ok(own) = std::fs::canonicalize(dir) else { return true };
    let Some(card) = own.parent() else { return true };
    std::fs::read_dir(card).into_iter().flatten().flatten().map(|e| e.path()).any(|other| other != own && connector_edid(&other).as_ref() == Some(edid))
}

/// How long a monitor no bus answered for is left alone, so a brightness key
/// doesn't search every bus each time; a read that failed once gets another
/// chance after it.
const UNMATCHED_FOR: Duration = Duration::from_secs(60);

/// The bus of a monitor whose driver ties none to its connector. The one
/// found last is asked again who is on it, every time: bus numbers can
/// change hands, and a write must never reach another monitor.
fn card_bus(dir: &Path) -> Option<u32> {
    type Found = ([u8; EDID_BLOCK], Option<u32>, Instant);
    static FOUND: Mutex<Vec<(PathBuf, Found)>> = Mutex::new(Vec::new());
    let edid = connector_edid(dir)?;
    if has_twin(dir, &edid) {
        return None;
    }
    let own = std::fs::canonicalize(dir).ok()?;
    let buses = card_buses(dir);
    let known = FOUND.lock().iter().find(|(place, (known, ..))| *place == own && *known == edid).map(|(_, (_, bus, at))| (*bus, at.elapsed()));
    match known {
        Some((Some(bus), _)) if buses.contains(&bus) && read_edid(bus) == Some(edid) => return Some(bus),
        Some((None, age)) if age < UNMATCHED_FOR => return None,
        _ => {}
    }
    let bus = matching_bus(&edid, &buses, read_edid);
    let mut found = FOUND.lock();
    found.retain(|(place, _)| *place != own);
    found.push((own, (edid, bus, Instant::now())));
    bus
}

/// The one bus whose monitor is the connector's: the EDID the driver reports
/// for the connector is the one read on that bus. `None` when none matches,
/// or several do (two monitors of one model without serial numbers): the
/// brightness of another monitor must never change.
fn matching_bus<const N: usize>(edid: &[u8; N], buses: &[u32], read: impl Fn(u32) -> Option<[u8; N]>) -> Option<u32> {
    let mut matches = buses.iter().copied().filter(|&bus| read(bus).as_ref() == Some(edid));
    let bus = matches.next()?;
    matches.next().is_none().then_some(bus)
}

/// Whether `connector` (`eDP-1`) is a laptop's own screen.
/// Whether a connector is a laptop's own screen (it uses the backlight).
pub fn is_panel(connector: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| connector.starts_with(p))
}

/// Connected external connectors (`HDMI-A-2`), each with its place under
/// [`DRM_ROOT`] (`card1-HDMI-A-2`); laptop panels (eDP / LVDS / DSI) use the
/// backlight instead.
fn external_connectors() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(DRM_ROOT).into_iter().flatten().flatten() {
        let file = e.file_name().to_string_lossy().to_string();
        let Some((card, connector)) = file.split_once('-') else { continue };
        if !card.starts_with("card") || is_panel(connector) || connector.starts_with("Writeback") {
            continue;
        }
        if std::fs::read_to_string(e.path().join("status")).is_ok_and(|s| s.trim() == "connected") {
            out.push((connector.to_string(), file));
        }
    }
    out.sort();
    out
}

/// Connector (with its card) → bus that answered, so later calls skip probing.
fn bus_cache() -> &'static Mutex<HashMap<String, u32>> {
    static CACHE: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The DDC/CI bus of a connector (probing its candidates once).
fn bus_for(place: &str) -> Option<(u32, u16, u16)> {
    let dir = &Path::new(DRM_ROOT).join(place);
    let mut buses = candidate_buses(dir);
    if buses.is_empty() {
        buses.extend(card_bus(dir));
    }
    let known = bus_cache().lock().get(place).copied().filter(|bus| buses.contains(bus));
    if let Some(bus) = known
        && let Ok((cur, max)) = get_vcp(bus, VCP_BRIGHTNESS)
    {
        return Some((bus, cur, max));
    }
    for bus in buses {
        if let Ok((cur, max)) = get_vcp(bus, VCP_BRIGHTNESS) {
            bus_cache().lock().insert(place.to_string(), bus);
            return Some((bus, cur, max));
        }
    }
    None
}

/// How a monitor's brightness is changed, with its level and range.
enum Reach {
    Plasma(Screen),
    Ddc { bus: u32, brightness: u16, max: u16 },
}

impl Reach {
    /// Blocks for ≈ 50–150 ms when the monitor itself is asked.
    fn new(place: &str, screen: Option<Screen>) -> Option<Reach> {
        match screen {
            Some(screen) => Some(Reach::Plasma(screen)),
            None => bus_for(place).map(|(bus, brightness, max)| Reach::Ddc { bus, brightness, max }),
        }
    }

    fn monitor(self, connector: String, place: String) -> DdcMonitor {
        let (bus, brightness, max) = match self {
            Reach::Plasma(screen) => (None, screen.brightness, screen.max),
            Reach::Ddc { bus, brightness, max } => (Some(bus), brightness, max),
        };
        DdcMonitor { connector, place, bus, brightness, max }
    }

    fn set(&self, percent: f64, min_percent: u32) -> Result<u32, String> {
        let p = floored_percent(percent, min_percent);
        let raw = |max: u16| ((p / PERCENT) * max as f64).round() as u16;
        match self {
            Reach::Plasma(screen) => plasma::set(screen, raw(screen.max))?,
            Reach::Ddc { bus, max, .. } => set_vcp(*bus, VCP_BRIGHTNESS, raw(*max))?,
        }
        Ok(p.round() as u32)
    }
}

/// Each of `connectors` (all the external ones) with the screen Plasma
/// offers for it.
fn with_screens(connectors: Vec<(String, String)>) -> Vec<(String, String, Option<Screen>)> {
    paired(connectors, plasma::screens())
}

fn paired(connectors: Vec<(String, String)>, screens: Vec<Screen>) -> Vec<(String, String, Option<Screen>)> {
    if screens.is_empty() {
        return connectors.into_iter().map(|(connector, place)| (connector, place, None)).collect();
    }
    let known: Vec<Connector> = connectors.iter().map(|(name, place)| Connector { name, model: connector_edid(&Path::new(DRM_ROOT).join(place)).and_then(|edid| edid_model(&edid)) }).collect();
    let screens = plasma::pair(&known, screens);
    connectors.into_iter().zip(screens).map(|((connector, place), screen)| (connector, place, screen)).collect()
}

/// The external monitor somebody changed in Plasma and its level (`0..=1`)
/// now, with its connector where that is known. `None` for the laptop's own
/// screen, and for one unplugged since. Blocks like a question to Plasma.
pub fn changed_in_plasma(change: &plasma::Change) -> Option<(Option<String>, f32)> {
    let screens = plasma::screens();
    let level = screens.iter().find(|screen| change.is(screen)).map(|screen| f32::from(screen.brightness) / f32::from(screen.max))?;
    let connector = paired(external_connectors(), screens).into_iter().find(|(_, _, screen)| screen.as_ref().is_some_and(|screen| change.is(screen)));
    Some((connector.map(|(connector, ..)| connector), level))
}

/// The model name in an EDID base block.
fn edid_model(edid: &[u8; EDID_BLOCK]) -> Option<String> {
    let text = EDID_DESCRIPTORS.iter().find_map(|&at| edid[at..at + EDID_DESCRIPTOR_LEN].strip_prefix(&EDID_MODEL_TAG))?;
    let text = text.split(|&b| b == b'\n').next()?;
    Some(String::from_utf8_lossy(text).trim().to_string()).filter(|model| !model.is_empty())
}

/// Every connected external monitor whose brightness can be changed, with
/// its level. Blocks (≈ 50–150 ms per monitor over DDC/CI).
pub fn monitors() -> Vec<DdcMonitor> {
    with_screens(external_connectors()).into_iter().filter_map(|(connector, place, screen)| Some(Reach::new(&place, screen)?.monitor(connector, place))).collect()
}

/// The connected external monitor named `connector`, if it can be reached
/// and no other graphics card has one of that name. Blocks like
/// [`monitors`], for that monitor only.
pub fn monitor(connector: &str) -> Option<DdcMonitor> {
    let connectors = external_connectors();
    let (_, place) = only_named(connectors.clone(), connector)?;
    let (connector, place, screen) = with_screens(connectors).into_iter().find(|(_, p, _)| *p == place)?;
    Some(Reach::new(&place, screen)?.monitor(connector, place))
}

/// The connector of that name, unless a second card has one too: which of
/// them is meant isn't known, even if only one answers.
fn only_named(connectors: Vec<(String, String)>, name: &str) -> Option<(String, String)> {
    let mut named = connectors.into_iter().filter(|(connector, _)| connector == name);
    let one = named.next()?;
    named.next().is_none().then_some(one)
}

/// `percent` within `min_percent..=100`. Never panics: a floor above 100
/// (a hand-edited config) is capped, and a non-finite request sits on the
/// floor instead of becoming 0 % (a black screen).
pub fn floored_percent(percent: f64, min_percent: u32) -> f64 {
    let floor = (min_percent as f64).min(PERCENT);
    if percent.is_finite() { percent.clamp(floor, PERCENT) } else { floor }
}

/// Sets a monitor's brightness in percent (floored at `min_percent`).
/// Returns the percentage set.
pub fn set_percent(connector: &str, percent: f64, min_percent: u32) -> Result<u32, String> {
    let connectors = external_connectors();
    if !connectors.iter().any(|(c, _)| c == connector) {
        return Err(mandara_i18n::tf("No connected external monitor named {name}", &[("name", &connector)]));
    }
    let named = with_screens(connectors).into_iter().filter(|(c, ..)| c == connector);
    match the_one(named.map(|(_, place, screen)| Reach::new(&place, screen))) {
        Ok(Some(reach)) => reach.set(percent, min_percent),
        Ok(None) => Err(no_answer(connector)),
        Err(Ambiguous) => Err(mandara_i18n::tf("Two graphics cards have a monitor named {name}; set each one in Studio → Displays", &[("name", &connector)])),
    }
}

/// Like [`set_percent`], for exactly the monitor [`monitors`] found.
pub fn set_monitor(monitor: &DdcMonitor, percent: f64, min_percent: u32) -> Result<u32, String> {
    let screen = with_screens(external_connectors()).into_iter().find(|(_, place, _)| *place == monitor.place).and_then(|(.., screen)| screen);
    Reach::new(&monitor.place, screen).ok_or_else(|| no_answer(&monitor.connector))?.set(percent, min_percent)
}

/// Several monitors answered to one name.
#[derive(Debug, PartialEq)]
struct Ambiguous;

/// The only monitor that answered, if one did.
fn the_one<T>(answers: impl IntoIterator<Item = Option<T>>) -> Result<Option<T>, Ambiguous> {
    let mut answers = answers.into_iter().flatten();
    let first = answers.next();
    if answers.next().is_some() { Err(Ambiguous) } else { Ok(first) }
}

fn no_answer(connector: &str) -> String {
    mandara_i18n::tf("{name} doesn't answer DDC/CI (enable it in the monitor's menu)", &[("name", &connector)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_on_two_cards_names_no_monitor() {
        let place = |card: &str, name: &str| (name.to_string(), format!("{card}-{name}"));
        let cards = vec![place("card0", "DP-1"), place("card1", "DP-1"), place("card1", "DP-2")];
        assert_eq!(only_named(cards.clone(), "DP-2"), Some(place("card1", "DP-2")));
        assert_eq!(only_named(cards.clone(), "DP-1"), None);
        assert_eq!(only_named(cards, "DP-3"), None);
    }

    #[test]
    fn a_monitor_s_model_is_in_its_edid() {
        let mut edid = [0u8; EDID_BLOCK];
        assert_eq!(edid_model(&edid), None);
        edid[72..90].copy_from_slice(b"\0\0\0\xfc\0LG HDR 4K\n   ");
        assert_eq!(edid_model(&edid).as_deref(), Some("LG HDR 4K"));
        // A name that fills its descriptor has no line end.
        edid[72..90].copy_from_slice(b"\0\0\0\xfc\0ThirteenChars");
        assert_eq!(edid_model(&edid).as_deref(), Some("ThirteenChars"));
    }

    #[test]
    fn brightness_floor_never_panics() {
        assert_eq!(floored_percent(40.0, 10), 40.0);
        assert_eq!(floored_percent(2.0, 10), 10.0);
        assert_eq!(floored_percent(120.0, 10), PERCENT);
        assert_eq!(floored_percent(50.0, 150), PERCENT, "a floor above 100 % is capped, not a panic");
        assert_eq!(floored_percent(f64::NAN, 5), 5.0);
    }

    /// theHamdiz/mandara#473: the NVIDIA driver's connectors have no `ddc`
    /// link and no buses of their own.
    #[test]
    fn a_connector_without_buses_finds_them_on_its_card() {
        let sys = tempfile::tempdir().unwrap();
        let pci = sys.path().join("devices/0000:01:00.0");
        let connector = pci.join("drm/card1/card1-DP-1");
        std::fs::create_dir_all(&connector).unwrap();
        for name in ["i2c-10", "i2c-5", "i2c-x", "hwmon"] {
            std::fs::create_dir(pci.join(name)).unwrap();
        }
        std::fs::create_dir(pci.join("i2c-3")).unwrap();
        std::fs::write(pci.join("i2c-3/name"), "AMDGPU SMU 0\n").unwrap();
        std::fs::write(pci.join("i2c-5/name"), "NVIDIA i2c adapter 5 at 1:00.0\n").unwrap();
        std::os::unix::fs::symlink("../../card1", connector.join("device")).unwrap();
        std::os::unix::fs::symlink("../../../0000:01:00.0", pci.join("drm/card1/device")).unwrap();
        // As sysfs has it: reached through a link in /sys/class/drm.
        let class = sys.path().join("card1-DP-1");
        std::os::unix::fs::symlink(&connector, &class).unwrap();
        assert!(candidate_buses(&class).is_empty());
        assert_eq!(card_buses(&class), [5, 10]);
        assert!(card_buses(&sys.path().join("card9-DP-1")).is_empty());
    }

    #[test]
    fn a_bus_of_the_card_is_used_only_for_the_monitor_on_it() {
        let on_bus = |bus| match bus {
            4 => Some([1, 2, 3]),
            5 => Some([7, 8, 9]),
            6 | 7 => Some([4, 4, 4]),
            _ => None,
        };
        let buses = [3, 4, 5, 6, 7];
        assert_eq!(matching_bus(&[7, 8, 9], &buses, on_bus), Some(5));
        assert_eq!(matching_bus(&[7, 8, 1], &buses, on_bus), None, "another monitor");
        assert_eq!(matching_bus(&[4, 4, 4], &buses, on_bus), None, "two alike: neither is guessed");
    }

    #[test]
    fn a_name_two_cards_share_means_the_monitor_that_answers() {
        let none: Option<u32> = None;
        assert_eq!(the_one([none, Some(4), none]), Ok(Some(4)));
        assert_eq!(the_one([none, none]), Ok(None));
        assert_eq!(the_one([Some(4), Some(7)]), Err(Ambiguous), "either could be meant");
    }

    /// One twin's bus may fail to answer, which would leave the other's as
    /// the only match.
    #[test]
    fn identical_monitors_are_never_guessed_between() {
        let card = tempfile::tempdir().unwrap();
        let connector = |name: &str, edid: &[u8]| {
            let dir = card.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("edid"), edid).unwrap();
            dir
        };
        // The driver's EDID goes on after the base block.
        let one = connector("card1-DP-1", &[7; 2 * EDID_BLOCK]);
        connector("card1-DP-2", &[8; EDID_BLOCK]);
        let empty = connector("card1-DP-3", &[]);
        let edid = connector_edid(&one).unwrap();
        assert_eq!(edid, [7; EDID_BLOCK]);
        assert_eq!(connector_edid(&empty), None);
        assert!(!has_twin(&one, &edid));
        connector("card1-DP-4", &[7; EDID_BLOCK]);
        assert!(has_twin(&one, &edid));
        assert_eq!(card_bus(&one), None);
    }

    #[test]
    fn request_checksums_match_the_spec() {
        // The classic "get brightness" request: 51 82 01 10 ac.
        assert_eq!(message(&[GET_VCP, VCP_BRIGHTNESS]), vec![0x51, 0x82, 0x01, 0x10, 0xac]);
        let set = message(&[SET_VCP, VCP_BRIGHTNESS, 0x00, 0x32]);
        assert_eq!(&set[..6], &[0x51, 0x84, 0x03, 0x10, 0x00, 0x32]);
        assert_eq!(set[6], checksum(DEST_WRITE, &set[..6]));
    }

    #[test]
    fn parses_replies() {
        // 6e 88 02 00 10 00 00 64 00 32 <chk>: brightness 50 of 100.
        let mut r = vec![0x6e, 0x88, 0x02, 0x00, 0x10, 0x00, 0x00, 0x64, 0x00, 0x32];
        r.push(checksum(REPLY_CHECKSUM_SEED, &r));
        assert_eq!(parse_get_reply(&r, VCP_BRIGHTNESS), Ok((50, 100)));
        let mut bad = r.clone();
        bad[10] ^= 1;
        assert!(parse_get_reply(&bad, VCP_BRIGHTNESS).is_err());
        let mut unsupported = r[..10].to_vec();
        unsupported[3] = 1;
        unsupported.push(checksum(REPLY_CHECKSUM_SEED, &unsupported));
        assert!(parse_get_reply(&unsupported, VCP_BRIGHTNESS).unwrap_err().contains("doesn't support"));
        assert_eq!(DdcMonitor { connector: "DP-1".into(), place: "card1-DP-1".into(), bus: Some(3), brightness: 50, max: 100 }.percent(), 50);
    }
}
