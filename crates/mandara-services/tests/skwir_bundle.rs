//! skwir, Mandara's Files app, end to end against a local mock of GitHub
//! (`MANDARA_UPDATE_API`): the newest final release is found, downloaded,
//! checked against its signed `SHA256SUMS`, installed into the data folder
//! with its update channel removed, its desktop entry, file chooser portal
//! and PATH links pointing at it; an unsigned, badly signed or tampered
//! update is refused and keeps the installed copy; a good one comes as a
//! patch set from the installed version, or as the `.tar.zst` when the set
//! doesn't fit; `skwird stop` runs after each; removed, nothing is left;
//! and switched off, nothing is asked at all.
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
const SERVICE: &str = "[D-BUS Service]\nName=org.freedesktop.impl.portal.desktop.skwir\nExec=/usr/bin/skwir --portal\n";
const PORTAL: &str = "[portal]\nDBusName=org.freedesktop.impl.portal.desktop.skwir\nInterfaces=org.freedesktop.impl.portal.FileChooser;\n";
const PLATFORM: &str = "linux-x86_64";

/// The files of a release shaped like skwir's (one top folder, `usr/`, the
/// channel file, the portal, the search engine): path, content, mode. The
/// program says `version`; `skwird` logs its arguments to `log`.
fn release_files(version: &str, log: &std::path::Path) -> Vec<(&'static str, Vec<u8>, u32)> {
    vec![
        ("usr/bin/skwir", format!("\x7fELF skwir {version}").into_bytes(), 0o755),
        ("usr/bin/skwird", format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display()).into_bytes(), 0o755),
        ("usr/lib/skwir/worker", b"\x7fELF worker".to_vec(), 0o755),
        ("usr/share/skwir/channel", b"tarball\n".to_vec(), 0o644),
        ("usr/share/applications/org.skwir.skwir.desktop", ENTRY.as_bytes().to_vec(), 0o644),
        ("usr/share/icons/hicolor/scalable/apps/org.skwir.skwir.svg", b"<svg/>".to_vec(), 0o644),
        ("usr/share/xdg-desktop-portal/portals/skwir.portal", PORTAL.as_bytes().to_vec(), 0o644),
        ("usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.skwir.service", SERVICE.as_bytes().to_vec(), 0o644),
    ]
}

/// The release's tar (uncompressed).
fn release_tar(version: &str, log: &std::path::Path) -> Vec<u8> {
    let top = format!("skwir-{version}-{PLATFORM}");
    let mut b = tar::Builder::new(Vec::new());
    for (path, data, mode) in release_files(version, log) {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(mode);
        b.append_data(&mut h, format!("{top}/{path}"), data.as_slice()).unwrap();
    }
    for link in ["skwir", "skw"] {
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        h.set_mode(0o777);
        b.append_link(&mut h, format!("{top}/{link}"), "usr/bin/skwir").unwrap();
    }
    b.into_inner().unwrap()
}

fn gz(tar: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(tar).unwrap();
    e.finish().unwrap()
}

/// The patch set from `from` to `to` (a tar: `set.json`, then the data):
/// the program patched, the rest kept, the channel file unchanged.
fn patch_set(from: &str, to: &str, log: &std::path::Path) -> Vec<u8> {
    use mandara_delta::sha256_hex;
    use serde_json::json;
    let (old, new) = (release_files(from, log), release_files(to, log));
    let mut dirs: Vec<String> = Vec::new();
    let mut entries = Vec::new();
    let mut data = Vec::new();
    for ((path, before, _), (_, after, mode)) in old.iter().zip(&new) {
        let parts: Vec<&str> = path.split('/').collect();
        for i in 1..parts.len() {
            let dir = parts[..i].join("/");
            if !dirs.contains(&dir) {
                entries.push(json!({ "kind": "dir", "path": dir, "mode": "755" }));
                dirs.push(dir);
            }
        }
        let source = if before == after {
            json!({ "how": "same", "from": path, "from_sha256": sha256_hex(before) })
        } else {
            let member = format!("data/{}.patch.zst", data.len());
            data.push((member.clone(), mandara_delta::create::diff(before, after).unwrap()));
            json!({ "how": "patch", "from": path, "from_sha256": sha256_hex(before), "data": member })
        };
        entries.push(json!({ "kind": "file", "path": path, "mode": format!("{mode:o}"), "size": after.len(), "sha256": sha256_hex(after), "source": source }));
    }
    for link in ["skwir", "skw"] {
        entries.push(json!({ "kind": "link", "path": link, "target": "usr/bin/skwir" }));
    }
    let set = json!({ "schema": 1, "name": "skwir", "target": PLATFORM, "from": from, "to": to, "entries": entries });
    let mut b = tar::Builder::new(Vec::new());
    for (name, bytes) in std::iter::once(("set.json".to_string(), serde_json::to_vec(&set).unwrap())).chain(data) {
        let mut h = tar::Header::new_gnu();
        h.set_size(bytes.len() as u64);
        h.set_mode(0o644);
        b.append_data(&mut h, name, bytes.as_slice()).unwrap();
    }
    b.into_inner().unwrap()
}

