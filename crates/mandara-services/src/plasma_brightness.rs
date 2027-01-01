//! Monitor brightness through Plasma's power service
//! (`org.kde.ScreenBrightness`, Plasma 6.2 and later).
//!
//! With HDR on, many monitors ignore the brightness DDC/CI sends them;
//! KWin dims the picture itself instead, and this service is the way to ask
//! for it. It drives the monitor's own brightness too where that works, so
//! Mandara and Plasma's own keys and slider always agree.
//!
//! The service names a screen by maker and model, not by connector:
//! [`pair`] finds which one is meant, and never guesses between two alike.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use futures::StreamExt as _;
use zbus::proxy::MethodFlags;
use zbus::zvariant::OwnedValue;

const DEST: &str = "org.kde.ScreenBrightness";
const PATH: &str = "/org/kde/ScreenBrightness";
const DISPLAY: &str = "org.kde.ScreenBrightness.Display";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// `SetBrightness` flag: Mandara shows the level itself.
const QUIET: u32 = 1;
/// Longest the service may take before the monitors are asked directly.
const TIMEOUT: Duration = Duration::from_secs(2);
/// Changes waiting to be shown; Plasma's own signals wait behind them.
const UPDATE_QUEUE: usize = 4;
/// Waits between tries to follow the service (the session bus went away).
const WATCH_RETRY_MIN: Duration = Duration::from_secs(2);
const WATCH_RETRY_MAX: Duration = Duration::from_secs(120);

/// A screen Plasma changes the brightness of.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Screen {
    path: String,
    /// Its maker and model (`Dell Inc. U2723QE`), or its connector's name
    /// where it tells neither.
    label: String,
    pub brightness: u16,
    pub max: u16,
}

/// One of the computer's connectors, as [`pair`] compares it.
pub(crate) struct Connector<'a> {
    pub name: &'a str,
    /// The model its monitor calls itself.
    pub model: Option<String>,
}

/// Whether this session is Plasma's; it doesn't change while Mandara runs.
fn on_plasma() -> bool {
    static PLASMA: OnceLock<bool> = OnceLock::new();
    *PLASMA.get_or_init(|| mandara_compositor::detect() == Some(mandara_compositor::CompositorKind::KWin))
}

/// The external screens Plasma offers; none outside Plasma, or without its
/// power service. Blocks for a few milliseconds.
pub(crate) fn screens() -> Vec<Screen> {
    if !on_plasma() {
        return Vec::new();
    }
    let asked = crate::runtime::block_on(crate::runtime::timeout(TIMEOUT, async { screens_on(&crate::runtime::session().await?).await }));
    match asked {
        Some(Ok(screens)) => screens,
        Some(Err(error)) => {
            tracing::debug!("Plasma's screen brightness: {error}");
            Vec::new()
        }
        None => {
            tracing::debug!("Plasma's screen brightness: no answer");
            Vec::new()
        }
    }
}

/// Sets `screen` to `raw` (`0..=max`).
pub(crate) fn set(screen: &Screen, raw: u16) -> Result<(), String> {
    let asked = crate::runtime::block_on(crate::runtime::timeout(TIMEOUT, async { set_on(&crate::runtime::session().await?, screen, raw).await }));
    match asked {
        Some(result) => result.map_err(|e| e.to_string()),
        None => Err(mandara_i18n::tf("{host} didn't answer", &[("host", &"Plasma")])),
    }
}

async fn screens_on(conn: &zbus::Connection) -> zbus::Result<Vec<Screen>> {
    // Never started for this: without Plasma's power service the monitors
    // are asked directly.
    let quiet = MethodFlags::NoAutoStart.into();
    let root = crate::actor::proxy(conn, DEST, PATH, PROPERTIES).await?;
    let names: OwnedValue = root.call_with_flags("Get", quiet, &(DEST, "DisplaysDBusNames")).await?.ok_or(zbus::Error::InvalidReply)?;
    let names = Vec::<String>::try_from(names)?;
    let mut screens = Vec::with_capacity(names.len());
    for name in names {
        let path = format!("{PATH}/{name}");
        // Unplugged since the list was read: only that one is left out.
        let read = async {
            let display = crate::actor::proxy(conn, DEST, &path, PROPERTIES).await?;
            display.call::<_, _, HashMap<String, OwnedValue>>("GetAll", &(DISPLAY,)).await
        };
        match read.await {
            Ok(mut values) => screens.extend(screen(&path, &mut values)),
            Err(error) => tracing::debug!("Plasma's screen brightness, {name}: {error}"),
        }
    }
    Ok(screens)
}

