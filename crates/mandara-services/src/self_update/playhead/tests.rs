//! Playhead's own rules, offline: which releases count, whose the desktop
//! entry is, and what is respected. What it shares with skwir (checksums,
//! extraction, the swap, the lock) is covered by skwir's tests.

use std::path::{Path, PathBuf};

use super::super::bundled::{PREVIOUS, Update, secure};
use super::super::tarball::*;
use super::*;

fn layout(dir: &Path) -> Layout {
    Layout::under(&PLAYHEAD, &dir.join("data"))
}

/// A folder as an installed release leaves it.
fn installed(l: &Layout) {
    std::fs::create_dir_all(&l.dir).unwrap();
    std::fs::write(l.binary(), b"\x7fELF Playhead").unwrap();
    std::fs::write(l.dir.join(TARBALL_ICON), b"png").unwrap();
    std::fs::write(l.dir.join(PLAYHEAD.app.source_file), format!("{REPO}\nv1.0.7\n")).unwrap();
}

#[test]
fn only_a_final_release_with_checksums_counts() {
    let release = |tag: &str, prerelease: bool, assets: &[&str]| {
        let assets: Vec<_> = assets.iter().map(|name| serde_json::json!({ "name": name, "browser_download_url": format!("https://example.invalid/{tag}/{name}"), "size": 7 })).collect();
        serde_json::json!({ "tag_name": tag, "html_url": "", "draft": false, "prerelease": prerelease, "assets": assets })
    };
    let archive = archive_name("");
    let pick = |list: Vec<serde_json::Value>| pick_release(&serde_json::to_vec(&list).unwrap()).unwrap();
    // 1.0.6 as it was published: no checksums.
    let plain = release("v1.0.6", false, &[&archive, "Playhead-linux-amd64.deb"]);
    assert_eq!(pick(vec![plain.clone()]), None);
    let list = vec![release("v1.1.0-beta.1", true, &[&archive, "SHA256SUMS"]), release("v1.0.8", false, &["SHA256SUMS", "Playhead-mac-arm64.dmg"]), release("v1.0.7", false, &[&archive, "SHA256SUMS"]), plain];
    let picked = pick(list).unwrap();
    assert_eq!((picked.version.as_str(), picked.archive.file.as_str()), ("1.0.7", archive.as_str()));
    assert!(picked.sums_url.ends_with("/v1.0.7/SHA256SUMS"));
}

#[test]
fn the_entry_belongs_to_the_copy_it_starts() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    installed(&l);
    install_entry(&l).unwrap();
    let text = std::fs::read_to_string(l.entry()).unwrap();
    assert!(text.contains(&format!("\nExec=env PLAYHEAD_BUNDLED=1 \"{}\" %U\n", l.binary().display())), "{text}");
    assert_eq!(starts(&l.entry(), &l.binary()).unwrap(), Starts::Ours);
    assert_eq!(std::fs::read(l.icon()).unwrap(), b"png");
    // So does the entry Playhead writes over it on its first launch.
    std::fs::write(l.entry(), text.replace("env PLAYHEAD_BUNDLED=1 ", "")).unwrap();
    assert_eq!(starts(&l.entry(), &l.binary()).unwrap(), Starts::Ours);
    // Another program whose path only begins the same isn't it.
    std::fs::write(l.dir.join("Play"), b"x").unwrap();
    assert_eq!(starts(&l.entry(), &l.dir.join("Play")).unwrap(), Starts::Another);
    // The same copy through another path to your home is still Mandara's.
    let link = dir.path().join("var-home");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    assert_eq!(starts(&l.entry(), &layout(&link).binary()).unwrap(), Starts::Ours);

    // An AppImage of yours writes the entry for itself: yours from then on.
    let image = dir.path().join("Playhead.AppImage");
    std::fs::write(&image, b"x").unwrap();
    let yours = entry(&quoted(&image).unwrap());
    std::fs::write(l.entry(), &yours).unwrap();
    install_entry(&l).unwrap();
    assert_eq!(std::fs::read_to_string(l.entry()).unwrap(), yours);
    remove(&l).unwrap();
    assert_eq!(std::fs::read_to_string(l.entry()).unwrap(), yours, "removing Mandara's copy leaves it");
    assert!(l.icon().is_file() && !l.dir.exists());
}

