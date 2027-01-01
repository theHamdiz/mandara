//! skwir's bundling, offline: release selection, checksums, safe
//! extraction, the channel file, the swap and the desktop entries, against
//! fixture tarballs in temporary folders.

use std::path::{Path, PathBuf};

use super::super::bundled::{Blocked, Update, clean_leftovers, decide, newer};
use super::super::install::Install;
use super::*;

const ELF: &[u8] = b"\x7fELF skwir";
const ICON_SVG: &[u8] = b"<svg/>";
const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=skwir\nExec=skwir %f\nIcon=org.skwir.skwir\nMimeType=inode/directory;\n";
const VIEW_ENTRY: &str = "[Desktop Entry]\nType=Application\nName=skwir view\nExec=skwir view %F\nNoDisplay=true\n";

/// One tar entry: a file, a folder, a link or anything else, with a raw
/// name (so unsafe names can be written too).
enum Item<'a> {
    File(&'a str, &'a [u8]),
    Dir(&'a str),
    Link(&'a str, &'a str),
    Hard(&'a str, &'a str),
    Kind(&'a str, tar::EntryType),
}

fn raw_header(name: &str, kind: tar::EntryType, size: u64) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    let field = &mut h.as_gnu_mut().unwrap().name;
    field[..name.len()].copy_from_slice(name.as_bytes());
    h.set_entry_type(kind);
    h.set_size(size);
    h.set_mode(if kind == tar::EntryType::Directory { 0o755 } else { 0o644 });
    h
}

fn tarball(items: &[Item]) -> Vec<u8> {
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for item in items {
        match item {
            Item::File(name, data) => {
                let mut h = raw_header(name, tar::EntryType::Regular, data.len() as u64);
                h.set_mode(0o755);
                h.set_cksum();
                b.append(&h, *data).unwrap();
            }
            Item::Dir(name) => {
                let mut h = raw_header(name, tar::EntryType::Directory, 0);
                h.set_cksum();
                b.append(&h, std::io::empty()).unwrap();
            }
            Item::Link(name, target) | Item::Hard(name, target) => {
                let kind = if matches!(item, Item::Link(..)) { tar::EntryType::Symlink } else { tar::EntryType::Link };
                let mut h = raw_header(name, kind, 0);
                h.as_gnu_mut().unwrap().linkname[..target.len()].copy_from_slice(target.as_bytes());
                h.set_cksum();
                b.append(&h, std::io::empty()).unwrap();
            }
            Item::Kind(name, kind) => {
                let mut h = raw_header(name, *kind, 0);
                h.set_cksum();
                b.append(&h, std::io::empty()).unwrap();
            }
        }
    }
    b.into_inner().unwrap().finish().unwrap()
}

/// A release tarball shaped like skwir's (0.9.3): one top folder, `usr/`,
/// the channel file and two convenience links.
fn release_tarball(version: &str, program: &[u8]) -> Vec<u8> {
    let top = format!("skwir-{version}-linux-x86_64");
    let p = |rel: &str| format!("{top}/{rel}");
    let (bin, lib, link, channel) = (p("usr/bin/skwir"), p("usr/lib/libfoo.so.1.0"), p("usr/lib/libfoo.so.1"), p("usr/share/skwir/channel"));
    let (entry, view, icon, shortcut) = (p("usr/share/applications/org.skwir.skwir.desktop"), p("usr/share/applications/org.skwir.skwir.view.desktop"), p("usr/share/icons/hicolor/scalable/apps/org.skwir.skwir.svg"), p("skwir"));
    tarball(&[
        Item::Dir(&format!("{top}/")),
        Item::File(&bin, program),
        Item::File(&lib, b"library"),
        Item::Link(&link, "libfoo.so.1.0"),
        Item::File(&channel, b"tarball\n"),
        Item::File(&entry, ENTRY.as_bytes()),
        Item::File(&view, VIEW_ENTRY.as_bytes()),
        Item::File(&icon, ICON_SVG),
        Item::Link(&shortcut, "usr/bin/skwir"),
    ])
}

fn release(version: &str) -> Release {
    Release { tag: format!("v{version}"), version: version.into(), archive: Download { file: archive_name(version), ..Default::default() }, ..Default::default() }
}

/// Writes `bytes` as the release's tarball in `dir`; returns it and a
/// `SHA256SUMS` naming it.
fn published(dir: &Path, version: &str, bytes: &[u8]) -> (PathBuf, String) {
    let path = dir.join(archive_name(version));
    std::fs::write(&path, bytes).unwrap();
    (path, format!("{}  {}\n{}  other.tar.gz\n", mandara_delta::sha256_hex(bytes), archive_name(version), "0".repeat(64)))
}