/// `None` for the laptop's own screen (it has its backlight), and for one
/// without a range.
fn screen(path: &str, values: &mut HashMap<String, OwnedValue>) -> Option<Screen> {
    let mut number = |name: &str| u16::try_from(i32::try_from(values.remove(name)?).ok()?).ok();
    let (brightness, max) = (number("Brightness")?, number("MaxBrightness")?);
    let internal = values.remove("IsInternal").and_then(|v| bool::try_from(v).ok()).unwrap_or(false);
    let label = values.remove("Label").and_then(|v| String::try_from(v).ok()).unwrap_or_default();
    (!internal && max > 0).then(|| Screen { path: path.to_string(), label: plain(&label), brightness: brightness.min(max), max })
}

async fn set_on(conn: &zbus::Connection, screen: &Screen, raw: u16) -> zbus::Result<()> {
    let display = crate::actor::proxy(conn, DEST, &screen.path, DISPLAY).await?;
    display.call("SetBrightness", &(i32::from(raw.min(screen.max)), QUIET)).await
}

/// The levels (`0..=1`) external monitors get from Plasma's own brightness
/// keys and settings, not from Mandara. Waits for a signal, never asks on
/// its own; `None` outside Plasma.
pub fn watch() -> Option<async_channel::Receiver<f32>> {
    if !on_plasma() {
        return None;
    }
    let (tx, rx) = async_channel::bounded(UPDATE_QUEUE);
    crate::runtime::spawn("plasma-brightness", async move {
        let mut backoff = crate::runtime::Backoff::new(WATCH_RETRY_MIN, WATCH_RETRY_MAX);
        while !tx.is_closed() {
            let followed = async {
                let conn = crate::runtime::session().await?;
                watch_on(&conn, &tx, || backoff.reset()).await
            };
            if let Err(error) = followed.await {
                tracing::debug!("Plasma's brightness changes: {error}");
            }
            crate::runtime::sleep(backoff.next_delay()).await;
        }
    });
    Some(rx)
}

/// Sends every change somebody else made until the connection or `tx`
/// closes. The service may start later: the signals are followed by name.
async fn watch_on(conn: &zbus::Connection, tx: &async_channel::Sender<f32>, subscribed: impl FnOnce()) -> zbus::Result<()> {
    let root = crate::actor::proxy(conn, DEST, PATH, DEST).await?;
    let mut changes = root.receive_signal("BrightnessChanged").await?;
    subscribed();
    while let Some(message) = changes.next().await {
        let body = message.body();
        let Ok((name, _, by, _)) = body.deserialize::<(&str, i32, &str, &str)>() else { continue };
        if conn.unique_name().is_some_and(|own| own.as_str() == by) {
            continue;
        }
        let path = format!("{PATH}/{name}");
        let read = async {
            let display = crate::actor::proxy(conn, DEST, &path, PROPERTIES).await?;
            display.call::<_, _, HashMap<String, OwnedValue>>("GetAll", &(DISPLAY,)).await
        };
        // (Unplugged meanwhile: nothing to show.)
        let Some(screen) = read.await.ok().and_then(|mut values| screen(&path, &mut values)) else { continue };
        if tx.send(f32::from(screen.brightness) / f32::from(screen.max)).await.is_err() {
            break;
        }
    }
    Ok(())
}