#[test]
fn variables_before_the_program_are_not_the_program() {
    for (exec, program) in [("env A=1 B= \"/x y/P\" %U", "\"/x y/P\" %U"), ("env /opt/a=b/P", "/opt/a=b/P"), ("\"/x/env A=1\"", "\"/x/env A=1\""), ("env A=1", "A=1"), ("env --split-string=ls \"/x/P\" %U", "--split-string=ls \"/x/P\" %U"), ("env A=/lib/a.so /x/P", "/x/P")] {
        assert_eq!(without_env(exec), program);
    }
}

#[test]
fn paths_are_quoted_as_playhead_quotes_them() {
    assert_eq!(quoted(Path::new("/home/u/a b/Playhead")).unwrap(), "\"/home/u/a b/Playhead\"");
    assert_eq!(quoted(Path::new("/x/$h`\"%")).unwrap(), r#""/x/\\$h\\`\\"%%""#);
    assert_eq!(quoted(Path::new("/x/a\\b")).unwrap(), r#""/x/a\\\\b""#);
    assert_eq!(quoted(Path::new("/x/\n")), None);
}

#[test]
fn a_playhead_already_installed_is_respected() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let none: [PathBuf; 0] = [];
    let nowhere = std::ffi::OsStr::new("/nonexistent");
    if mandara_install::host::find_program(PACKAGED_PROGRAM, Some(nowhere)).is_some() {
        return;
    }
    assert_eq!(other_copy(&l, Some(nowhere), &none), None);
    installed(&l);
    install_entry(&l).unwrap();
    assert_eq!(other_copy(&l, Some(nowhere), &none), None, "Mandara's own copy is no other");
    let system = dir.path().join("share");
    std::fs::create_dir_all(system.join("applications")).unwrap();
    std::fs::write(system.join("applications").join(DESKTOP_ENTRY), entry("/usr/bin/playhead")).unwrap();
    assert_eq!(other_copy(&l, Some(nowhere), std::slice::from_ref(&system)), Some(system.join("applications").join(DESKTOP_ENTRY)), "the .deb's");
    let image = dir.path().join("Playhead.AppImage");
    std::fs::write(&image, b"x").unwrap();
    std::fs::write(l.entry(), entry(&quoted(&image).unwrap())).unwrap();
    assert_eq!(other_copy(&l, Some(nowhere), &none), Some(l.entry()));
    // Deleted since, its entry stands in nobody's way and is replaced.
    std::fs::remove_file(&image).unwrap();
    assert_eq!(other_copy(&l, Some(nowhere), &none), None);
    install_entry(&l).unwrap();
    assert_eq!(starts(&l.entry(), &l.binary()).unwrap(), Starts::Ours);
    // A command without a path is taken at its word.
    std::fs::write(l.entry(), entry("my-playhead")).unwrap();
    assert_eq!(other_copy(&l, Some(nowhere), &none), Some(l.entry()));
}

#[test]
fn an_escaped_program_path_is_still_the_same_copy() {
    // What Playhead's own quoting writes comes back as it was.
    for path in ["/home/u/a b/Playhead", "/x/$h`\"%", "/x/a\\b", "/x/100%/$HOME"] {
        assert_eq!(first_word(&format!("{} %U", quoted(Path::new(path)).unwrap())).as_deref(), Some(path));
    }
    assert_eq!(first_word("/opt/a%%b --x").as_deref(), Some("/opt/a%b"));
    for unclear in ["\"/x/y", "/x/%f", "/x\\\\y", "/x\"y"] {
        assert_eq!(first_word(unclear), None, "{unclear}");
    }
    // Reached through another path with `$` and `%` in it.
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("100% $home");
    std::fs::create_dir(&home).unwrap();
    let l = layout(&home);
    installed(&l);
    install_entry(&l).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&home, &link).unwrap();
    assert_eq!(starts(&l.entry(), &layout(&link).binary()).unwrap(), Starts::Ours);
    remove(&layout(&link)).unwrap();
    assert!(!l.entry().exists() && !l.dir.exists());
}

