//! The service on a bus of the test's own, asked as a file manager asks.
//! Skipped (passes) when `dbus-daemon` isn't installed.

use std::io::BufRead as _;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use futures::StreamExt as _;
use zbus::Connection;

use super::*;

const PATIENCE: Duration = Duration::from_secs(20);

struct Bus {
    daemon: Child,
    address: String,
    dir: tempfile::TempDir,
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

/// A bus at `dir`'s socket: started again there, it has the same address.
fn daemon(dir: &Path) -> Option<Child> {
    let config = dir.join("bus.conf");
    let text = format!(
        r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}/bus</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>"#,
        dir.display()
    );
    std::fs::write(&config, text).unwrap();
    let started = Command::new("dbus-daemon").arg(format!("--config-file={}", config.display())).args(["--nofork", "--print-address=1"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let Ok(mut child) = started else {
        eprintln!("skipped: dbus-daemon is not installed");
        return None;
    };
    // Printed once it listens.
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    Some(child)
}

impl Bus {
    fn new() -> Option<Self> {
        // A socket's path must be short.
        let dir = tempfile::Builder::new().prefix("shf").tempdir_in("/tmp").unwrap();
        let daemon = daemon(dir.path())?;
        let address = format!("unix:path={}/bus", dir.path().display());
        Some(Self { daemon, address, dir })
    }

    /// Serves a shelf holding `files` on this bus, answering on a thread.
    fn serve(&self, files: Vec<SharedFile>) -> Server {
        let address = self.address.clone();
        let (server, calls) = Server::start_on(move || zbus::connection::Builder::address(zbus::Address::try_from(address.as_str())?), 1);
        std::thread::spawn(move || answer(&calls, files));
        server
    }

    async fn client(&self) -> Connection {
        let conn = runtime::connect(zbus::connection::Builder::address(self.address.as_str()).unwrap().method_timeout(PATIENCE)).await.unwrap();
        let dbus = fdo::DBusProxy::new(&conn).await.unwrap();
        let begun = Instant::now();
        while !dbus.name_has_owner(NAME.try_into().unwrap()).await.unwrap() {
            assert!(begun.elapsed() < PATIENCE, "the name is served");
            runtime::sleep(Duration::from_millis(5)).await;
        }
        conn
    }
}

/// A holder of one shelf, 7, as simple as can be.
fn answer(calls: &Receiver<Request>, mut files: Vec<SharedFile>) {
    let mut revision = 1;
    while let Ok(call) = calls.recv_blocking() {
        match call {
            Request::List { reply } => {
                let _ = reply.send_blocking((revision, vec![SharedShelf { id: 7, minimized: true, files: files.clone() }]));
            }
            Request::Add { shelf, paths, reply } => {
                if shelf != 0 && shelf != 7 {
                    let _ = reply.send_blocking(Err(Refused::NoSuchShelf));
                    continue;
                }
                revision += 1;
                for path in paths {
                    files.push(SharedFile { id: files.len() as u64 + 1, path, dir: false });
                }
                let _ = reply.send_blocking(Ok((revision, 7)));
            }
            Request::Remove { items, reply } => {
                revision += 1;
                files.retain(|f| !items.contains(&f.id));
                let _ = reply.send_blocking(revision);
            }
            Request::Moved { files: moved, reply } => {
                revision += 1;
                for file in &mut files {
                    if let Some(to) = moved.get(&file.path) {
                        file.path = to.clone();
                    }
                }
                let _ = reply.send_blocking(revision);
            }
        }
    }
}

async fn call<B, R>(conn: &Connection, method: &str, body: &B) -> zbus::Result<R>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: serde::de::DeserializeOwned + zbus::zvariant::Type,
{
    conn.call_method(Some(NAME), PATH, Some(NAME), method, body).await?.body().deserialize()
}

fn refused(result: &zbus::Result<impl std::fmt::Debug>, error: &str) {
    match result {
        Err(zbus::Error::MethodError(name, _, _)) => assert_eq!(name.as_str(), format!("org.freedesktop.DBus.Error.{error}")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_manager_lists_adds_takes_off_and_follows() {
    let Some(bus) = Bus::new() else { return };
    let odd = PathBuf::from("/home/u/it's 100% قائمة.txt");
    let server = bus.serve(vec![SharedFile { id: 1, path: odd.clone(), dir: true }]);
    runtime::block_on(async {
        let conn = bus.client().await;
        let listed: (u64, Vec<Listed>) = call(&conn, "List", &()).await.unwrap();
        assert_eq!(listed, (1, vec![(7, true, vec![(1, file_uri(&odd), true)])]));

        let on: (u64, u64) = call(&conn, "Add", &(0u64, vec!["file:///home/u/a%20b"])).await.unwrap();
        assert_eq!(on, (2, 7));
        let revision: u64 = call(&conn, "Moved", &(vec![("file:///home/u/a%20b", "file://localhost/home/u/c")],)).await.unwrap();
        assert_eq!(revision, 3);
        let revision: u64 = call(&conn, "Remove", &(vec![1u64, 99],)).await.unwrap();
        assert_eq!(revision, 4);
        let listed: (u64, Vec<Listed>) = call(&conn, "List", &()).await.unwrap();
        assert_eq!(listed, (4, vec![(7, true, vec![(2, "file:///home/u/c".into(), false)])]));

        // Checked and bounded before it gets to the shelves.
        for uri in ["https://example.org/a", "file://elsewhere/a", "file:///a/../b", "file:///a%00b", "file:///", "/a", "file:///bad%zz"] {
            refused(&call::<_, (u64, u64)>(&conn, "Add", &(0u64, vec!["file:///good", uri])).await, "InvalidArgs");
            refused(&call::<_, u64>(&conn, "Moved", &(vec![("file:///good", uri)],)).await, "InvalidArgs");
        }
        refused(&call::<_, (u64, u64)>(&conn, "Add", &(8u64, vec!["file:///good"])).await, "InvalidArgs");
        refused(&call::<_, (u64, u64)>(&conn, "Add", &(0u64, vec!["file:///good"; MAX_ADDED + 1])).await, "LimitsExceeded");
        refused(&call::<_, u64>(&conn, "Remove", &(vec![1u64; MAX_SHARED + 1],)).await, "LimitsExceeded");
        let listed: (u64, Vec<Listed>) = call(&conn, "List", &()).await.unwrap();
        assert_eq!(listed.0, 4, "nothing of a refused call was done");

        // Many changes, one word of the last.
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).interface(NAME).unwrap().member("Changed").unwrap().build();
        let mut told = zbus::MessageStream::for_match_rule(rule, &conn, None).await.unwrap();
        for revision in 5..=60 {
            server.changed(revision);
        }
        let first: u64 = told.next().await.unwrap().unwrap().body().deserialize().unwrap();
        assert_eq!(first, 60);
        assert!(runtime::timeout(SETTLE * 4, told.next()).await.is_none());

        // Put away: the name goes with it.
        drop(server);
        let dbus = fdo::DBusProxy::new(&conn).await.unwrap();
        let begun = Instant::now();
        while dbus.name_has_owner(NAME.try_into().unwrap()).await.unwrap() {
            assert!(begun.elapsed() < PATIENCE, "the name is let go");
            runtime::sleep(Duration::from_millis(5)).await;
        }
    });
}

#[test]
fn five_thousand_files_are_listed_at_once() {
    let Some(bus) = Bus::new() else { return };
    let files = (1..=MAX_SHARED as u64).map(|id| SharedFile { id, path: format!("/home/u/صور/{id}.jpg").into(), dir: false }).collect();
    let _server = bus.serve(files);
    runtime::block_on(async {
        let conn = bus.client().await;
        let (_, shelves): (u64, Vec<Listed>) = call(&conn, "List", &()).await.unwrap();
        assert_eq!(shelves[0].2.len(), MAX_SHARED);
        assert_eq!(local_file(&shelves[0].2[41].1), Some("/home/u/صور/42.jpg".into()));
    });
}

/// A second shell takes over from one that ends, and the service is back
/// once the bus is.
#[test]
fn the_name_is_taken_over_and_comes_back_with_the_bus() {
    let Some(mut bus) = Bus::new() else { return };
    let file = |id| vec![SharedFile { id, path: "/a".into(), dir: false }];
    let first = bus.serve(file(1));
    let holder = async |conn: &Connection| call::<_, (u64, Vec<Listed>)>(conn, "List", &()).await.unwrap().1[0].2[0].0;
    let conn = runtime::block_on(bus.client());
    let second = bus.serve(file(2));
    runtime::block_on(async {
        // Its connection is there, waiting for the name.
        let dbus = fdo::DBusProxy::new(&conn).await.unwrap();
        let begun = Instant::now();
        while dbus.list_queued_owners(NAME.try_into().unwrap()).await.unwrap().len() < 2 {
            assert!(begun.elapsed() < PATIENCE, "it queues");
            runtime::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(holder(&conn).await, 1);
        drop(first);
        let begun = Instant::now();
        while holder(&conn).await != 2 {
            assert!(begun.elapsed() < PATIENCE, "the second has the name");
            runtime::sleep(Duration::from_millis(5)).await;
        }
    });
    drop(conn);
    let _ = bus.daemon.kill();
    let _ = bus.daemon.wait();
    std::fs::remove_file(bus.dir.path().join("bus")).ok();
    bus.daemon = daemon(bus.dir.path()).unwrap();
    runtime::block_on(async {
        let conn = bus.client().await;
        assert_eq!(holder(&conn).await, 2);
    });
    drop(second);
}
