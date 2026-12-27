//! Playhead's own rules, offline: which releases count, whose the desktop
//! entry is, and what is respected. What it shares with skwir (checksums,
//! extraction, the swap, the lock) is covered by skwir's tests.

use std::path::{Path, PathBuf};

use super::*;

fn layout(dir: &Path) -> Layout {
    Layout::under(&dir.join("data"))
}

/// A folder as an installed release leaves it.
fn installed(l: &Layout) {
    std::fs::create_dir_all(&l.dir).unwrap();
    std::fs::write(l.binary(), b"\x7fELF Playhead").unwrap();
    std::fs::write(l.dir.join(TARBALL_ICON), b"png").unwrap();
    std::fs::write(l.dir.join(APP.source_file), format!("{REPO}\nv1.0.7\n")).unwrap();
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
    assert!(text.contains(&format!("\nExec=\"{}\" %U\n", l.binary().display())), "{text}");
    assert_eq!(starts(&l.entry(), &l.binary()), Starts::Ours);
    assert_eq!(std::fs::read(l.icon()).unwrap(), b"png");
    // Another program whose path only begins the same isn't it.
    std::fs::write(l.dir.join("Play"), b"x").unwrap();
    assert_eq!(starts(&l.entry(), &l.dir.join("Play")), Starts::Another);
    // The same copy through another path to your home is still Mandara's.
    let link = dir.path().join("var-home");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    assert_eq!(starts(&l.entry(), &layout(&link).binary()), Starts::Ours);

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
    assert_eq!(starts(&l.entry(), &l.binary()), Starts::Ours);
    // A command without a path is taken at its word.
    std::fs::write(l.entry(), entry("my-playhead")).unwrap();
    assert_eq!(other_copy(&l, Some(nowhere), &none), Some(l.entry()));
}