/// skwir's two release keys, made for the test.
struct Signer {
    ed25519: String,
    slh_dsa: slh_dsa::SigningKey<slh_dsa::Sha2_128s>,
}

impl Signer {
    fn new(seed: u8) -> (Signer, skwir::signed::Keys) {
        let (ed25519, public) = mandara_delta::signing::sign::generate().unwrap();
        let slh_dsa = slh_dsa::SigningKey::<slh_dsa::Sha2_128s>::slh_keygen_internal(&[seed; 16], &[seed ^ 1; 16], &[seed ^ 2; 16]);
        let slh_public = AsRef::<slh_dsa::VerifyingKey<slh_dsa::Sha2_128s>>::as_ref(&slh_dsa).to_bytes();
        let keys = skwir::signed::Keys::parse(&format!("ed25519 {public}\nslh-dsa-sha2-128s {}\n", mandara_delta::hex(slh_public.as_slice())));
        (Signer { ed25519, slh_dsa }, keys)
    }

    fn sign(&self, sums: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let slh = self.slh_dsa.try_sign_with_context(sums, &[], None).unwrap();
        (mandara_delta::signing::sign::sign(&self.ed25519, sums).unwrap().into_bytes(), mandara_delta::hex(slh.to_bytes().as_slice()).into_bytes())
    }
}

/// One published release: its tag, whether it's a draft or pre-release,
/// and its assets by name (`SHA256SUMS` lists every other asset unless
/// `sums` is given; the signatures are added unless `signatures` is
/// `None`).
struct Published {
    tag: &'static str,
    draft: bool,
    prerelease: bool,
    assets: Vec<(String, Vec<u8>)>,
    sums: Option<String>,
    signatures: Option<(Vec<u8>, Vec<u8>)>,
}

impl Published {
    fn new(tag: &'static str, assets: Vec<(String, Vec<u8>)>) -> Published {
        Published { tag, draft: false, prerelease: false, assets, sums: None, signatures: None }
    }

    fn sums(&self) -> String {
        self.sums.clone().unwrap_or_else(|| self.assets.iter().map(|(name, bytes)| format!("{}  {name}\n", mandara_delta::sha256_hex(bytes))).collect())
    }

    fn signed_by(mut self, signer: &Signer) -> Published {
        self.signatures = Some(signer.sign(self.sums().as_bytes()));
        self
    }
}

