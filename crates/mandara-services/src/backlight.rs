//! Hardware sources for on-screen displays: the display backlight
//! (`/sys/class/backlight`, or `/dev/backlight` on FreeBSD; changed through logind's
//! `Session.SetBrightness` so no root or udev rule is needed) and the
//! keyboard Caps Lock LED.
//!
//! Levels and step maths read the `brightness` sysfs attribute — the same
//! linear scale logind's `SetBrightness` and tools like `brightnessctl`
//! write. On some drivers (notably amdgpu) `actual_brightness` is the
//! panel's non-linear curve and never reaches `max_brightness`, so using it
//! for the level makes steps stall and the percentage sit below 100 %.
//!
//! The backlight watcher still blocks in `poll(2)` on `actual_brightness`
//! when present (the kernel `sysfs_notify`s that file on every change), then
//! re-reads `brightness` for the value it reports. Machines without a
//! backlight (desktops) simply get no watcher.

#[cfg(not(target_os = "freebsd"))]
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

#[cfg(not(target_os = "freebsd"))]
const BACKLIGHT_ROOT: &str = "/sys/class/backlight";
#[cfg(not(target_os = "freebsd"))]
const DRM_ROOT: &str = "/sys/class/drm";
/// Lowest brightness `raw_for` allows, as a fraction of the maximum.
const MIN_LEVEL: f32 = 0.01;
/// Re-read interval for backlight drivers that never notify.
const BACKLIGHT_RESYNC: Duration = Duration::from_secs(30);
/// Back-off after a failed `poll(2)`.
#[cfg(not(target_os = "freebsd"))]
const POLL_RETRY: Duration = Duration::from_secs(1);
/// Updates buffered for the UI.
const UPDATE_QUEUE: usize = 4;
/// Bytes read from a sysfs number attribute (`"4294967295\n"` fits).
#[cfg(not(target_os = "freebsd"))]
const SYSFS_NUMBER_BYTES: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Backlight {
    /// sysfs device name, e.g. `intel_backlight`.
    pub name: String,
    pub brightness: u32,
    pub max: u32,
}

impl Backlight {
    /// `0..=1`.
    pub fn level(&self) -> f32 {
        if self.max == 0 { 0.0 } else { (self.brightness as f32 / self.max as f32).clamp(0.0, 1.0) }
    }

    /// Raw value for a `0..=1` level. Never fully off (a black panel looks
    /// broken); the floor is 1 % or one step.
    pub fn raw_for(&self, level: f32) -> u32 {
        let floor = ((self.max as f32) * MIN_LEVEL).ceil().max(1.0) as u32;
        ((level.clamp(0.0, 1.0) * self.max as f32).round() as u32).clamp(floor.min(self.max), self.max)
    }

    #[cfg(not(target_os = "freebsd"))]
    fn read(dir: &Path) -> Option<Self> {
        let name = dir.file_name()?.to_string_lossy().to_string();
        let max = read_u32(&dir.join("max_brightness"))?;
        // Prefer `brightness` (the programmable linear scale). Fall back to
        // `actual_brightness` only when the write path is missing.
        let brightness = read_u32(&dir.join("brightness")).or_else(|| read_u32(&dir.join("actual_brightness")))?;
        Some(Self { name, brightness: brightness.min(max), max })
    }
}