fn layout(dir: &Path) -> Layout {
    Layout::under(&dir.join("data"))
}

fn quiet(_: Progress) {}

#[test]
fn release_selection_takes_the_newest_final_published_release() {
    let asset = |name: &str| format!(r#"{{"name":"{name}","browser_download_url":"https://example.invalid/{name}","size":7}}"#);
    let rel = |tag: &str, draft: bool, pre: bool, assets: &[String]| format!(r#"{{"tag_name":"{tag}","html_url":"https://github.com/{REPO}/releases/tag/{tag}","draft":{draft},"prerelease":{pre},"assets":[{}]}}"#, assets.join(","));
    let full = |v: &str| [asset(&archive_name(v)), asset("SHA256SUMS")];
    let list = format!(
        "[{}]",
        [
            rel("v1.2.0", true, false, &full("1.2.0")),
            rel("v1.1.0", false, true, &full("1.1.0")),
            rel("v1.0.5-rc.1", false, false, &full("1.0.5-rc.1")),
            rel("v1.0.4", false, false, &[asset(&archive_name("1.0.4"))]),
            rel("v1.0.3", false, false, &[asset("SHA256SUMS"), asset("skwir-1.0.3-macos-arm64.zip")]),
            rel("v0.9.3", false, false, &full("0.9.3")),
            rel("v1.0.0", false, false, &full("1.0.0")),
            rel("nightly", false, false, &full("nightly")),
        ]
        .join(",")
    );
    let picked = pick_release(list.as_bytes()).unwrap().unwrap();
    assert_eq!((picked.tag.as_str(), picked.version.as_str()), ("v1.0.0", "1.0.0"), "drafts, pre-releases and releases without the tarball or SHA256SUMS are skipped");
    assert_eq!(picked.archive.file, "skwir-1.0.0-linux-x86_64.tar.gz");
    assert!(picked.sums_url.ends_with("/SHA256SUMS") && picked.archive.sha256.is_none());
    assert_eq!(pick_release(b"[]").unwrap(), None);
    assert_eq!(pick_release(format!("[{}]", rel("v2.0.0", true, true, &full("2.0.0"))).as_bytes()).unwrap(), None);
    assert!(pick_release(b"{\"message\":\"rate limited\"}").is_err());
}

#[test]
fn versions_compare_as_releases() {
    assert!(newer("0.9.4", "0.9.3"));
    assert!(newer("v0.10.0", "0.9.3"));
    assert!(!newer("0.9.3", "v0.9.3"));
    assert!(!newer("0.9.2", "0.9.3"));
    assert!(newer("0.9.3", "unknown"), "an unreadable installed version updates");
}

#[test]
fn sha256sums_lines_are_parsed_and_a_mismatch_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let (path, sums) = published(dir.path(), "1.0.0", b"tarball bytes");
    verify_file(&APP, &path, &sums, &archive_name("1.0.0")).unwrap();
    let starred = sums.replace("  skwir", " *skwir");
    verify_file(&APP, &path, &starred, &archive_name("1.0.0")).unwrap();
    let wrong = format!("{}  {}\n", mandara_delta::sha256_hex(b"other bytes"), archive_name("1.0.0"));
    assert!(verify_file(&APP, &path, &wrong, &archive_name("1.0.0")).unwrap_err().contains("doesn't match"));
    assert!(verify_file(&APP, &path, "garbage\n", &archive_name("1.0.0")).unwrap_err().contains("isn't listed"));
    let short = format!("abc123  {}\n", archive_name("1.0.0"));
    assert!(verify_file(&APP, &path, &short, &archive_name("1.0.0")).is_err(), "a malformed hash is no line");
}

fn unpack_fixture(items: &[Item], limits: &Limits) -> (tempfile::TempDir, Result<(), String>) {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.tar.gz");
    std::fs::write(&archive, tarball(items)).unwrap();
    let result = unpack(&APP, &archive, &dir.path().join("tree"), limits);
    (dir, result)
}

#[test]
fn extraction_refuses_traversal_absolute_paths_and_escaping_links() {
    let cases: [(&str, Vec<Item>); 7] = [
        ("parent folder", vec![Item::File("top/../../evil", b"x")]),
        ("leading parent", vec![Item::File("../evil", b"x")]),
        ("absolute", vec![Item::File("/tmp/evil", b"x")]),
        ("link up", vec![Item::Link("top/lib", "../../etc")]),
        ("absolute link", vec![Item::Link("top/passwd", "/etc/passwd")]),
        ("link climbing back", vec![Item::Link("top/a/b", "../c")]),
        ("empty link", vec![Item::Link("top/x", "")]),
    ];
    for (what, items) in cases {
        let (dir, result) = unpack_fixture(&items, &LIMITS);
        let error = result.expect_err(what);
        assert!(error.contains("doesn't install"), "{what}: {error}");
        assert!(!dir.path().join("evil").exists() && !dir.path().parent().unwrap().join("evil").exists(), "{what}");
    }
}

#[test]
fn extraction_refuses_hard_links_devices_and_fifos() {
    for (what, item) in [
        ("hard link", Item::Hard("top/h", "top/f")),
        ("character device", Item::Kind("top/tty", tar::EntryType::Char)),
        ("block device", Item::Kind("top/sda", tar::EntryType::Block)),
        ("fifo", Item::Kind("top/pipe", tar::EntryType::Fifo)),
    ] {
        let (_dir, result) = unpack_fixture(&[Item::File("top/f", b"x"), item], &LIMITS);
        assert!(result.expect_err(what).contains("doesn't install"), "{what}");
    }
}

#[test]
fn extraction_is_bounded_by_size_and_entry_count() {
    let big = [7u8; 64];
    let (_dir, result) = unpack_fixture(&[Item::File("top/a", &big), Item::File("top/b", &big)], &Limits { entries: 10, bytes: 100 });
    assert!(result.unwrap_err().contains("larger than"));
    let (_dir, result) = unpack_fixture(&[Item::Dir("top/"), Item::File("top/a", b"1"), Item::File("top/b", b"2")], &Limits { entries: 2, bytes: 100 });
    assert!(result.unwrap_err().contains("larger than"));
    let (_dir, result) = unpack_fixture(&[Item::Dir("top/"), Item::File("top/a", b"1")], &Limits { entries: 2, bytes: 1 });
    result.unwrap();
}

#[test]
fn extraction_keeps_inner_links_and_writes_through_them_inside() {
    let (dir, result) = unpack_fixture(&[Item::File("top/usr/lib/libx.so.1.0", b"lib"), Item::Link("top/usr/lib/libx.so.1", "libx.so.1.0"), Item::Link("top/lib", "usr/lib"), Item::File("top/lib/extra", b"through"), Item::Link("top/here", "./usr")], &LIMITS);
    result.unwrap();
    let tree = dir.path().join("tree/top");
    assert_eq!(std::fs::read_link(tree.join("usr/lib/libx.so.1")).unwrap(), Path::new("libx.so.1.0"));
    assert_eq!(std::fs::read(tree.join("usr/lib/libx.so.1")).unwrap(), b"lib");
    assert_eq!(std::fs::read(tree.join("usr/lib/extra")).unwrap(), b"through", "written inside, through the link");
}

#[test]
fn the_channel_file_is_removed_in_both_layouts() {
    let dir = tempfile::tempdir().unwrap();
    for rel in CHANNEL_FILES {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "tarball\n").unwrap();
    }
    std::fs::write(dir.path().join("usr/share/skwir/keep"), "x").unwrap();
    remove_channel(dir.path()).unwrap();
    assert!(CHANNEL_FILES.iter().all(|rel| !dir.path().join(rel).exists()));
    assert!(dir.path().join("usr/share/skwir/keep").exists(), "only the channel goes");
    remove_channel(dir.path()).unwrap();
}