/// A release's assets: the `.tar.gz`, and from 0.10.0's layout the
/// `.tar.zst`, `update.json` and the patch set from `from` (whose program
/// hash is `from_sha256`, the real one unless given).
fn assets(version: &str, log: &std::path::Path, zst: bool, from: Option<(&str, Option<String>)>) -> Vec<(String, Vec<u8>)> {
    let tar = release_tar(version, log);
    let gz_name = skwir::archive_name(version);
    let mut out = vec![(gz_name.clone(), gz(&tar))];
    if !zst {
        return out;
    }
    let zst_name = format!("skwir-{version}-{PLATFORM}.tar.zst");
    out.push((zst_name.clone(), mandara_delta::create::compress(&tar).unwrap()));
    let file = |name: &str, bytes: &[u8]| serde_json::json!({ "file": name, "sha256": mandara_delta::sha256_hex(bytes), "size": bytes.len() });
    let mut patches = Vec::new();
    if let Some((from, from_sha256)) = from {
        let name = format!("skwir-{from}-to-{version}-{PLATFORM}.patch.tar");
        let set = patch_set(from, version, log);
        let program = from_sha256.unwrap_or_else(|| mandara_delta::sha256_hex(format!("\x7fELF skwir {from}").as_bytes()));
        patches.push(serde_json::json!({ "from": from, "from_sha256": program, "file": name, "sha256": mandara_delta::sha256_hex(&set), "size": set.len(), "kind": "tree" }));
        out.push((name, set));
    }
    let manifest = serde_json::json!({
        "schema": 1, "name": "skwir", "version": version,
        "targets": { PLATFORM: { "archive": file(&gz_name, &out[0].1), "archives": [file(&zst_name, &out[1].1), file(&gz_name, &out[0].1)], "patches": patches } },
    });
    out.push(("update.json".into(), serde_json::to_vec(&manifest).unwrap()));
    out
}

/// Publishes the release list.
fn publish(routes: &Routes, base: &str, releases: &[Published]) {
    let mut r = routes.lock().unwrap();
    r.clear();
    let mut list = Vec::new();
    for p in releases {
        let tag = p.tag;
        let mut files: Vec<(String, Vec<u8>)> = p.assets.clone();
        files.push(("SHA256SUMS".into(), p.sums().into_bytes()));
        if let Some((ed25519, slh_dsa)) = &p.signatures {
            files.push((skwir::signed::ED25519_SIG.into(), ed25519.clone()));
            files.push((skwir::signed::SLH_DSA_SIG.into(), slh_dsa.clone()));
        }
        let assets: Vec<_> = files.iter().map(|(name, bytes)| serde_json::json!({ "name": name, "browser_download_url": format!("{base}/dl/{tag}/{name}"), "size": bytes.len() })).collect();
        for (name, bytes) in files {
            r.insert(format!("/dl/{tag}/{name}"), bytes);
        }
        list.push(serde_json::json!({ "tag_name": tag, "html_url": format!("{base}/notes/{tag}"), "draft": p.draft, "prerelease": p.prerelease, "assets": assets }));
    }
    r.insert(format!("/repos/{}/releases", skwir::REPO), serde_json::to_vec(&list).unwrap());
}

fn quiet(_: su::Progress) {}