#[cfg(not(target_os = "freebsd"))]
fn read_u32(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Parses a sysfs number re-read from an open file (no allocation).
#[cfg(not(target_os = "freebsd"))]
fn pread_u32(file: &std::fs::File) -> Option<u32> {
    let mut buf = [0u8; SYSFS_NUMBER_BYTES];
    let n = rustix::io::pread(file, &mut buf, 0).ok()?;
    std::str::from_utf8(&buf[..n]).ok()?.trim().parse().ok()
}

/// Every backlight device.
#[cfg(not(target_os = "freebsd"))]
pub fn devices() -> Vec<Backlight> {
    let Ok(dir) = std::fs::read_dir(BACKLIGHT_ROOT) else { return Vec::new() };
    dir.flatten().filter_map(|e| Backlight::read(&e.path())).filter(|b| b.max > 0).collect()
}

/// The backlight to drive. `None` while the laptop's own screen is switched
/// off and another one is on: its backlight still takes values then, and
/// nobody sees them.
#[cfg(not(target_os = "freebsd"))]
pub fn primary() -> Option<Backlight> {
    preferred().filter(|b| !panel_off(&Path::new(BACKLIGHT_ROOT).join(&b.name), Path::new(DRM_ROOT)))
}

/// Whether the panel lit by the backlight in `dir` is switched off while
/// another screen is on. A screen that only sleeps still counts as on.
#[cfg(not(target_os = "freebsd"))]
fn panel_off(dir: &Path, drm: &Path) -> bool {
    let enabled = |connector: &Path| std::fs::read_to_string(connector.join("enabled")).ok().map(|s| s.trim() == "enabled");
    // The connector itself on Intel and AMD; the whole card, or nothing at
    // all, with other drivers.
    if let Some(own) = enabled(&dir.join("device")) {
        return !own && screens(drm).any(|(_, path)| enabled(&path) == Some(true));
    }
    // The ddcci driver's backlights are external monitors.
    if dir.file_name().is_some_and(|n| n.as_encoded_bytes().starts_with(b"ddcci")) {
        return false;
    }
    let (panels, others): (Vec<_>, Vec<_>) = screens(drm).partition(|(name, _)| crate::ddc::is_panel(name));
    !panels.is_empty() && panels.iter().all(|(_, path)| enabled(path) == Some(false)) && others.iter().any(|(_, path)| enabled(path) == Some(true))
}

/// The connectors (`eDP-1`) under `drm`, each with its folder.
#[cfg(not(target_os = "freebsd"))]
fn screens(drm: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    std::fs::read_dir(drm).into_iter().flatten().flatten().filter_map(|e| Some((e.file_name().to_str()?.split_once('-')?.1.to_string(), e.path())))
}

/// Firmware interfaces beat platform ones beat raw registers (the kernel's
/// own preference order), then the finest range.
#[cfg(not(target_os = "freebsd"))]
fn preferred() -> Option<Backlight> {
    let rank = |b: &Backlight| match std::fs::read_to_string(Path::new(BACKLIGHT_ROOT).join(&b.name).join("type")).unwrap_or_default().trim() {
        "firmware" => 0,
        "platform" => 1,
        _ => 2,
    };
    devices().into_iter().min_by_key(|b| (rank(b), u32::MAX - b.max))
}

/// Re-reads one device.
#[cfg(not(target_os = "freebsd"))]
pub fn read(name: &str) -> Option<Backlight> {
    Backlight::read(&Path::new(BACKLIGHT_ROOT).join(name))
}

/// Sets the raw brightness through logind (`org.freedesktop.login1`
/// `Session.SetBrightness("backlight", name, value)` on the caller's
/// session) on the service runtime; the receiver gets the result.
#[cfg(not(target_os = "freebsd"))]
pub fn set_brightness(name: &str, value: u32) -> async_channel::Receiver<Result<String, String>> {
    let (tx, rx) = async_channel::bounded(1);
    let name = name.to_string();
    crate::runtime::spawn("set-brightness", async move {
        let result = async {
            let conn = crate::runtime::system().await.map_err(|e| e.to_string())?;
            let session = crate::actor::proxy(&conn, "org.freedesktop.login1", "/org/freedesktop/login1/session/auto", "org.freedesktop.login1.Session").await.map_err(|e| e.to_string())?;
            let r: zbus::Result<()> = session.call("SetBrightness", &("backlight", name.as_str(), value)).await;
            r.map_err(|e| e.to_string())?;
            Ok(format!("{name} = {value}"))
        }
        .await;
        let _ = tx.send(result).await;
    });
    rx
}

/// Follows the machine's backlight, also while its screen is off. `None`
/// when it has none.
#[cfg(not(target_os = "freebsd"))]
pub fn watch_backlight() -> Option<async_channel::Receiver<Backlight>> {
    let device = preferred()?;
    let dir = PathBuf::from(BACKLIGHT_ROOT).join(&device.name);
    let (tx, rx) = async_channel::bounded(UPDATE_QUEUE);
    // A dedicated thread: sysfs change notification is POLLPRI, which the
    // async reactor doesn't wait for. Laptops only.
    let _ = std::thread::Builder::new().name("mandara-backlight".into()).spawn(move || {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        // Notify on `actual_brightness` when the kernel exposes it (amdgpu and
        // others `sysfs_notify` that file). The level itself always comes from
        // `brightness`, so steps and the OSD percentage stay on the linear scale.
        let notify = if dir.join("actual_brightness").exists() { dir.join("actual_brightness") } else { dir.join("brightness") };
        let level_path = dir.join("brightness");
        let Ok(notify_file) = std::fs::File::open(&notify) else { return };
        let level_file = std::fs::File::open(&level_path).ok();
        let mut last = device.brightness;
        loop {
            // Drain the notify fd before poll(); the level is a separate file.
            if pread_u32(&notify_file).is_none() {
                return;
            }
            let Some(v) = level_file.as_ref().and_then(pread_u32).or_else(|| read_u32(&level_path)).or_else(|| pread_u32(&notify_file)) else {
                return;
            };
            let v = v.min(device.max);
            if v != last {
                last = v;
                if tx.send_blocking(Backlight { name: device.name.clone(), brightness: v, max: device.max }).is_err() {
                    return;
                }
            }
            if tx.is_closed() {
                return;
            }
            let mut fds = [PollFd::new(&notify_file, PollFlags::PRI | PollFlags::ERR)];
            // A long timeout only resyncs drivers that never notify.
            let timeout = Timespec { tv_sec: BACKLIGHT_RESYNC.as_secs() as i64, tv_nsec: 0 };
            if poll(&mut fds, Some(&timeout)).is_err() {
                std::thread::sleep(POLL_RETRY);
            }
        }
    });
    Some(rx)
}

// ── FreeBSD: backlight(9) devices, percent levels ──────────────────────────

#[cfg(target_os = "freebsd")]
fn from_device(d: crate::freebsd::backlight::Device) -> Backlight {
    Backlight { name: d.name, brightness: d.percent, max: 100 }
}

/// Every panel backlight in `/dev/backlight` (keyboard ones excluded).
#[cfg(target_os = "freebsd")]
pub fn devices() -> Vec<Backlight> {
    use crate::freebsd::backlight as bl;
    bl::devices().into_iter().filter(|d| d.kind == bl::TYPE_PANEL).map(from_device).collect()
}

/// The first panel backlight.
#[cfg(target_os = "freebsd")]
pub fn primary() -> Option<Backlight> {
    devices().into_iter().next()
}

#[cfg(target_os = "freebsd")]
pub fn read(name: &str) -> Option<Backlight> {
    crate::freebsd::backlight::read(name).map(from_device)
}

/// Sets `name` to `value` percent with its ioctl, on the blocking pool.
#[cfg(target_os = "freebsd")]
pub fn set_brightness(name: &str, value: u32) -> async_channel::Receiver<Result<String, String>> {
    let (tx, rx) = async_channel::bounded(1);
    let name = name.to_string();
    crate::runtime::spawn("set-brightness", async move {
        let result = crate::runtime::unblock(move || {
            crate::freebsd::backlight::set(&name, value).map(|_| format!("{name} = {value}")).map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    mandara_i18n::tf("Changing {name} needs membership in the video group", &[("name", &name)])
                } else {
                    e.to_string()
                }
            })
        })
        .await;
        let _ = tx.send(result).await;
    });
    rx
}

