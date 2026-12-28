//! con's own rules, offline: which releases count and how it is started.

use std::path::PathBuf;

use super::super::bundled::Bundled;
use super::super::tarball::{Starts, install_entry, other_copy, remove, starts};
use super::*;

/// The desktop entry of con 0.1.0-beta.248.
const THEIRS: &str = "[Desktop Entry]\nType=Application\nName=con\nGenericName=Terminal\nExec=con %U\nTryExec=con\nIcon=co.nowledge.con\nTerminal=false\nCategories=System;TerminalEmulator;Utility;Development;\nX-TerminalArgExec=-e\nX-TerminalArgDir=--working-directory=\n";

fn installed(data: &std::path::Path) -> Layout {
    let l = Layout::under(&CON, data);
    fs::create_dir_all(&l.dir).unwrap();
    for (name, bytes) in [("con", b"\x7fELF con".as_slice()), (TARBALL_ICON, b"png"), (DESKTOP_ENTRY, THEIRS.as_bytes()), (CON.app.source_file, b"nowledge-co/con-terminal\nv0.1.0-beta.248\n")] {
        fs::write(l.dir.join(name), bytes).unwrap();
    }
    l
}

#[test]
fn the_newest_published_beta_with_checksums_counts() {
    let release = |tag: &str, prerelease: bool, sums: bool| {
        let version = tag.trim_start_matches('v');
        let names = [archive_name(version), format!("con-{version}-macos-arm64.dmg")].into_iter().chain(sums.then(|| SUMS_FILE.to_string()));
        let assets: Vec<_> = names.map(|name| serde_json::json!({ "name": name, "browser_download_url": format!("https://example.invalid/{tag}/{name}"), "size": 7 })).collect();
        serde_json::json!({ "tag_name": tag, "html_url": "", "draft": false, "prerelease": prerelease, "assets": assets })
    };
    let pick = |list: Vec<serde_json::Value>| pick_release(&serde_json::to_vec(&list).unwrap()).unwrap().map(|r| r.version);
    let mut list = vec![release("v0.1.0-beta.99", false, true), release("android-build-248", true, true), release("v0.1.0-beta.248", false, true), release("v0.1.0-beta.249", false, false), release("v0.1.0-dev.300", false, true), release("v0.1.0-beta.250", true, true)];
    assert_eq!(pick(list.clone()).as_deref(), Some("0.1.0-beta.248"));
    list.push(release("v0.1.0", false, true));
    assert_eq!(pick(list).as_deref(), Some("0.1.0"), "a final version is newer than its betas");
}

#[test]
fn its_entry_starts_mandaras_copy_as_a_plain_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let l = installed(&dir.path().join("a b"));
    install_entry(&l).unwrap();
    let text = fs::read_to_string(l.data_home.join("applications").join(DESKTOP_ENTRY)).unwrap();
    let exec = text.lines().find_map(|line| line.strip_prefix("Exec=")).unwrap();
    // The font is named where it is installed, which the machine decides.
    let words = mandara_config::apps::command_words(&mandara_config::apps::exec_program(exec));
    assert_eq!(words[..2], [l.binary().to_str().unwrap(), "--terminal-only"]);
    assert_eq!(words.len(), if font_installed() { 4 } else { 2 }, "{words:?}");
    assert!(text.contains("\nX-TerminalArgExec=-e\n") && text.contains("\nGenericName=Terminal\n") && !text.contains("TryExec"), "{text}");
    let entry = l.data_home.join("applications").join(DESKTOP_ENTRY);
    assert_eq!(starts(&entry, &l.binary()).unwrap(), Starts::Ours);
    remove(&l).unwrap();
    assert!(!entry.exists() && !l.dir.exists() && !l.data_home.join(CON.icon).exists());
}

#[test]
fn mandaras_font_is_named_only_while_it_is_installed() {
    let started = |with_font| {
        let text = started_by_mandara(THEIRS, "\"/a b/con\"", with_font).unwrap();
        let exec = text.lines().find_map(|line| line.strip_prefix("Exec=")).unwrap().to_string();
        // A program run in it (updates, an editor) follows `-e`.
        crate::updates::terminal_argv(&mandara_config::apps::exec_program(&exec), "paru")
    };
    assert_eq!(started(true), ["/a b/con", "--terminal-only", "--default-font", "CaskaydiaCove Nerd Font Mono", "-e", "sh", "-c", "paru"]);
    assert_eq!(started(false), ["/a b/con", "--terminal-only", "-e", "sh", "-c", "paru"]);
    assert_eq!(started_by_mandara("[Desktop Entry]\nName=con\n", "con", true), None);
}

#[test]
fn a_con_from_its_own_installer_is_respected() {
    let dir = tempfile::tempdir().unwrap();
    let l = Layout::under(&CON, dir.path());
    let theirs = dir.path().join("bin/con");
    fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    fs::write(&theirs, b"\x7fELF").unwrap();
    let entry = dir.path().join("applications").join(DESKTOP_ENTRY);
    fs::create_dir_all(entry.parent().unwrap()).unwrap();
    fs::write(&entry, THEIRS.replace("Exec=con", &format!("Exec={}", theirs.display()))).unwrap();
    let nowhere = std::ffi::OsStr::new("/nonexistent");
    if mandara_install::host::find_program("con", Some(nowhere)).is_none() {
        let none: [PathBuf; 0] = [];
        assert_eq!(other_copy(&l, Some(nowhere), &none), Some(entry));
    }
}

#[test]
fn only_con_waits_to_be_asked_for() {
    assert_eq!(Bundled::ALL.map(Bundled::optional), [false, false, true]);
}