#[test]
fn skwir_installs_verifies_updates_and_stops_when_switched_off() {
    let root = tempfile::tempdir().unwrap();
    let log = root.path().join("skwird.log");
    let routes: Routes = Arc::default();
    let hits = Arc::new(AtomicUsize::new(0));
    let base = start_mock(routes.clone(), hits.clone());
    // SAFETY: set before any other thread reads them (the mock server never
    // reads the environment).
    unsafe {
        for (var, dir) in [("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"), ("XDG_CONFIG_HOME", "config"), ("XDG_BIN_HOME", "bin"), ("XDG_CONFIG_DIRS", "xdg"), ("XDG_DATA_DIRS", "share")] {
            std::env::set_var(var, root.path().join(dir));
        }
        std::env::set_var("XDG_CURRENT_DESKTOP", "mandara-test");
        std::env::set_var(su::API_ENV, &base);
    }
    let (signer, keys) = Signer::new(5);
    skwir::trust_keys_for_tests(keys);
    mandara_services::offline::set(false);
    let layout = skwir::Layout::current();
    assert!(layout.dir.starts_with(root.path()) && layout.dir.ends_with("mandara/apps/skwir"));
    assert_eq!(layout.bin_home, root.path().join("bin"));
    // What `skwir::status` says for a home-folder Mandara without another
    // skwir (the real one asks this machine).
    let home = |installed: Option<String>| skwir::Status { installed, blocked: None };
    let installed_program = || std::fs::read(layout.binary()).unwrap();
    let stops = || std::fs::read_to_string(&log).unwrap_or_default().lines().count();

    // ── The newest final release, installed ────────────────────────────────
    let draft = Published { draft: true, ..Published::new("v3.0.0", assets("3.0.0", &log, false, None)) }.signed_by(&signer);
    let rc = Published { prerelease: true, ..Published::new("v2.0.0-rc.1", assets("2.0.0-rc.1", &log, false, None)) }.signed_by(&signer);
    let v100 = Published::new("v1.0.0", assets("1.0.0", &log, false, None)).signed_by(&signer);
    let v100_size = v100.assets[0].1.len() as u64;
    publish(&routes, &base, &[draft, rc, v100]);
    let update = skwir::check(&home(None), true, Duration::ZERO).unwrap().unwrap();
    assert_eq!(update.release.version, "1.0.0", "drafts and pre-releases are never installed");
    assert!(update.available && update.installed.is_none());
    let report = skwir::apply(&update, &layout, &quiet).unwrap();
    assert_eq!((report.version.as_str(), report.downloaded, report.method), ("1.0.0", v100_size, su::Method::Full));
    assert_eq!(layout.installed().as_deref(), Some("1.0.0"));
    assert_eq!(installed_program(), b"\x7fELF skwir 1.0.0");
    assert!(!layout.dir.join("usr/share/skwir/channel").exists(), "skwir never updates itself");
    let data = root.path().join("data");
    let entry = std::fs::read_to_string(data.join("applications/org.skwir.skwir.desktop")).unwrap();
    assert!(entry.contains(&format!("Exec={} %f", layout.binary().display())), "{entry}");
    assert!(data.join("icons/hicolor/scalable/apps/org.skwir.skwir.svg").is_file());
    // The file chooser, from the next login, and skwir on PATH.
    let service = std::fs::read_to_string(data.join("dbus-1/services/org.freedesktop.impl.portal.desktop.skwir.service")).unwrap();
    assert!(service.contains(&format!("\nExec={} --portal\n", layout.binary().display())), "{service}");
    assert!(std::fs::read_to_string(data.join("xdg-desktop-portal/portals/skwir.portal")).unwrap().ends_with(PORTAL));
    let chooser = root.path().join("config/xdg-desktop-portal/mandara-test-portals.conf");
    assert!(std::fs::read_to_string(&chooser).unwrap().contains("\norg.freedesktop.impl.portal.FileChooser=skwir\n"));
    for name in ["skwir", "skw"] {
        assert_eq!(std::fs::read_link(root.path().join("bin").join(name)).unwrap(), layout.dir.join(name));
    }
    assert_eq!(stops(), 1, "skwird stop ran once");

    // ── Unsigned, badly signed or tampered: refused, the copy stays ────────
    let v101 = assets("1.0.1", &log, true, Some(("1.0.0", None)));
    let (stranger, _) = Signer::new(9);
    let refused = [
        (Published::new("v1.0.1", v101.clone()), "isn't signed"),
        (Published { signatures: Some((signer.sign(b"other").0, signer.sign(b"other").1)), ..Published::new("v1.0.1", v101.clone()) }, "doesn't match skwir's release key"),
        (Published::new("v1.0.1", v101.clone()).signed_by(&stranger), "doesn't match skwir's release key"),
        (Published { signatures: Some((signer.sign(Published::new("", v101.clone()).sums().as_bytes()).0, stranger.sign(Published::new("", v101.clone()).sums().as_bytes()).1)), ..Published::new("v1.0.1", v101.clone()) }, "doesn't match skwir's release key"),
        (Published { sums: Some(v101.iter().map(|(name, _)| format!("{}  {name}\n", "0".repeat(64))).collect()), ..Published::new("v1.0.1", v101.clone()) }.signed_by(&signer), "doesn't match"),
    ];
    for (release, error) in refused {
        publish(&routes, &base, &[release]);
        let update = skwir::check(&home(layout.installed()), true, Duration::ZERO).unwrap().unwrap();
        assert!(update.available && update.installed.as_deref() == Some("1.0.0"));
        let got = skwir::apply(&update, &layout, &quiet).unwrap_err();
        assert!(got.contains(error), "{got}");
        assert_eq!((layout.installed().as_deref(), installed_program()), (Some("1.0.0"), b"\x7fELF skwir 1.0.0".to_vec()));
    }
    let leftovers: Vec<_> = std::fs::read_dir(layout.dir.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).filter(|n| n != "skwir" && n != ".skwir.lock").collect();
    assert!(leftovers.is_empty(), "the download and staging folders are cleaned up: {leftovers:?}");
    assert_eq!(stops(), 1);

    // ── Signed: the patch set from the installed version ───────────────────
    let release = Published::new("v1.0.1", v101.clone()).signed_by(&signer);
    let set_size = v101.iter().find(|(name, _)| name.ends_with(".patch.tar")).unwrap().1.len() as u64;
    publish(&routes, &base, &[release]);
    let update = skwir::check(&home(layout.installed()), true, Duration::ZERO).unwrap().unwrap();
    assert_eq!(update.download_size(), set_size);
    let report = skwir::apply(&update, &layout, &quiet).unwrap();
    assert_eq!((report.method, report.downloaded, report.fallback.as_deref()), (su::Method::Delta, set_size, None));
    assert_eq!((layout.installed().as_deref(), installed_program()), (Some("1.0.1"), b"\x7fELF skwir 1.0.1".to_vec()));
    assert!(!layout.dir.join("usr/share/skwir/channel").exists());
    assert_eq!(std::fs::read_link(layout.dir.join("skw")).unwrap(), std::path::PathBuf::from("usr/bin/skwir"));
    assert_eq!(stops(), 2);
    let update = skwir::check(&home(layout.installed()), false, Duration::from_secs(3600)).unwrap().unwrap();
    assert!(!update.available, "up to date");

    // ── A set that doesn't fit the installed program: the .tar.zst ─────────
    let v102 = assets("1.0.2", &log, true, Some(("1.0.1", Some("ab".repeat(32)))));
    let zst_size = v102.iter().find(|(name, _)| name.ends_with(".tar.zst")).unwrap().1.len() as u64;
    publish(&routes, &base, &[Published::new("v1.0.2", v102).signed_by(&signer)]);
    let update = skwir::check(&home(layout.installed()), true, Duration::ZERO).unwrap().unwrap();
    let report = skwir::apply(&update, &layout, &quiet).unwrap();
    assert_eq!((report.method, report.downloaded), (su::Method::Full, zst_size));
    assert!(report.fallback.is_some_and(|why| why.contains("isn't skwir 1.0.1's")));
    assert_eq!((layout.installed().as_deref(), installed_program()), (Some("1.0.2"), b"\x7fELF skwir 1.0.2".to_vec()));
    assert_eq!(stops(), 3);

    // ── The .tar.zst gone and the set not fitting: the .tar.gz ─────────────
    let v103 = assets("1.0.3", &log, true, Some(("1.0.2", Some("cd".repeat(32)))));
    let gz_size = v103[0].1.len() as u64;
    publish(&routes, &base, &[Published::new("v1.0.3", v103).signed_by(&signer)]);
    routes.lock().unwrap().remove("/dl/v1.0.3/skwir-1.0.3-linux-x86_64.tar.zst");
    let update = skwir::check(&home(layout.installed()), true, Duration::ZERO).unwrap().unwrap();
    let report = skwir::apply(&update, &layout, &quiet).unwrap();
    assert_eq!(report.method, su::Method::Full);
    assert!(report.downloaded >= gz_size, "{} < {gz_size}", report.downloaded);
    let why = report.fallback.unwrap();
    assert!(why.contains("isn't skwir 1.0.2's") && why.contains(';'), "both reasons: {why}");
    assert_eq!((layout.installed().as_deref(), installed_program()), (Some("1.0.3"), b"\x7fELF skwir 1.0.3".to_vec()));
    assert_eq!(stops(), 4);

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
    assert!(!layout.dir.exists() && !data.join("applications/org.skwir.skwir.desktop").exists());
    assert!(!data.join("xdg-desktop-portal/portals/skwir.portal").exists(), "a leftover portal would leave Flatpak apps without a file dialog");
    assert!(!data.join("dbus-1/services/org.freedesktop.impl.portal.desktop.skwir.service").exists() && !chooser.exists());
    assert!(std::fs::symlink_metadata(root.path().join("bin/skwir")).is_err() && std::fs::symlink_metadata(root.path().join("bin/skw")).is_err());
    assert_eq!(stops(), 5, "and once more on removal");
}