#[test]
fn the_swap_replaces_the_folder_and_keeps_the_old_one_when_it_fails() {
    let dir = tempfile::tempdir().unwrap();
    let (target, new) = (dir.path().join("skwir"), dir.path().join("staged"));
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("version"), "old").unwrap();
    // The staged folder is gone: the rename fails and the old copy stays.
    let work = tempfile::tempdir_in(dir.path()).unwrap();
    assert!(swap(&new, &target, work.path()).is_err());
    assert_eq!(std::fs::read_to_string(target.join("version")).unwrap(), "old");
    std::fs::create_dir_all(&new).unwrap();
    std::fs::write(new.join("version"), "new").unwrap();
    swap(&new, &target, work.path()).unwrap();
    assert_eq!(std::fs::read_to_string(target.join("version")).unwrap(), "new");
    assert!(!new.exists() && !work.path().join("previous").exists(), "the old copy is removed once the new one is in place");
    // A first install has nothing to move aside.
    let fresh = dir.path().join("fresh");
    std::fs::create_dir_all(&new).unwrap();
    swap(&new, &fresh, work.path()).unwrap();
    assert!(fresh.is_dir());
}

#[test]
fn desktop_entries_start_the_installed_program() {
    let program = exec_word(Path::new("/home/u/.local/share/mandara/apps/skwir/usr/bin/skwir")).unwrap();
    assert_eq!(program, "/home/u/.local/share/mandara/apps/skwir/usr/bin/skwir");
    let entry = bundled_entry(&format!("{ENTRY}TryExec=skwir\n\n[Desktop Action new]\nExec=skwir --new-window\n"), &program);
    assert!(entry.contains(&format!("Exec={program} %f\n")), "{entry}");
    assert!(entry.contains(&format!("TryExec={program}\n")) && entry.contains(&format!("Exec={program} --new-window\n")));
    assert!(!entry.lines().any(|l| l == "Exec=skwir %f"));
    assert_eq!(entry.matches(ENTRY_MARK).count(), 1);
    assert!(entry.starts_with(&format!("[Desktop Entry]\n{ENTRY_MARK}\n")), "the mark is in the main group");
    assert_eq!(bundled_entry(&entry, &program), entry, "rewriting is idempotent");
    let view = bundled_entry(VIEW_ENTRY, &program);
    assert!(view.contains(&format!("Exec={program} view %F")));
    // Paths a plain word can't hold are quoted per the Desktop Entry spec.
    assert_eq!(exec_word(Path::new("/home/my user/skwir")).unwrap(), "\"/home/my user/skwir\"");
    assert_eq!(exec_word(Path::new("/h/$x%y\"z")).unwrap(), "\"/h/\\\\$x%%y\\\\\"z\"");
    assert_eq!(exec_word(Path::new("/h/a\\b")).unwrap(), "\"/h/a\\\\\\\\b\"");
    assert_eq!(exec_word(Path::new("/h/new\nline")), None);
}

