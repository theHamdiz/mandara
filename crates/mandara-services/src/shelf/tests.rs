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
        let (server, calls) = self.start();
        std::thread::spawn(move || answer(&calls, files));
        server
    }

    fn start(&self) -> (Server, Receiver<Request>) {
        let address = self.address.clone();
        Server::start_on(move || zbus::connection::Builder::address(zbus::Address::try_from(address.as_str())?), 1)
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
                let _ = reply.send_blocking(Ok((revision, 0)));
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

/// While a call waits for a drive, the same one asked again waits with it,
/// unless something else is to change in between, and only so many wait.
#[test]
fn a_call_asked_again_joins_the_one_that_waits() {
    let Some(bus) = Bus::new() else { return };
    let (_server, calls) = bus.start();
    runtime::block_on(async {
        let conn = bus.client().await;
        let add = |uri: &'static str| {
            let conn = conn.clone();
            async move { call::<_, (u64, u64)>(&conn, "Add", &(0u64, vec![uri])).await }
        };
        let taken = async || runtime::timeout(PATIENCE, calls.recv()).await.unwrap().unwrap();
        let none_more = async || assert!(runtime::timeout(SETTLE * 4, calls.recv()).await.is_none());

        let first = (add("file:///a"), add("file:///a"), async {
            let Request::Add { paths, reply, .. } = taken().await else { panic!("not an Add") };
            assert_eq!(paths, [PathBuf::from("/a")]);
            none_more().await;
            reply.send(Ok((2, 7))).await.unwrap();
        });
        let (one, same, ()) = futures::join!(first.0, first.1, first.2);
        assert_eq!((one.unwrap(), same.unwrap()), ((2, 7), (2, 7)));

        // Answered, it is asked anew; and so it is past a Remove.
        let begun = Instant::now();
        let later = async {
            let Request::Add { reply: slow, .. } = taken().await else { panic!("not an Add") };
            let removed = async { call::<_, u64>(&conn, "Remove", &(vec![1u64],)).await };
            let again = async {
                let Request::Remove { reply, .. } = taken().await else { panic!("not a Remove") };
                let asked = add("file:///a");
                let answered = async {
                    let Request::Add { reply: anew, .. } = taken().await else { panic!("not an Add") };
                    slow.send(Err(Refused::NoAnswer)).await.unwrap();
                    reply.send(3).await.unwrap();
                    anew.send(Ok((4, 7))).await.unwrap();
                };
                futures::join!(asked, answered).0
            };
            futures::join!(removed, again)
        };
        let (failed, (removed, anew)) = futures::join!(add("file:///a"), later);
        refused(&failed, "Failed");
        assert_eq!((removed.unwrap(), anew.unwrap()), (3, (4, 7)));
        assert!(begun.elapsed() < PATIENCE);

        // Nobody takes them: past what may wait, a call is refused at once.
        let lists = futures::future::join_all((0..=REQUESTS_QUEUED).map(|_| call::<_, (u64, Vec<Listed>)>(&conn, "List", &())));
        let answers = async {
            runtime::sleep(SETTLE * 4).await;
            assert_eq!(calls.len(), REQUESTS_QUEUED);
            while let Ok(call) = calls.try_recv() {
                let Request::List { reply } = call else { panic!("not a List") };
                reply.send((4, Vec::new())).await.unwrap();
            }
        };
        let (lists, ()) = futures::join!(lists, answers);
        let (listed, over): (Vec<_>, Vec<_>) = lists.into_iter().partition(Result::is_ok);
        assert_eq!((listed.len(), over.len()), (REQUESTS_QUEUED, 1));
        refused(&over[0], "LimitsExceeded");
    });
}
