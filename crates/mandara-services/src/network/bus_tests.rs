//! Joining a network against a stand-in for NetworkManager.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use zbus::interface;
use zbus::zvariant::OwnedValue;

use super::*;

const DEVICE: &str = "/device/0";
const SETTINGS: &str = "/org/freedesktop/NetworkManager/Settings";
const ACTIVE: &str = "/active/1";

fn path(path: &str) -> OwnedObjectPath {
    OwnedObjectPath::try_from(path).unwrap()
}

#[derive(Default)]
struct Shared {
    activated: Mutex<Vec<String>>,
    /// Of the connection being made: its state, and the device's reason.
    state: AtomicU32,
    reason: AtomicU32,
    /// The device has moved on to another connection.
    other: AtomicBool,
}

struct Manager(Arc<Shared>);

#[interface(name = "org.freedesktop.NetworkManager")]
impl Manager {
    fn get_devices(&self) -> Vec<OwnedObjectPath> {
        vec![path(DEVICE)]
    }

    fn activate_connection(&self, connection: OwnedObjectPath, _device: OwnedObjectPath, _specific: OwnedObjectPath) -> OwnedObjectPath {
        self.0.activated.lock().unwrap().push(connection.to_string());
        path(ACTIVE)
    }
}

struct Device(Arc<Shared>);

#[interface(name = "org.freedesktop.NetworkManager.Device")]
impl Device {
    #[zbus(property)]
    fn device_type(&self) -> u32 {
        DEVICE_TYPE_WIFI
    }

    #[zbus(property)]
    fn available_connections(&self) -> Vec<OwnedObjectPath> {
        vec![path("/saved/2")]
    }

    #[zbus(property)]
    fn active_connection(&self) -> OwnedObjectPath {
        path(if self.0.other.load(Ordering::Relaxed) { "/active/2" } else { "/" })
    }

    #[zbus(property)]
    fn state_reason(&self) -> (u32, u32) {
        (120, self.0.reason.load(Ordering::Relaxed))
    }
}

struct Wireless;

#[interface(name = "org.freedesktop.NetworkManager.Device.Wireless")]
impl Wireless {
    fn get_all_access_points(&self) -> Vec<OwnedObjectPath> {
        Vec::new()
    }
}

struct Settings;

#[interface(name = "org.freedesktop.NetworkManager.Settings")]
impl Settings {
    fn list_connections(&self) -> Vec<OwnedObjectPath> {
        vec![path("/saved/1"), path("/saved/2")]
    }
}

/// A saved profile for "Corniche".
struct Saved;

#[interface(name = "org.freedesktop.NetworkManager.Settings.Connection")]
impl Saved {
    fn get_settings(&self) -> HashMap<String, HashMap<String, OwnedValue>> {
        let ssid = OwnedValue::try_from(Value::from(b"Corniche".to_vec())).unwrap();
        HashMap::from([("802-11-wireless".into(), HashMap::from([("ssid".into(), ssid)])), ("802-11-wireless-security".into(), HashMap::new())])
    }
}

struct Active(Arc<Shared>);

#[interface(name = "org.freedesktop.NetworkManager.Connection.Active")]
impl Active {
    #[zbus(property)]
    fn state(&self) -> u32 {
        self.0.state.load(Ordering::Relaxed)
    }
}

async fn fixture() -> (Connection, Connection, Arc<Shared>) {
    let shared = Arc::new(Shared::default());
    let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
    let server = zbus::connection::Builder::async_io_unix_stream(server).server(zbus::Guid::generate()).unwrap().p2p();
    let server = server.serve_at(NM_PATH, Manager(shared.clone())).unwrap().serve_at(DEVICE, Device(shared.clone())).unwrap().serve_at(DEVICE, Wireless).unwrap();
    let server = server.serve_at(SETTINGS, Settings).unwrap().serve_at("/saved/1", Saved).unwrap().serve_at("/saved/2", Saved).unwrap().serve_at(ACTIVE, Active(shared.clone())).unwrap();
    let client = zbus::connection::Builder::async_io_unix_stream(client).p2p();
    let (client, server) = futures::join!(runtime::connect(client), runtime::connect(server));
    (client.unwrap(), server.unwrap(), shared)
}

/// Of two saved profiles the one this card can use is activated, and how it
/// ended is told (#644).
#[test]
fn joining_uses_the_profile_that_fits_and_says_how_it_ended() {
    runtime::block_on(async {
        let (client, _server, shared) = fixture().await;
        let command = NetworkCommand::Connect { ssid: "Corniche".into(), password: None };
        assert_eq!(execute(&client, command).await.unwrap(), ACTIVE);
        assert_eq!(*shared.activated.lock().unwrap(), ["/saved/2"]);
        let turn = JOINS.load(Ordering::Relaxed);

        shared.state.store(NM_ACTIVE_CONNECTION_ACTIVATED, Ordering::Relaxed);
        assert_eq!(outcome(&client, ACTIVE, "Corniche", turn).await, Ok("connected to Corniche".into()));
        shared.state.store(4, Ordering::Relaxed);
        for (reason, said) in [(9, "password"), (53, "range"), (17, "address"), (36, "36")] {
            shared.reason.store(reason, Ordering::Relaxed);
            let told = mandara_i18n::with_language(None, || join_failure(reason));
            assert!(told.contains(said), "{told}");
            assert!(outcome(&client, ACTIVE, "Corniche", turn).await.is_err());
        }
        // Disconnected on purpose: nothing to report.
        shared.reason.store(REASON_USER_REQUESTED, Ordering::Relaxed);
        assert_eq!(outcome(&client, ACTIVE, "Corniche", turn).await, Ok("left Corniche".into()));
        // NetworkManager fell back to another saved network.
        shared.reason.store(0, Ordering::Relaxed);
        shared.other.store(true, Ordering::Relaxed);
        assert!(outcome(&client, ACTIVE, "Corniche", turn).await.unwrap_err().contains("Corniche"));
        // Another one was chosen in Mandara.
        assert_eq!(outcome(&client, ACTIVE, "Corniche", turn.wrapping_sub(1)).await, Ok("left Corniche".into()));
        shared.other.store(false, Ordering::Relaxed);
        // Gone before anyone looked.
        assert!(outcome(&client, "/active/gone", "Corniche", turn).await.is_err());
    });
}