/// Follows the primary backlight. backlight(9) has no change events, so
/// this re-reads it every [`BACKLIGHT_RESYNC`] (Mandara's own changes are
/// known at once).
#[cfg(target_os = "freebsd")]
pub fn watch_backlight() -> Option<async_channel::Receiver<Backlight>> {
    let device = primary()?;
    let (tx, rx) = async_channel::bounded(UPDATE_QUEUE);
    crate::runtime::spawn("backlight", async move {
        let mut last = device.brightness;
        while !tx.is_closed() {
            crate::runtime::sleep(BACKLIGHT_RESYNC).await;
            let name = device.name.clone();
            let Some(now) = crate::runtime::unblock(move || read(&name)).await else { return };
            if now.brightness != last {
                last = now.brightness;
                if tx.send(now).await.is_err() {
                    return;
                }
            }
        }
    });
    Some(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_floor() {
        let b = Backlight { name: "x".into(), brightness: 480, max: 960 };
        assert!((b.level() - 0.5).abs() < 1e-6);
        assert_eq!(b.raw_for(1.0), 960);
        assert_eq!(b.raw_for(0.0), 10);
        assert_eq!(b.raw_for(0.25), 240);
        let tiny = Backlight { name: "y".into(), brightness: 3, max: 7 };
        assert_eq!(tiny.raw_for(0.0), 1);
    }

    /// A laptop used with its lid screen off (issue #500): brightness goes to
    /// the monitor that is on.
    #[cfg(not(target_os = "freebsd"))]
    #[test]
    fn the_backlight_of_a_screen_that_is_off_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (drm, lights) = (dir.path().join("drm"), dir.path().join("backlight"));
        let screen = |name: &str, on: bool| {
            let path = drm.join(name);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("enabled"), if on { "enabled\n" } else { "disabled\n" }).unwrap();
        };
        // Intel and AMD say which connector the light belongs to.
        let own = lights.join("intel_backlight");
        std::fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(drm.join("card1-eDP-1"), own.join("device")).unwrap();
        // Firmware backlights don't.
        let firmware = lights.join("acpi_video0");
        let external = lights.join("ddcci5");
        std::fs::create_dir_all(&firmware).unwrap();
        std::fs::create_dir_all(&external).unwrap();
        for (panel, monitor, off) in [(true, true, false), (true, false, false), (false, true, true), (false, false, false)] {
            screen("card1-eDP-1", panel);
            screen("card1-HDMI-A-1", monitor);
            assert_eq!(panel_off(&own, &drm), off, "panel {panel}, monitor {monitor}");
            assert_eq!(panel_off(&firmware, &drm), off, "firmware: panel {panel}, monitor {monitor}");
            assert!(!panel_off(&external, &drm));
        }
        assert!(!panel_off(&firmware, &dir.path().join("none")), "no screens to ask about");
    }

    /// amdgpu's `actual_brightness` is a non-linear panel curve that never
    /// hits `max_brightness`. Steps and the OSD percentage must use the
    /// programmable `brightness` scale (what logind writes), not that curve.
    #[test]
    fn level_uses_programmable_brightness_not_panel_curve() {
        // Reporter's full-bright amdgpu_bl2: brightness=65535, actual=58339.
        let from_brightness = Backlight { name: "amdgpu_bl2".into(), brightness: 65535, max: 65535 };
        assert!((from_brightness.level() - 1.0).abs() < 1e-6, "full brightness must read as 100%");
        let from_actual = Backlight { name: "amdgpu_bl2".into(), brightness: 58339, max: 65535 };
        assert!(from_actual.level() < 0.9, "the panel curve alone looks like ~89%");

        // At brightness=5590, actual≈2313 (~3.5%). Stepping +5% from the curve
        // lands on the same programmable value and looks stuck; from brightness
        // it moves.
        let at_5590 = Backlight { name: "amdgpu_bl2".into(), brightness: 5590, max: 65535 };
        let next = at_5590.raw_for(at_5590.level() + 0.05);
        assert!(next > 5590, "a +5% step from brightness must raise the level, got {next}");
        let stuck = Backlight { name: "amdgpu_bl2".into(), brightness: 2313, max: 65535 };
        let same = stuck.raw_for(stuck.level() + 0.05);
        assert_eq!(same, 5590, "the bug: +5% from actual lands back on the current brightness");
    }

    #[test]
    fn absent_hardware_is_graceful() {
        // Never panics, whatever the machine has.
        let _ = devices();
        let _ = primary();
    }

    /// `Backlight::read` prefers the `brightness` attribute when both exist.
    #[cfg(not(target_os = "freebsd"))]
    #[test]
    fn read_prefers_brightness_over_actual() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("amdgpu_bl2");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("max_brightness"), "65535\n").unwrap();
        std::fs::write(root.join("brightness"), "65535\n").unwrap();
        std::fs::write(root.join("actual_brightness"), "58339\n").unwrap();
        let b = Backlight::read(&root).expect("fixture backlight");
        assert_eq!(b.brightness, 65535);
        assert!((b.level() - 1.0).abs() < 1e-6);
    }
}
