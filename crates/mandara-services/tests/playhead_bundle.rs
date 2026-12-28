//! Playhead, Mandara's Music app, end to end against a local mock of
//! GitHub (`MANDARA_UPDATE_API`): the newest final release with checksums
//! is found, downloaded, checked, installed into the data folder and listed
//! in the app menu; a tampered update is refused and keeps the installed
//! copy; a good one replaces it; removed, nothing of Mandara's is left; and
//! switched off, nothing is asked at all.
//!
//! One test function: it sets process-wide environment variables.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod common;

use common::{Routes, start_mock};
use mandara_services::self_update::bundled::{Blocked, Status, Update};
use mandara_services::self_update::{Progress, playhead, tarball};

/// A tarball shaped like Playhead's: one top folder, the program, the icon.
fn tarball(version: &str) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let top = format!("Playhead-{version}-linux-x64");
    for (name, body, mode) in [("Playhead", format!("\x7fELF Playhead {version}").into_bytes(), 0o755), ("playhead-icon.png", b"png".to_vec(), 0o644)] {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(mode);
        h.set_cksum();
        b.append_data(&mut h, format!("{top}/{name}"), body.as_slice()).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

/// Publishes `versions` (each with the bytes its `SHA256SUMS` lists, or
/// none), newest last.
fn publish(routes: &Routes, base: &str, versions: &[(&str, Option<&[u8]>)]) {
    let archive = playhead::archive_name("");
    let mut r = routes.lock().unwrap();
    let mut list = Vec::new();
    for (version, listed) in versions {
        let bytes = tarball(version);
        let url = |file: &str| format!("{base}/dl/{version}/{file}");
        let mut assets = vec![serde_json::json!({ "name": archive, "browser_download_url": url(&archive), "size": bytes.len() })];
        if let Some(listed) = listed {
            assets.push(serde_json::json!({ "name": "SHA256SUMS", "browser_download_url": url("SHA256SUMS"), "size": 1 }));
            r.insert(format!("/dl/{version}/SHA256SUMS"), format!("{}  {archive}\n", mandara_delta::sha256_hex(listed)).into_bytes());
        }
        r.insert(format!("/dl/{version}/{archive}"), bytes);
        list.insert(0, serde_json::json!({ "tag_name": format!("v{version}"), "html_url": "", "draft": false, "prerelease": false, "assets": assets }));
    }
    r.insert(format!("/repos/{}/releases", playhead::REPO), serde_json::to_vec(&list).unwrap());
}

#[test]
fn playhead_is_installed_updated_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (routes, hits): (Routes, _) = (Arc::new(Mutex::new(HashMap::new())), Arc::new(AtomicUsize::new(0)));
    let base = start_mock(routes.clone(), hits.clone());
    // SAFETY: the only test of this process, before any thread reads them.
    unsafe {
        for (key, value) in [("HOME", ""), ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache"), ("XDG_CONFIG_HOME", "config")] {
            std::env::set_var(key, dir.path().join(value));
        }
        std::env::set_var("MANDARA_UPDATE_API", &base);
    }
    let layout = tarball::Layout::current(&playhead::PLAYHEAD);
    assert!(layout.dir.starts_with(dir.path()), "{}", layout.dir.display());
    let quiet = |_: Progress| {};
    let home = || Status { installed: layout.installed(), blocked: None };
    let check = || playhead::PLAYHEAD.app.check(&home(), true, Duration::ZERO);

    // Without checksums there is nothing to install.
    publish(&routes, &base, &[("1.0.6", None)]);
    assert!(check().is_err());

    publish(&routes, &base, &[("1.0.6", None), ("1.0.7", Some(&tarball("1.0.7")))]);
    let update = check().unwrap().unwrap();
    assert!(update.available && update.release.version == "1.0.7");
    let report = tarball::apply(&update, &layout, &quiet).unwrap();
    assert_eq!((report.version.as_str(), report.incomplete), ("1.0.7", None));
    assert_eq!(layout.installed().as_deref(), Some("1.0.7"));
    let program = || std::fs::read_to_string(layout.binary()).unwrap();
    assert_eq!(program(), "\x7fELF Playhead 1.0.7");
    let entry = layout.data_home.join("applications/playhead.desktop");
    assert!(std::fs::read_to_string(&entry).unwrap().contains(layout.binary().to_str().unwrap()));
    let icon = layout.data_home.join("icons/hicolor/512x512/apps/playhead.png");
    assert!(icon.is_file());
    assert!(!check().unwrap().unwrap().available, "up to date");

    // Not what its SHA256SUMS says: refused, and the copy stays.
    publish(&routes, &base, &[("1.0.7", Some(&tarball("1.0.7"))), ("1.0.8", Some(b"something else"))]);
    let update = check().unwrap().unwrap();
    assert!(tarball::apply(&update, &layout, &quiet).unwrap_err().contains("Playhead's SHA256SUMS"));
    assert_eq!((layout.installed().as_deref(), program().as_str()), (Some("1.0.7"), "\x7fELF Playhead 1.0.7"));

    publish(&routes, &base, &[("1.0.8", Some(&tarball("1.0.8")))]);
    tarball::apply(&check().unwrap().unwrap(), &layout, &quiet).unwrap();
    assert_eq!((layout.installed().as_deref(), program().as_str()), (Some("1.0.8"), "\x7fELF Playhead 1.0.8"));

    // Switched off, or yours: not one request.
    let asked = hits.load(Ordering::SeqCst);
    assert_eq!(playhead::status(false).blocked, Some(Blocked::Off));
    for blocked in [Blocked::Off, Blocked::System("/usr/bin/playhead".into())] {
        assert_eq!(playhead::PLAYHEAD.app.check(&Status { installed: layout.installed(), blocked: Some(blocked) }, true, Duration::ZERO), Ok(None));
    }
    assert_eq!(hits.load(Ordering::SeqCst), asked);

    tarball::remove(&layout).unwrap();
    assert!(!layout.dir.exists() && !entry.exists() && !icon.exists());
    let left: Vec<_> = std::fs::read_dir(layout.dir.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(left, [playhead::PLAYHEAD.app.lock_file], "no work folder stays");

    // An answer from before the removal doesn't bring it back.
    let stale = Update { installed: Some("1.0.8".into()), available: true, ..update };
    let asked = hits.load(Ordering::SeqCst);
    assert!(tarball::apply(&stale, &layout, &quiet).is_err() && !layout.dir.exists());
    assert_eq!(hits.load(Ordering::SeqCst), asked);
}
