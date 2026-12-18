//! skwir, Mandara's Files app, end to end against a local mock of GitHub
//! (`MANDARA_UPDATE_API`): the newest final release is found, downloaded,
//! checked against its `SHA256SUMS`, installed into the data folder with
//! its update channel removed and its desktop entry pointing at it; a
//! tampered update is refused and keeps the installed copy; a good one
//! replaces it; and switched off, nothing is asked at all.
//!
//! One test function: it sets process-wide environment variables.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mandara_services::self_update::{self as su, skwir};

type Routes = Arc<Mutex<HashMap<String, Vec<u8>>>>;

fn serve(stream: TcpStream, routes: &Routes, hits: &AtomicUsize) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).map_or(true, |n| n == 0) || line == "\r\n" {
            break;
        }
    }
    hits.fetch_add(1, Ordering::SeqCst);
    let target = request_line.split_whitespace().nth(1).unwrap_or("/").to_string();
    let body = routes.lock().unwrap().get(target.split('?').next().unwrap_or_default()).cloned();
    let (status, body) = match body {
        Some(b) => ("200 OK", b),
        None => ("404 Not Found", br#"{"message":"Not Found"}"#.to_vec()),
    };
    let mut out = stream;
    let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = out.write_all(head.as_bytes()).and_then(|_| out.write_all(&body)).and_then(|_| out.flush());
    let _ = reader.read(&mut [0u8; 1]);
}

fn start_mock(routes: Routes, hits: Arc<AtomicUsize>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve(stream, &routes, &hits);
        }
    });
    base
}

const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=skwir\nExec=skwir %f\nIcon=org.skwir.skwir\nMimeType=inode/directory;\n";

/// A tarball shaped like skwir's release (one top folder, `usr/`, the
/// channel file, the convenience link) whose program says `version`.
fn release_tarball(version: &str) -> Vec<u8> {
    let top = format!("skwir-{version}-linux-x86_64");
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut file = |path: &str, data: &[u8], mode: u32| {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(mode);
        b.append_data(&mut h, format!("{top}/{path}"), data).unwrap();
    };
    file("usr/bin/skwir", format!("\x7fELF skwir {version}").as_bytes(), 0o755);
    file("usr/lib/skwir/worker", b"\x7fELF worker", 0o755);
    file("usr/share/skwir/channel", b"tarball\n", 0o644);
    file("usr/share/applications/org.skwir.skwir.desktop", ENTRY.as_bytes(), 0o644);
    file("usr/share/icons/hicolor/scalable/apps/org.skwir.skwir.svg", b"<svg/>", 0o644);
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Symlink);
    h.set_size(0);
    h.set_mode(0o777);
    b.append_link(&mut h, format!("{top}/skwir"), "usr/bin/skwir").unwrap();
    b.into_inner().unwrap().finish().unwrap()
}

/// Publishes the release list: `releases` as (tag, draft, prerelease,
/// tarball, the SHA256SUMS it lists).
fn publish(routes: &Routes, base: &str, releases: &[(&str, bool, bool, Vec<u8>, String)]) {
    let mut r = routes.lock().unwrap();
    let mut list = Vec::new();
    for (tag, draft, prerelease, tarball, sums) in releases {
        let name = skwir::archive_name(tag);
        r.insert(format!("/dl/{tag}/{name}"), tarball.clone());
        r.insert(format!("/dl/{tag}/SHA256SUMS"), sums.clone().into_bytes());
        list.push(serde_json::json!({
            "tag_name": tag,
            "html_url": format!("{base}/notes/{tag}"),
            "draft": draft,
            "prerelease": prerelease,
            "assets": [
                { "name": name, "browser_download_url": format!("{base}/dl/{tag}/{name}"), "size": tarball.len() },
                { "name": "SHA256SUMS", "browser_download_url": format!("{base}/dl/{tag}/SHA256SUMS"), "size": sums.len() },
            ],
        }));
    }
    r.insert(format!("/repos/{}/releases", skwir::REPO), serde_json::to_vec(&list).unwrap());
}

fn sums_for(tag: &str, bytes: &[u8]) -> String {
    format!("{}  {}\n", mandara_delta::sha256_hex(bytes), skwir::archive_name(tag))
}

fn quiet(_: su::Progress) {}