#[test]
fn installs_updates_and_keeps_the_old_copy_when_an_update_fails() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let downloads = dir.path().join("downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let old_program = [ELF, b" 1.0.0"].concat();
    let (path, sums) = published(&downloads, "1.0.0", &release_tarball("1.0.0", &old_program));
    install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).unwrap();
    assert_eq!(l.installed().as_deref(), Some("1.0.0"));
    assert_eq!(std::fs::read(l.binary()).unwrap(), old_program);
    assert!(CHANNEL_FILES.iter().all(|rel| !l.dir.join(rel).exists()), "skwir never checks for updates itself");
    assert_eq!(std::fs::read_link(l.dir.join("skwir")).unwrap(), Path::new("usr/bin/skwir"));
    let entry = std::fs::read_to_string(l.data_home.join("applications/org.skwir.skwir.desktop")).unwrap();
    assert!(entry.contains(&format!("Exec={} %f", l.binary().display())) && entry.contains(ENTRY_MARK), "{entry}");
    assert!(std::fs::read_to_string(l.data_home.join("applications/org.skwir.skwir.view.desktop")).unwrap().contains(&format!("Exec={} view %F", l.binary().display())));
    assert_eq!(std::fs::read(l.data_home.join(ICON)).unwrap(), ICON_SVG);

    let kept = |why: &str| {
        assert_eq!(l.installed().as_deref(), Some("1.0.0"), "{why}");
        assert_eq!(std::fs::read(l.binary()).unwrap(), old_program, "{why}");
    };
    // A tampered download.
    let new_program = [ELF, b" 1.0.1"].concat();
    let good = release_tarball("1.0.1", &new_program);
    let (path, _) = published(&downloads, "1.0.1", &good);
    let tampered = format!("{}  {}\n", mandara_delta::sha256_hex(b"what was published"), archive_name("1.0.1"));
    assert!(install_archive(&path, &tampered, &release("1.0.1"), &l, &quiet).unwrap_err().contains("doesn't match"));
    kept("checksum mismatch");
    // A release whose tarball would escape its folder.
    let (path, sums) = published(&downloads, "1.0.1", &tarball(&[Item::File("skwir-1.0.1-linux-x86_64/usr/bin/skwir", &new_program), Item::Link("skwir-1.0.1-linux-x86_64/usr/lib/evil", "../../../../..")]));
    assert!(install_archive(&path, &sums, &release("1.0.1"), &l, &quiet).is_err());
    kept("unsafe archive");
    // A release without the program.
    let (path, sums) = published(&downloads, "1.0.1", &tarball(&[Item::File("skwir-1.0.1-linux-x86_64/README", b"x")]));
    assert!(install_archive(&path, &sums, &release("1.0.1"), &l, &quiet).unwrap_err().contains("no skwir program"));
    kept("no program");
    // The real update.
    let (path, sums) = published(&downloads, "1.0.1", &good);
    install_archive(&path, &sums, &release("1.0.1"), &l, &quiet).unwrap();
    assert_eq!(l.installed().as_deref(), Some("1.0.1"));
    assert_eq!(std::fs::read(l.binary()).unwrap(), new_program);
    assert!(CHANNEL_FILES.iter().all(|rel| !l.dir.join(rel).exists()));
    let left: Vec<String> = std::fs::read_dir(l.dir.parent().unwrap()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left.iter().filter(|n| *n != APP.lock_file).collect::<Vec<_>>(), ["skwir"], "staging and the previous copy are gone");

    // Removing is explicit, and takes only what Mandara put there.
    let own = l.data_home.join("applications/org.skwir.skwir.view.desktop");
    std::fs::write(&own, VIEW_ENTRY).unwrap();
    remove(&l).unwrap();
    assert!(!l.dir.exists() && !l.data_home.join("applications/org.skwir.skwir.desktop").exists() && !l.data_home.join(ICON).exists());
    assert!(own.exists(), "an entry Mandara didn't write is kept");
    assert!(remove(&l).is_err(), "nothing to remove");
}