/// `version`, offered to a copy that was `had` at the check.
fn offered(version: &str, had: Option<&str>) -> Update {
    let release = Release { tag: format!("v{version}"), version: version.into(), sums_url: "https://example.invalid/SHA256SUMS".into(), ..Default::default() };
    Update { installed: had.map(str::to_string), release, available: true, checked_at: 0 }
}

#[test]
fn only_mandaras_own_copy_is_replaced_or_removed() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    // A folder of yours at that place: no marker, or another project's.
    std::fs::create_dir_all(&l.dir).unwrap();
    std::fs::write(l.dir.join("notes.txt"), b"mine").unwrap();
    for marker in [None, Some("someone/else\nv1.0.7\n")] {
        if let Some(text) = marker {
            std::fs::write(l.dir.join(PLAYHEAD.app.source_file), text).unwrap();
        }
        assert!(apply(&offered("1.0.8", None), &l, &|_| {}).unwrap_err().contains("didn't put there"));
        assert!(remove(&l).unwrap_err().contains("hasn't installed"));
        assert_eq!(std::fs::read(l.dir.join("notes.txt")).unwrap(), b"mine");
    }
}

#[test]
fn an_answer_from_before_the_copy_changed_installs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let stale = |had| apply(&offered("1.0.8", had), &l, &|_| {}).unwrap_err();
    // Removed elsewhere since the check: not brought back.
    assert!(stale(Some("1.0.7")).contains("changed since"));
    installed(&l);
    // Installed, or updated, elsewhere.
    assert!(stale(None).contains("changed since") && stale(Some("1.0.6")).contains("changed since"));
    assert_eq!(l.installed().as_deref(), Some("1.0.7"));
}

#[test]
fn a_swap_cut_short_gives_the_copy_back() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let aside = |prefix: &str| {
        installed(&l);
        let work = l.parent().join(format!("{prefix}a1B2c3"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::rename(&l.dir, work.join(PREVIOUS)).unwrap();
        work
    };
    // Killed between the two renames: back when the next run starts.
    let work = aside(PLAYHEAD.app.work_prefixes[0]);
    repair(&l).unwrap();
    assert_eq!(l.installed().as_deref(), Some("1.0.7"));
    assert!(l.binary().is_file() && !work.exists());
    // One you removed stays removed.
    let work = aside(PLAYHEAD.app.work_prefixes[2]);
    repair(&l).unwrap();
    assert!(!l.dir.exists() && !work.exists());
}

#[test]
fn an_entry_that_cannot_be_read_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    installed(&l);
    std::fs::create_dir_all(l.entry()).unwrap();
    let warning = repair(&l).unwrap().unwrap();
    assert!(warning.contains(DESKTOP_ENTRY) && warning.contains("mandara update playhead apply"), "{warning}");
}

#[test]
fn unsigned_checksums_only_come_over_https() {
    for url in ["https://api.github.com", "http://127.0.0.1:8791", "http://localhost:80/x", "http://[::1]:9/x"] {
        assert_eq!(secure(url), Ok(()), "{url}");
    }
    for url in ["http://example.invalid", "http://127.0.0.1.example.invalid/x", "http://localhost@example.invalid/", "ftp://localhost/x", ""] {
        assert!(secure(url).is_err(), "{url}");
    }
    let dir = tempfile::tempdir().unwrap();
    let mut u = offered("1.0.8", None);
    u.release.sums_url = "http://example.invalid/SHA256SUMS".into();
    assert!(apply(&u, &layout(dir.path()), &|_| {}).unwrap_err().contains("secure address"));
}