#[test]
fn skwir_installs_verifies_updates_and_stops_when_switched_off() {
    let root = tempfile::tempdir().unwrap();
    let routes: Routes = Arc::default();
    let hits = Arc::new(AtomicUsize::new(0));
    let base = start_mock(routes.clone(), hits.clone());
    // SAFETY: set before any other thread reads them (the mock server never
    // reads the environment).
    unsafe {
        std::env::set_var("XDG_DATA_HOME", root.path().join("data"));
        std::env::set_var("XDG_CACHE_HOME", root.path().join("cache"));
        std::env::set_var("XDG_CONFIG_HOME", root.path().join("config"));
        std::env::set_var(su::API_ENV, &base);
    }
    mandara_services::offline::set(false);
    let layout = skwir::Layout::current();
    assert!(layout.dir.starts_with(root.path()) && layout.dir.ends_with("mandara/apps/skwir"));
    // What `skwir::status` says for a home-folder Mandara without another
    // skwir (the real one asks this machine).
    let home = |installed: Option<String>| skwir::Status { installed, blocked: None };

    // ── The newest final release, installed ────────────────────────────────
    let v100 = release_tarball("1.0.0");
    let draft = release_tarball("3.0.0");
    let rc = release_tarball("2.0.0-rc.1");
    publish(&routes, &base, &[("v3.0.0", true, false, draft.clone(), sums_for("v3.0.0", &draft)), ("v2.0.0-rc.1", false, true, rc.clone(), sums_for("v2.0.0-rc.1", &rc)), ("v1.0.0", false, false, v100.clone(), sums_for("v1.0.0", &v100))]);
    let update = skwir::check(&home(None), true, Duration::ZERO).unwrap().unwrap();
    assert_eq!(update.release.version, "1.0.0", "drafts and pre-releases are never installed");
    assert!(update.available && update.installed.is_none());
    let report = skwir::apply(&update, &layout, &quiet).unwrap();
    assert_eq!((report.version.as_str(), report.downloaded), ("1.0.0", v100.len() as u64));
    assert_eq!(layout.installed().as_deref(), Some("1.0.0"));
    assert_eq!(std::fs::read(layout.binary()).unwrap(), b"\x7fELF skwir 1.0.0");
    assert!(!layout.dir.join("usr/share/skwir/channel").exists(), "skwir never updates itself");
    let entry = std::fs::read_to_string(root.path().join("data/applications/org.skwir.skwir.desktop")).unwrap();
    assert!(entry.contains(&format!("Exec={} %f", layout.binary().display())), "{entry}");
    assert!(root.path().join("data/icons/hicolor/scalable/apps/org.skwir.skwir.svg").is_file());

    // ── A tampered update is refused, and the installed copy stays ─────────
    let v101 = release_tarball("1.0.1");
    publish(&routes, &base, &[("v1.0.1", false, false, v101.clone(), sums_for("v1.0.1", b"what was really published")), ("v1.0.0", false, false, v100.clone(), sums_for("v1.0.0", &v100))]);
    let update = skwir::check(&home(layout.installed()), true, Duration::ZERO).unwrap().unwrap();
    assert!(update.available && update.installed.as_deref() == Some("1.0.0"));
    let error = skwir::apply(&update, &layout, &quiet).unwrap_err();
    assert!(error.contains("doesn't match"), "{error}");
    assert_eq!(layout.installed().as_deref(), Some("1.0.0"));
    assert_eq!(std::fs::read(layout.binary()).unwrap(), b"\x7fELF skwir 1.0.0");
    let leftovers: Vec<_> = std::fs::read_dir(layout.dir.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).filter(|n| n != "skwir" && n != ".skwir.lock").collect();
    assert!(leftovers.is_empty(), "the download and staging folders are cleaned up: {leftovers:?}");

    // ── A good update replaces it ─────────────────────────────────────────
    publish(&routes, &base, &[("v1.0.1", false, false, v101.clone(), sums_for("v1.0.1", &v101))]);
    let update = skwir::check(&home(layout.installed()), true, Duration::ZERO).unwrap().unwrap();
    skwir::apply(&update, &layout, &quiet).unwrap();
    assert_eq!(layout.installed().as_deref(), Some("1.0.1"));
    assert_eq!(std::fs::read(layout.binary()).unwrap(), b"\x7fELF skwir 1.0.1");
    let update = skwir::check(&home(layout.installed()), false, Duration::from_secs(3600)).unwrap().unwrap();
    assert!(!update.available, "up to date");

    // ── Switched off, packaged or left to another skwir: no request ────────
    let before = hits.load(Ordering::SeqCst);
    assert_eq!(skwir::status(false).blocked, Some(skwir::Blocked::Off));
    for blocked in [skwir::Blocked::Off, skwir::Blocked::Packaged("pacman".into()), skwir::Blocked::System("/usr/bin/skwir".into())] {
        assert_eq!(skwir::check(&skwir::Status { installed: layout.installed(), blocked: Some(blocked) }, true, Duration::ZERO), Ok(None));
    }
    assert_eq!(hits.load(Ordering::SeqCst), before, "no request was made");
    // Switching off never removes the copy: only an explicit removal does.
    assert!(layout.binary().is_file());
    skwir::remove(&layout).unwrap();
    assert!(!layout.dir.exists() && !root.path().join("data/applications/org.skwir.skwir.desktop").exists());
}