#[test]
fn an_unmarked_entry_in_the_data_folder_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let mine = l.data_home.join("applications/org.skwir.skwir.desktop");
    std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
    std::fs::write(&mine, "[Desktop Entry]\nExec=/opt/skwir/skwir %f\n").unwrap();
    let (path, sums) = published(dir.path(), "1.0.0", &release_tarball("1.0.0", ELF));
    install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).unwrap();
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "[Desktop Entry]\nExec=/opt/skwir/skwir %f\n");
}

#[test]
fn packaged_mandara_and_other_skwirs_are_left_alone() {
    let home = Install::SelfManaged("/home/u/.local/bin/mandara".into());
    assert_eq!(decide(true, true, &home, None), None);
    assert_eq!(decide(true, true, &Install::Dev("/src/target/release/mandara".into()), None), None);
    assert_eq!(decide(false, true, &home, None), Some(Blocked::Off));
    assert_eq!(decide(true, false, &home, None), Some(Blocked::Unsupported));
    let packaged = Install::Managed { path: "/usr/bin/mandara".into(), manager: "pacman".into() };
    assert_eq!(decide(true, true, &packaged, None), Some(Blocked::Packaged("pacman".into())), "a packaged Mandara never touches skwir");
    assert_eq!(decide(true, true, &packaged, Some("/usr/bin/skwir".into())), Some(Blocked::Packaged("pacman".into())));
    assert_eq!(decide(true, true, &Install::ReadOnly("/usr/local/bin/mandara".into()), None), Some(Blocked::NotHome("/usr/local/bin/mandara".into())));
    assert_eq!(decide(true, true, &home, Some("/usr/bin/skwir".into())), Some(Blocked::System("/usr/bin/skwir".into())));
}

fn executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, ELF).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_skwir_already_installed_is_respected() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let bin = dir.path().join("bin");
    let path_var = std::ffi::OsString::from(&bin);
    let none: [PathBuf; 0] = [];
    // Mandara's own copy, even linked onto PATH, is no other copy.
    executable(&l.binary());
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(l.binary(), bin.join("skwir")).unwrap();
    let marked_entry = l.data_home.join("applications/org.skwir.skwir.desktop");
    std::fs::create_dir_all(marked_entry.parent().unwrap()).unwrap();
    std::fs::write(&marked_entry, bundled_entry(ENTRY, "/x/skwir")).unwrap();
    if mandara_install::host::find_program(NAME, Some(std::ffi::OsStr::new("/nonexistent"))).is_none() {
        assert_eq!(other_copy(&l, Some(&path_var), &none), None);
    }
    // A packaged skwir on PATH.
    std::fs::remove_file(bin.join("skwir")).unwrap();
    executable(&bin.join("skwir"));
    assert_eq!(other_copy(&l, Some(&path_var), &none), Some(bin.join("skwir")));
    std::fs::remove_file(bin.join("skwir")).unwrap();
    if mandara_install::host::find_program(NAME, Some(std::ffi::OsStr::new("/nonexistent"))).is_none() {
        // A system desktop entry (a package whose program isn't on PATH).
        let system = dir.path().join("share");
        std::fs::create_dir_all(system.join("applications")).unwrap();
        std::fs::write(system.join("applications/org.skwir.skwir.desktop"), ENTRY).unwrap();
        assert_eq!(other_copy(&l, Some(&path_var), std::slice::from_ref(&system)), Some(system.join("applications/org.skwir.skwir.desktop")));
        // An entry in your own folder that Mandara didn't write.
        std::fs::write(&marked_entry, ENTRY).unwrap();
        assert_eq!(other_copy(&l, Some(&path_var), &none), Some(marked_entry));
    }
}