/// One space between words and none around them, as Plasma writes labels.
fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The screen on each of `connectors` (every external one with a monitor):
/// the only one that carries its name or its monitor's model. A screen two
/// connectors could be is nobody's: another monitor's brightness must never
/// change.
pub(crate) fn pair(connectors: &[Connector], mut screens: Vec<Screen>) -> Vec<Option<Screen>> {
    if let ([_], [_]) = (connectors, screens.as_slice()) {
        return vec![screens.pop()];
    }
    let is = |connector: &Connector, screen: &Screen| {
        let model = connector.model.as_deref().map(plain).filter(|model| !model.is_empty());
        screen.label == connector.name || model.is_some_and(|model| screen.label.strip_suffix(&model).is_some_and(|maker| maker.is_empty() || maker.ends_with(' ')))
    };
    connectors
        .iter()
        .map(|connector| {
            let mut own = screens.iter().filter(|screen| is(connector, screen));
            let screen = own.next().filter(|_| own.next().is_none())?;
            (connectors.iter().filter(|other| is(other, screen)).count() == 1).then(|| screen.clone())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn labelled(label: &str) -> Screen {
        Screen { path: format!("{PATH}/{label}"), label: label.into(), brightness: 5, max: 10 }
    }

    fn paired(connectors: &[(&str, Option<&str>)], labels: &[&str]) -> Vec<Option<String>> {
        let connectors: Vec<Connector> = connectors.iter().map(|(name, model)| Connector { name, model: model.map(String::from) }).collect();
        pair(&connectors, labels.iter().map(|l| labelled(l)).collect()).into_iter().map(|s| s.map(|s| s.label)).collect()
    }

    #[test]
    fn each_connector_finds_its_own_screen() {
        let some = |label: &str| Some(label.to_string());
        // One of each: whatever it is called.
        assert_eq!(paired(&[("DP-2", None)], &["Unknown"]), [some("Unknown")]);
        // By model, whatever the order.
        let two = [("DP-1", Some("U2723QE")), ("DP-2", Some("LG  HDR 4K"))];
        assert_eq!(paired(&two, &["LG Electronics LG HDR 4K", "Dell Inc. U2723QE"]), [some("Dell Inc. U2723QE"), some("LG Electronics LG HDR 4K")]);
        // By connector, where the monitor tells no name.
        assert_eq!(paired(&[("DP-1", None), ("DP-2", Some("U2723QE"))], &["DP-1", "Dell Inc. U2723QE"]), [some("DP-1"), some("Dell Inc. U2723QE")]);
        // Plasma offers one of the two.
        assert_eq!(paired(&two, &["Dell Inc. U2723QE"]), [some("Dell Inc. U2723QE"), None]);
        // A model that only ends alike is another one.
        assert_eq!(paired(&[("DP-1", Some("23QE")), ("DP-2", None)], &["Dell Inc. U2723QE"]), [None, None]);
    }

    #[test]
    fn two_screens_alike_are_never_guessed_between() {
        let twins = [("DP-1", Some("U2723QE")), ("DP-2", Some("U2723QE"))];
        assert_eq!(paired(&twins, &["Dell Inc. U2723QE", "Dell Inc. U2723QE"]), [None, None]);
        assert_eq!(paired(&twins, &["Dell Inc. U2723QE"]), [None, None]);
        assert_eq!(paired(&[("DP-1", None), ("DP-2", None)], &["Unknown"]), [None, None]);
        assert!(paired(&[], &["Unknown"]).is_empty());
    }

    struct Service(Vec<String>);

    #[zbus::interface(name = "org.kde.ScreenBrightness")]
    impl Service {
        #[zbus(property, name = "DisplaysDBusNames")]
        fn names(&self) -> Vec<String> { self.0.clone() }
        #[zbus(signal)]
        async fn brightness_changed(emitter: &zbus::object_server::SignalEmitter<'_>, display: &str, brightness: i32, by: &str, context: &str) -> zbus::Result<()>;
    }

    struct Display { label: &'static str, internal: bool, level: Arc<Mutex<(i32, u32)>> }

    #[zbus::interface(name = "org.kde.ScreenBrightness.Display")]
    impl Display {
        #[zbus(property)]
        fn label(&self) -> String { self.label.into() }
        #[zbus(property)]
        fn is_internal(&self) -> bool { self.internal }
        #[zbus(property)]
        fn max_brightness(&self) -> i32 { 10_000 }
        #[zbus(property)]
        fn brightness(&self) -> i32 { self.level.lock().unwrap().0 }
        fn set_brightness(&self, brightness: i32, flags: u32) { *self.level.lock().unwrap() = (brightness, flags); }
    }

    #[test]
    fn screens_are_read_and_set_through_the_service() {
        let level = Arc::new(Mutex::new((3500, 0)));
        crate::runtime::block_on(async {
            let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
            let server = zbus::connection::Builder::async_io_unix_stream(server).server(zbus::Guid::generate()).unwrap().p2p();
            // display7 was unplugged after the list was read.
            let server = server.serve_at(PATH, Service(["display0", "display1", "display7"].map(String::from).to_vec())).unwrap();
            let server = server.serve_at(format!("{PATH}/display0"), Display { label: "Built-in Screen", internal: true, level: Arc::default() }).unwrap();
            let server = server.serve_at(format!("{PATH}/display1"), Display { label: "Dell Inc.  U2723QE", internal: false, level: level.clone() }).unwrap();
            let client = zbus::connection::Builder::async_io_unix_stream(client).p2p();
            let (client, server) = futures::join!(crate::runtime::connect(client), crate::runtime::connect(server));
            let (client, _server) = (client.unwrap(), server.unwrap());
            let screens = screens_on(&client).await.unwrap();
            assert_eq!(screens, [Screen { path: format!("{PATH}/display1"), label: "Dell Inc. U2723QE".into(), brightness: 3500, max: 10_000 }]);
            set_on(&client, &screens[0], 8000).await.unwrap();
        });
        assert_eq!(*level.lock().unwrap(), (8000, QUIET), "without Plasma's own popup");
    }

    /// Plasma's own keys show in Mandara too: external monitors only (the
    /// laptop's screen has its backlight's own watcher).
    #[test]
    fn changes_made_in_plasma_are_followed() {
        let level = Arc::new(Mutex::new((3500, 0)));
        crate::runtime::block_on(async {
            let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
            let server = zbus::connection::Builder::async_io_unix_stream(server).server(zbus::Guid::generate()).unwrap().p2p();
            let server = server.serve_at(PATH, Service(Vec::new())).unwrap();
            let server = server.serve_at(format!("{PATH}/display0"), Display { label: "Built-in Screen", internal: true, level: Arc::default() }).unwrap();
            let server = server.serve_at(format!("{PATH}/display1"), Display { label: "Dell Inc. U2723QE", internal: false, level: level.clone() }).unwrap();
            let client = zbus::connection::Builder::async_io_unix_stream(client).p2p();
            let (client, server) = futures::join!(crate::runtime::connect(client), crate::runtime::connect(server));
            let (client, server) = (client.unwrap(), server.unwrap());
            let (tx, rx) = async_channel::bounded(UPDATE_QUEUE);
            let (ready, subscribed) = async_channel::bounded(1);
            let plasma = async {
                subscribed.recv().await.unwrap();
                let emitter = zbus::object_server::SignalEmitter::new(&server, PATH).unwrap();
                // The laptop's own screen, one that was unplugged, then the
                // monitor.
                for display in ["display0", "display9", "display1"] {
                    Service::brightness_changed(&emitter, display, 3500, "internal", "").await.unwrap();
                }
                let shown = rx.recv().await.unwrap();
                rx.close();
                Service::brightness_changed(&emitter, "display1", 3500, "internal", "").await.unwrap();
                shown
            };
            let (shown, watched) = futures::join!(plasma, watch_on(&client, &tx, || ready.try_send(()).unwrap()));
            watched.unwrap();
            assert!((shown - 0.35).abs() < 1e-6, "{shown}");
        });
    }
}