#[test]
fn switched_off_or_left_to_others_makes_no_check() {
    for blocked in [Blocked::Off, Blocked::Packaged("pacman".into()), Blocked::System("/usr/bin/skwir".into())] {
        let status = Status { installed: Some("0.9.3".into()), blocked: Some(blocked.clone()) };
        // Forced, with no cache: any request would fail (or reach GitHub).
        assert_eq!(APP.check(&status, true, std::time::Duration::from_secs(1)), Ok(None), "{blocked:?}");
        assert_eq!(APP.cached(&status), None);
        assert!(!blocked.note(&APP).is_empty());
    }
}

/// A run that ended frees the lock at once, even while another thread is
/// starting a program: until the new child execs, it holds a copy of every
/// descriptor here, the lock's too.
#[test]
fn a_finished_run_frees_the_lock_while_a_program_is_starting() {
    use std::io::{Read as _, Write as _};
    use std::os::fd::AsRawFd as _;
    use std::os::unix::process::CommandExt as _;
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let held = l.lock().unwrap();
    let (mut started, child_started) = std::io::pipe().unwrap();
    let (child_go, mut go) = std::io::pipe().unwrap();
    let starting = std::thread::spawn(move || {
        let (up, down) = (child_started.as_raw_fd(), child_go.as_raw_fd());
        let mut command = std::process::Command::new("true");
        // SAFETY: between fork and exec the child only calls write(2) and
        // read(2), both async-signal-safe, on pipes this closure's owner
        // keeps open until the child has exec'd.
        unsafe {
            command.pre_exec(move || {
                let mut byte = [0u8; 1];
                libc::write(up, byte.as_ptr().cast(), byte.len());
                libc::read(down, byte.as_mut_ptr().cast(), byte.len());
                Ok(())
            });
        }
        let status = command.status();
        drop((child_started, child_go));
        status
    });
    started.read_exact(&mut [0u8; 1]).unwrap();
    // The child exists and hasn't exec'd: it shares the lock's descriptor.
    let while_held = l.lock().is_err();
    drop(held);
    let after = l.lock().map(drop);
    go.write_all(&[1]).unwrap();
    assert!(starting.join().unwrap().unwrap().success());
    assert!(while_held, "a run in progress still keeps others out");
    assert_eq!(after, Ok(()), "the finished run no longer holds the lock");
}

#[test]
fn one_install_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let (path, sums) = published(dir.path(), "1.0.0", &release_tarball("1.0.0", ELF));
    let held = l.lock().unwrap();
    assert!(install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).unwrap_err().contains("already being installed"));
    assert!(remove(&l).is_err() && l.installed().is_none());
    drop(held);
    install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).unwrap();
}

#[test]
fn interrupted_runs_leave_nothing_behind_for_long() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let apps = l.dir.parent().unwrap().to_path_buf();
    let work = [".skwir-download-a1B2c3/skwir-1.0.0-linux-x86_64.tar.gz", ".skwir-staging-x9Y8z7/tree/usr/bin/skwir", ".skwir-removed-Q1w2E3/previous/usr/bin/skwir"];
    let plant = || {
        for rel in work {
            std::fs::create_dir_all(apps.join(rel).parent().unwrap()).unwrap();
            std::fs::write(apps.join(rel), "partial").unwrap();
        }
    };
    let present = || work.iter().filter(|rel| apps.join(rel.split('/').next().unwrap()).exists()).count();
    // Not work folders: always kept.
    let kept = ["other-app/bin/app", ".skwir-staging-note", "notes.skwir-download-1"];
    for rel in kept {
        std::fs::create_dir_all(apps.join(rel).parent().unwrap()).unwrap();
        std::fs::write(apps.join(rel), "mine").unwrap();
    }
    let (path, sums) = published(dir.path(), "1.0.0", &release_tarball("1.0.0", ELF));

    // What a killed run left: gone when the next one takes the lock.
    plant();
    let live = l.lock().unwrap();
    assert_eq!(present(), 0, "stale work folders are removed under the lock");
    // A run in progress: its folders are live, and another run touches none.
    plant();
    assert!(install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).is_err());
    assert!(remove(&l).is_err());
    assert_eq!(present(), 3, "a live run's folders are left alone");
    drop(live);
    // It died: the next install cleans up, and so does a removal.
    install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).unwrap();
    assert_eq!(present(), 0);
    plant();
    remove(&l).unwrap();
    assert_eq!(present(), 0);
    for rel in kept {
        assert_eq!(std::fs::read_to_string(apps.join(rel)).unwrap(), "mine", "{rel}");
    }
}

#[test]
fn a_copy_is_marked_installed_only_once_it_is_on_disk() {
    use std::cell::Cell;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("staged");
    std::fs::create_dir_all(&root).unwrap();
    let synced = Cell::new(0);
    seal(
        &APP,
        &root,
        "v1.0.0",
        &|p| {
            assert_eq!(p, root.as_path());
            assert!(!root.join(APP.source_file).exists(), "the marker comes after the tree is synced");
            synced.set(synced.get() + 1);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(synced.get(), 1);
    assert_eq!(std::fs::read_to_string(root.join(APP.source_file)).unwrap(), format!("{REPO}\nv1.0.0\n"));
    assert_eq!(Layout { dir: root.clone(), ..Layout::under(dir.path()) }.installed().as_deref(), Some("1.0.0"));
    // A failed sync never marks the copy.
    std::fs::remove_file(root.join(APP.source_file)).unwrap();
    assert!(seal(&APP, &root, "v1.0.0", &|_| Err(std::io::Error::other("I/O error"))).is_err());
    assert!(!root.join(APP.source_file).exists());
    assert_eq!(Layout { dir: root, ..Layout::under(dir.path()) }.installed(), None);
}

#[test]
fn the_download_named_is_the_one_measured() {
    let asset = |file: &str, size: u64| Download { file: file.into(), size, ..Default::default() };
    let mut u = Update { installed: Some("1.0.0".into()), release: release("1.1.0"), available: true, checked_at: 0 };
    u.release.archive.size = 300;
    assert_eq!((u.download().file.as_str(), u.download_size()), ("skwir-1.1.0-linux-x86_64.tar.gz", 300));
    u.release.assets.push(asset("skwir-1.1.0-linux-x86_64.tar.zst", 200));
    u.release.assets.push(asset("skwir-1.0.0-to-1.1.0-linux-x86_64.patch.tar", 30));
    // Without update.json, apply takes neither: the .tar.gz is what's named.
    assert_eq!((u.download().file.as_str(), u.full_download().file.as_str()), ("skwir-1.1.0-linux-x86_64.tar.gz", "skwir-1.1.0-linux-x86_64.tar.gz"));
    u.release.assets.push(asset(signed::MANIFEST, 2));
    assert_eq!((u.download().file.as_str(), u.download_size()), ("skwir-1.0.0-to-1.1.0-linux-x86_64.patch.tar", 30));
    assert_eq!(u.full_download().file, "skwir-1.1.0-linux-x86_64.tar.zst");
    u.release.assets.retain(|a| !a.file.ends_with(SET_SUFFIX));
    assert_eq!((u.download().file.as_str(), u.download_size()), ("skwir-1.1.0-linux-x86_64.tar.zst", 200));
    u.release.assets.push(asset("skwir-1.0.0-to-1.1.0-linux-x86_64.patch.tar", 30));
    u.installed = Some("0.9.0".into());
    assert_eq!(u.download_size(), 200, "a set from another version doesn't apply");
}

#[test]
fn release_assets_mandara_downloads_are_kept() {
    for name in ["SHA256SUMS.sig", "SHA256SUMS.slh-dsa-sha2-128s.sig", "update.json", "skwir-1.0.0-linux-x86_64.tar.zst", "skwir-0.9.3-to-1.0.0-linux-x86_64.patch.tar"] {
        assert!(wanted(name), "{name}");
    }
    for name in ["SHA256SUMS", "skwir-1.0.0-macos-arm64.zip", "notes.txt", "other-1.0.0.tar.zst"] {
        assert!(!wanted(name), "{name}");
    }
}

#[test]
fn a_check_saved_without_a_signed_releases_assets_is_asked_again() {
    let status = Status { installed: Some("0.9.3".into()), blocked: None };
    let saved = |version: &str, assets: Vec<Download>| Update { installed: Some("0.9.3".into()), release: Release { assets, ..release(version) }, available: true, checked_at: 0 };
    // As Mandara 0.57 saved it: no `assets` at all.
    let old: Update = serde_json::from_value(serde_json::json!({ "installed": "0.9.3", "release": { "tag": "v0.10.0", "version": "0.10.0", "notes_url": "", "archive": { "file": "a", "url": "u", "size": 1 }, "sums_url": "s" }, "available": true, "checked_at": 0 })).unwrap();
    assert!(old.release.assets.is_empty() && !APP.still_valid(&old, &status));
    assert!(APP.still_valid(&saved("0.10.0", vec![Download { file: signed::ED25519_SIG.into(), ..Default::default() }]), &status));
    assert!(APP.still_valid(&saved("0.9.3", Vec::new()), &status), "unsigned releases need nothing more");
    assert!(!APP.still_valid(&saved("0.9.3", Vec::new()), &Status { installed: None, blocked: None }), "for another copy");
}

/// Makes `dir` (below the copy) read-only with a file in it, as a release
/// may ship it.
fn lock_folder(root: &Path, dir: &str) {
    use std::os::unix::fs::PermissionsExt as _;
    let path = root.join(dir);
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("data"), b"x").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o555)).unwrap();
}

#[test]
fn copies_with_read_only_folders_are_replaced_and_removed_whole() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let (path, sums) = published(dir.path(), "1.0.0", &release_tarball("1.0.0", ELF));
    install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).unwrap();
    lock_folder(&l.dir, "usr/share/locked");
    let (path, sums) = published(dir.path(), "1.0.1", &release_tarball("1.0.1", ELF));
    install_archive(&path, &sums, &release("1.0.1"), &l, &quiet).unwrap();
    let leftovers = || std::fs::read_dir(l.parent()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n != "skwir" && n != ".skwir.lock").collect::<Vec<_>>();
    assert_eq!(leftovers(), Vec::<String>::new(), "the replaced copy is gone");
    lock_folder(&l.dir, "usr/share/locked");
    remove(&l).unwrap();
    assert!(!l.dir.exists() && leftovers().is_empty(), "removed whole: {:?}", leftovers());
    // And a run cut short leaves one that the next run clears.
    let stuck = l.parent().join(format!("{}x", APP.work_prefixes[1]));
    lock_folder(&stuck, "tree/usr");
    clean_leftovers(&APP, &l.parent());
    assert!(!stuck.exists());
}

/// Folders opened in a terminal once the app that was their default was
/// gone: removing Mandara's copy takes its own default along, no other.
#[test]
fn a_removed_copy_is_no_default_any_more() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    let (path, sums) = published(dir.path(), "1.0.0", &release_tarball("1.0.0", ELF));
    install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).unwrap();
    let list = l.portals.config_home.join("mimeapps.list");
    std::fs::create_dir_all(&l.portals.config_home).unwrap();
    std::fs::write(&list, format!("[Default Applications]\ninode/directory={};\ntext/html=firefox.desktop\n", DESKTOP_ENTRIES[0])).unwrap();
    // Another desktop's own list, too.
    let kde = list.with_file_name("kde-mimeapps.list");
    std::fs::copy(&list, &kde).unwrap();
    remove(&l).unwrap();
    for list in [list, kde] {
        assert_eq!(std::fs::read_to_string(&list).unwrap(), "[Default Applications]\ntext/html=firefox.desktop\n");
    }
}

#[test]
fn repair_writes_the_integration_again() {
    let dir = tempfile::tempdir().unwrap();
    let l = layout(dir.path());
    assert_eq!(repair(&l), Ok(None), "nothing installed: nothing to do");
    let (path, sums) = published(dir.path(), "1.0.0", &release_tarball("1.0.0", ELF));
    install_archive(&path, &sums, &release("1.0.0"), &l, &quiet).unwrap();
    let entry = l.entry(DESKTOP_ENTRIES[0]);
    std::fs::remove_file(&entry).unwrap();
    assert_eq!(repair(&l), Ok(None));
    assert!(std::fs::read_to_string(&entry).unwrap().contains(ENTRY_MARK));
    // Unwritable: the copy stays installed, and the warning says how to retry.
    std::fs::remove_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(entry.parent().unwrap(), b"not a folder").unwrap();
    let warning = repair(&l).unwrap().unwrap();
    assert!(warning.contains("1.0.0") && warning.contains("mandara update skwir apply"), "{warning}");
    assert_eq!(l.installed().as_deref(), Some("1.0.0"));
}
