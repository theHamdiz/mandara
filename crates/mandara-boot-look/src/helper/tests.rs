//! Apply and restore against whole-distribution fixtures, with the tools
//! faked: what changes, what is backed up, what runs, and that a failure
//! anywhere puts everything back.

use std::cell::RefCell;
use std::path::Path;

use super::*;
use crate::detect::tests::{ARCH_GRUB, DEBIAN_GRUB, LIMINE_CONF, arch_grub, cachyos_limine, debian_grub, file, refind};
use crate::plan::tests::{grub_stage, plymouth_stage};
use crate::plan::{LimineStyle, SplashChoice, Staged, build};

/// Plays the system tools on a fixture root.
struct Fake<'a> {
    sys: &'a Sys,
    calls: RefCell<Vec<Vec<String>>>,
    /// Fail the n-th call (0-based) whose program name ends with this.
    fail: Option<(&'static str, usize)>,
}

impl<'a> Fake<'a> {
    fn new(sys: &'a Sys) -> Self {
        Self { sys, calls: RefCell::new(Vec::new()), fail: None }
    }

    fn names(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|a| Path::new(&a[0]).file_name().unwrap().to_string_lossy().into_owned()).collect()
    }
}

impl Runner for Fake<'_> {
    fn run(&self, argv: &[String]) -> Result<String, String> {
        let name = Path::new(&argv[0]).file_name().unwrap().to_string_lossy().into_owned();
        let nth = self.calls.borrow().iter().filter(|a| a[0].ends_with(&name)).count();
        self.calls.borrow_mut().push(argv.to_vec());
        if let Some((prog, n)) = self.fail
            && name.ends_with(prog)
            && n == nth
        {
            return Err(format!("{name} failed"));
        }
        let sys = self.sys;
        match name.as_str() {
            "grub-mkconfig" | "grub2-mkconfig" => {
                // Apply passes a host path beside the resolved grub.cfg (so a
                // cross-FS symlink still renames); don't re-root that path.
                let out = Path::new(&argv[2]);
                let dest = if out.starts_with(&sys.root) { out.to_path_buf() } else { sys.path(out) };
                let theme = detect::detect(sys).grub.and_then(|g| g.current.theme).unwrap_or_default();
                std::fs::write(&dest, format!("set theme={theme}\nmenuentry 'Linux' {{ linux /vmlinuz }}\n")).unwrap();
                Ok(String::new())
            }
            "plymouth-set-default-theme" => {
                let conf = sys.path("/etc/plymouth/plymouthd.conf");
                match argv.get(1) {
                    Some(t) => {
                        std::fs::write(conf, format!("[Daemon]\nTheme={t}\n")).unwrap();
                        Ok(String::new())
                    }
                    None => Ok(format!("{}\n", detect::ini_get(&std::fs::read_to_string(conf).unwrap_or_default(), "Daemon", "Theme").unwrap_or_default())),
                }
            }
            "grub-mkfont" => {
                std::fs::write(sys.path(&argv[4]), "pf2").unwrap();
                Ok(String::new())
            }
            _ => Ok(String::new()),
        }
    }
}

/// Applies as root without the staging-owner check (fixtures belong to
/// whoever runs the tests); the check has its own tests below.
fn apply(sys: &Sys, det: &Detection, approved: &Approved, runner: &dyn Runner) -> Result<Outcome, (i32, Outcome)> {
    super::apply(sys, det, approved, runner, None)
}

fn approve(sys: &Sys, req: plan::Request) -> Approved {
    let det = detect::detect(sys);
    let digest = build(&det, &req, None).unwrap().digest();
    Approved { request: req, digest }
}

fn read(sys: &Sys, p: &str) -> String {
    std::fs::read_to_string(sys.path(p)).unwrap_or_default()
}

#[test]
fn grub_on_arch_applies_backs_up_and_restores_byte_for_byte() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), true);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let theme = grub_stage(stage.path(), "mandara-vimix-1080p");
    std::os::unix::fs::symlink("/etc/shadow", theme.dir.join("shadow.png")).unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme, gfxmode: Some("1920x1080".into()) });
    let before_cfg = read(&sys, "/boot/grub/grub.cfg");
    let fake = Fake::new(&sys);
    let out = apply(&sys, &detect::detect(&sys), &approved, &fake).unwrap();
    assert!(out.ok);
    let installed = sys.path("/boot/grub/themes/mandara-vimix-1080p");
    assert!(installed.join("theme.txt").is_file());
    assert!(std::fs::symlink_metadata(installed.join("shadow.png")).is_err(), "links in a staged theme never get installed");
    let defaults = read(&sys, "/etc/default/grub");
    assert!(defaults.contains("GRUB_THEME=\"/boot/grub/themes/mandara-vimix-1080p/theme.txt\""));
    assert!(defaults.contains("GRUB_GFXMODE=\"1920x1080,auto\""));
    assert!(defaults.contains("GRUB_CMDLINE_LINUX_DEFAULT=\"loglevel=3 quiet\""));
    assert!(read(&sys, "/boot/grub/grub.cfg").contains("set theme=/boot/grub/themes/mandara-vimix-1080p/theme.txt"), "the menu was rebuilt with the theme");
    assert!(!sys.path("/boot/grub/.grub.cfg.mandara-new").exists(), "no scratch file is left");
    // Preflight build + check, then the real build + check.
    assert_eq!(fake.names(), ["grub-mkconfig", "grub-script-check", "grub-mkconfig", "grub-script-check"]);
    let record = latest(&sys).unwrap();
    assert_eq!(record.id, out.backup.clone().unwrap());
    assert_eq!(record.dirs[0].path, Path::new("/boot/grub/themes/mandara-vimix-1080p"));
    assert!(load_installed(&sys).dirs.contains(&record.dirs[0].path));
    // The record is readable by everyone; the copies by root only.
    use std::os::unix::fs::PermissionsExt as _;
    let bdir = sys.path(BACKUP_DIR).join(&record.id);
    assert_eq!(std::fs::metadata(bdir.join("record.json")).unwrap().permissions().mode() & 0o777, 0o644);
    assert_eq!(std::fs::metadata(bdir.join("file-0")).unwrap().permissions().mode() & 0o777, 0o600);

    let fake = Fake::new(&sys);
    let out = restore(&sys, "latest", &fake).unwrap();
    assert!(out.ok, "{}", out.message);
    assert_eq!(read(&sys, "/etc/default/grub"), ARCH_GRUB, "byte for byte");
    assert!(!installed.exists(), "the theme Mandara installed is removed");
    assert!(!read(&sys, "/boot/grub/grub.cfg").contains("mandara"), "the menu is rebuilt without it");
    assert_ne!(read(&sys, "/boot/grub/grub.cfg"), "", "{before_cfg}");
    assert_eq!(fake.names(), ["grub-mkconfig", "grub-script-check"]);
    assert!(latest(&sys).is_none(), "nothing left to restore");
    assert!(restore(&sys, "latest", &fake).is_err());
}

#[test]
fn grub_on_debian_writes_only_its_drop_in() {
    let root = tempfile::tempdir().unwrap();
    debian_grub(root.path(), true);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme: grub_stage(stage.path(), "mandara-image"), gfxmode: None });
    apply(&sys, &detect::detect(&sys), &approved, &Fake::new(&sys)).unwrap();
    assert_eq!(read(&sys, "/etc/default/grub"), DEBIAN_GRUB, "untouched");
    let dropin = read(&sys, "/etc/default/grub.d/99-mandara-boot-look.cfg");
    assert!(dropin.contains("GRUB_THEME=\"/boot/grub/themes/mandara-image/theme.txt\""));
    assert_eq!(read(&sys, "/boot/efi/EFI/debian/grub.cfg").lines().last(), Some("configfile $prefix/grub.cfg"), "the ESP stub is never touched");
    restore(&sys, "latest", &Fake::new(&sys)).unwrap();
    assert!(!sys.path("/etc/default/grub.d/99-mandara-boot-look.cfg").exists());
    assert!(sys.path("/etc/default/grub.d/init-select.cfg").exists());
}

#[test]
fn a_failed_check_puts_everything_back() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), false);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme: grub_stage(stage.path(), "mandara-x"), gfxmode: None });
    let cfg = read(&sys, "/boot/grub/grub.cfg");
    // The check of the real build (the second one) fails.
    let fake = Fake { fail: Some(("grub-script-check", 1)), ..Fake::new(&sys) };
    let (code, out) = apply(&sys, &detect::detect(&sys), &approved, &fake).unwrap_err();
    assert_eq!(code, EXIT_FAILED);
    assert!(out.message.contains("put back"), "{}", out.message);
    assert_eq!(read(&sys, "/etc/default/grub"), ARCH_GRUB);
    assert_eq!(read(&sys, "/boot/grub/grub.cfg"), cfg);
    assert!(!sys.path("/boot/grub/themes/mandara-x").exists());
    assert!(!sys.path("/boot/grub/.grub.cfg.mandara-new").exists());
    assert!(records(&sys).iter().all(|r| r.state == State::RolledBack));
    assert!(load_installed(&sys).dirs.is_empty());
    // A system whose menu can't be rebuilt at all: the preflight stops it
    // before anything changes.
    let fake = Fake { fail: Some(("grub-mkconfig", 0)), ..Fake::new(&sys) };
    assert!(apply(&sys, &detect::detect(&sys), &approved, &fake).is_err());
    assert_eq!(fake.names(), ["grub-mkconfig"]);
    assert_eq!(read(&sys, "/etc/default/grub"), ARCH_GRUB);
}

#[test]
fn a_different_plan_or_a_foreign_folder_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), false);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let mut approved = approve(&sys, plan::Request::MenuTheme { theme: grub_stage(stage.path(), "mandara-x"), gfxmode: None });
    approved.digest = "0".repeat(64);
    let fake = Fake::new(&sys);
    let (code, out) = apply(&sys, &detect::detect(&sys), &approved, &fake).unwrap_err();
    assert_eq!(code, EXIT_PLAN_CHANGED);
    assert!(out.plan.is_some(), "the new plan comes back to review");
    assert!(fake.calls.borrow().is_empty() && records(&sys).is_empty());
    // A theme folder of the same name that Mandara didn't install.
    std::fs::create_dir_all(sys.path("/boot/grub/themes/mandara-x")).unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme: grub_stage(stage.path(), "mandara-x"), gfxmode: None });
    let (_, out) = apply(&sys, &detect::detect(&sys), &approved, &Fake::new(&sys)).unwrap_err();
    assert!(out.message.contains("wasn't installed by Mandara"), "{}", out.message);
    assert_eq!(read(&sys, "/etc/default/grub"), ARCH_GRUB);
}

#[test]
fn a_staged_theme_is_checked_again_on_the_root_side() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), false);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let theme = grub_stage(stage.path(), "mandara-x");
    let approved = approve(&sys, plan::Request::MenuTheme { theme: theme.clone(), gfxmode: None });
    // Swapped after you approved it: it now points outside itself.
    std::fs::write(theme.dir.join("theme.txt"), "desktop-image: \"../../../etc/shadow\"\n").unwrap();
    assert!(apply(&sys, &detect::detect(&sys), &approved, &Fake::new(&sys)).is_err());
    assert_eq!(read(&sys, "/etc/default/grub"), ARCH_GRUB);
}

#[test]
fn limine_look_applies_around_the_entries_and_restores_your_later_edits() {
    let root = tempfile::tempdir().unwrap();
    cachyos_limine(root.path(), true);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let wall = stage.path().join("wallpaper.png");
    image::RgbaImage::new(4, 4).save(&wall).unwrap();
    let style = LimineStyle { wallpaper: Some(wall), backdrop: Some("0b1026".into()), branding_colour: Some("7cd5c4".into()), ..Default::default() };
    let approved = approve(&sys, plan::Request::LimineStyle { style });
    let fake = Fake::new(&sys);
    apply(&sys, &detect::detect(&sys), &approved, &fake).unwrap();
    let conf = read(&sys, "/boot/limine.conf");
    assert!(conf.contains("wallpaper: boot():/mandara-boot-look/wallpaper.png") && conf.contains("backdrop: 0b1026"));
    assert!(conf.ends_with(LIMINE_CONF.split_once("\n\n").unwrap().1), "the entries are untouched");
    assert!(sys.path("/boot/mandara-boot-look/wallpaper.png").is_file());
    assert_eq!(fake.names(), ["limine-enroll-config"], "the config's hash is enrolled again");
    // You edit the config afterwards; Restore keeps your edit.
    let edited = conf.replacen("timeout: 5", "timeout: 9", 1);
    std::fs::write(sys.path("/boot/limine.conf"), &edited).unwrap();
    let fake = Fake::new(&sys);
    let out = restore(&sys, "latest", &fake).unwrap();
    assert!(out.message.contains("only Mandara's lines"), "{}", out.message);
    assert_eq!(read(&sys, "/boot/limine.conf"), LIMINE_CONF.replacen("timeout: 5", "timeout: 9", 1));
    assert!(!sys.path("/boot/mandara-boot-look/wallpaper.png").exists());
    assert_eq!(fake.names(), ["limine-enroll-config"]);
}

#[test]
fn splash_applies_with_the_right_initramfs_tool_and_rolls_back_a_failed_rebuild() {
    let root = tempfile::tempdir().unwrap();
    cachyos_limine(root.path(), false);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let approved = approve(&sys, plan::Request::Splash { theme: SplashChoice::Staged(plymouth_stage(stage.path(), "mandara-splash")) });
    let fake = Fake::new(&sys);
    apply(&sys, &detect::detect(&sys), &approved, &fake).unwrap();
    assert!(sys.path("/usr/share/plymouth/themes/mandara-splash/mandara-splash.plymouth").is_file());
    assert_eq!(detect::ini_get(&read(&sys, "/etc/plymouth/plymouthd.conf"), "Daemon", "Theme").as_deref(), Some("mandara-splash"));
    assert_eq!(fake.names(), ["plymouth-set-default-theme", "plymouth-set-default-theme", "plymouth-set-default-theme", "limine-mkinitcpio"]);
    let fake = Fake::new(&sys);
    restore(&sys, "latest", &fake).unwrap();
    assert_eq!(detect::ini_get(&read(&sys, "/etc/plymouth/plymouthd.conf"), "Daemon", "Theme").as_deref(), Some("wolf"));
    assert!(!sys.path("/usr/share/plymouth/themes/mandara-splash").exists());
    assert!(fake.names().contains(&"limine-mkinitcpio".to_string()), "the initramfs is rebuilt with the old splash");

    // The rebuild fails: the old theme comes back and the initramfs is
    // rebuilt again from it.
    let approved = approve(&sys, plan::Request::Splash { theme: SplashChoice::Staged(plymouth_stage(stage.path(), "mandara-splash")) });
    let fake = Fake { fail: Some(("limine-mkinitcpio", 0)), ..Fake::new(&sys) };
    assert!(apply(&sys, &detect::detect(&sys), &approved, &fake).is_err());
    assert_eq!(detect::ini_get(&read(&sys, "/etc/plymouth/plymouthd.conf"), "Daemon", "Theme").as_deref(), Some("wolf"));
    assert_eq!(fake.names().iter().filter(|n| *n == "limine-mkinitcpio").count(), 2);
    assert!(!sys.path("/usr/share/plymouth/themes/mandara-splash").exists());
}

#[test]
fn refind_include_applies_and_restores() {
    let root = tempfile::tempdir().unwrap();
    refind(root.path());
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let d = stage.path().join("rEFInd-minimal");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("theme.conf"), "banner themes/rEFInd-minimal/background.png\n").unwrap();
    std::fs::write(d.join("background.png"), "p").unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme: Staged { name: "rEFInd-minimal".into(), dir: d, include: Some("theme.conf".into()) }, gfxmode: None });
    let before = read(&sys, "/boot/EFI/refind/refind.conf");
    apply(&sys, &detect::detect(&sys), &approved, &Fake::new(&sys)).unwrap();
    assert!(read(&sys, "/boot/EFI/refind/refind.conf").contains("include themes/rEFInd-minimal/theme.conf"));
    assert!(sys.path("/boot/EFI/refind/themes/rEFInd-minimal/background.png").is_file());
    restore(&sys, "latest", &Fake::new(&sys)).unwrap();
    assert_eq!(read(&sys, "/boot/EFI/refind/refind.conf"), before);
}

#[test]
fn applying_again_keeps_the_older_version_for_restore() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), false);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let theme = grub_stage(stage.path(), "mandara-image");
    apply(&sys, &detect::detect(&sys), &approve(&sys, plan::Request::MenuTheme { theme: theme.clone(), gfxmode: None }), &Fake::new(&sys)).unwrap();
    std::fs::write(theme.dir.join("background.png"), "second").unwrap();
    // Same second: the second backup gets its own id.
    apply(&sys, &detect::detect(&sys), &approve(&sys, plan::Request::MenuTheme { theme, gfxmode: None }), &Fake::new(&sys)).unwrap();
    assert_eq!(read(&sys, "/boot/grub/themes/mandara-image/background.png"), "second");
    assert_eq!(records(&sys).len(), 2);
    restore(&sys, "latest", &Fake::new(&sys)).unwrap();
    assert_eq!(read(&sys, "/boot/grub/themes/mandara-image/background.png"), "p", "the first version is back");
    restore(&sys, "latest", &Fake::new(&sys)).unwrap();
    assert!(!sys.path("/boot/grub/themes/mandara-image").exists());
    assert_eq!(read(&sys, "/etc/default/grub"), ARCH_GRUB);
}

#[test]
fn only_fixed_actions_parse() {
    use std::os::unix::ffi::OsStringExt as _;
    let args = |a: &[&str]| a.iter().map(OsString::from).collect::<Vec<_>>();
    assert_eq!(Action::parse(&args(&["apply", "/home/u/r.json"])), Ok((Action::Apply("/home/u/r.json".into()), None)));
    assert_eq!(Action::parse(&args(&["restore", "latest"])), Ok((Action::Restore("latest".into()), None)));
    assert_eq!(Action::parse(&args(&["restore", "20261111-101010-menu", "--op", "19a2b3c4-7f"])), Ok((Action::Restore("20261111-101010-menu".into()), Some("19a2b3c4-7f".into()))));
    // A request file named in another encoding.
    let odd = OsString::from_vec(b"/home/\xe9l\xe8ve/r.json".to_vec());
    assert_eq!(Action::parse(&[OsString::from("apply"), odd.clone(), OsString::from("--op"), OsString::from("19a2b3c4-7f")]), Ok((Action::Apply(PathBuf::from(odd)), Some("19a2b3c4-7f".into()))));
    for bad in [&["apply", "relative.json"][..], &["restore", "../x"], &["run", "id"], &["apply"], &["apply", "/a", "/b"], &[], &["restore", "latest", "--op", "../../x"], &["restore", "latest", "--op"], &["restore", "latest", "--op", "short"], &["--op", "19a2b3c4-7f"]] {
        assert!(Action::parse(&args(bad)).is_err(), "{bad:?}");
    }
    assert!(Action::parse(&[OsString::from("restore"), OsString::from_vec(b"\xff".to_vec())]).is_err());
    assert_eq!(stamp(0), "19700101-000000");
    assert_eq!(stamp(1_794_355_200), "20261111-000000");
    assert_eq!(stamp(951_782_400 + 3_661), "20000229-010101");
    let _ = file;
}

/// A config kept elsewhere and linked into `/etc` is changed where it
/// lives, put back where it lives, and stays a link throughout.
#[test]
fn a_symlinked_config_stays_a_link_through_apply_and_restore() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), true);
    let sys = Sys::under(root.path());
    let link = sys.path("/etc/default/grub");
    let kept = sys.path("/etc/default/grub.real");
    std::fs::rename(&link, &kept).unwrap();
    std::os::unix::fs::symlink("grub.real", &link).unwrap();
    let stage = tempfile::tempdir().unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme: grub_stage(stage.path(), "mandara-vimix-1080p"), gfxmode: None });
    let out = apply(&sys, &detect::detect(&sys), &approved, &Fake::new(&sys)).unwrap();
    assert!(out.ok);
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link survived the apply");
    assert!(std::fs::read_to_string(&kept).unwrap().contains("GRUB_THEME="), "the file it points to was changed");
    assert!(restore(&sys, "latest", &Fake::new(&sys)).unwrap().ok);
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "and the restore");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), ARCH_GRUB, "byte for byte");
}

/// A failed apply puts a symlinked config back the same way.
#[test]
fn a_failed_apply_keeps_a_symlinked_config_a_link() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), true);
    let sys = Sys::under(root.path());
    let link = sys.path("/etc/default/grub");
    let kept = sys.path("/etc/default/grub.real");
    std::fs::rename(&link, &kept).unwrap();
    std::os::unix::fs::symlink("grub.real", &link).unwrap();
    let stage = tempfile::tempdir().unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme: grub_stage(stage.path(), "mandara-vimix-1080p"), gfxmode: None });
    let mut fake = Fake::new(&sys);
    fake.fail = Some(("grub-script-check", 1));
    assert!(apply(&sys, &detect::detect(&sys), &approved, &fake).is_err());
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), ARCH_GRUB);
}

/// Root copies a staged theme only from the account that asked, never
/// from a folder the request names but someone else owns.
#[test]
fn a_staged_theme_must_belong_to_the_account_that_asked() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), true);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme: grub_stage(stage.path(), "mandara-vimix-1080p"), gfxmode: None });
    let me = rustix::process::getuid().as_raw();
    let (code, out) = super::apply(&sys, &detect::detect(&sys), &approved, &Fake::new(&sys), Some(me + 1)).unwrap_err();
    assert_eq!(code, EXIT_FAILED);
    assert!(out.message.contains("doesn't belong"), "{}", out.message);
    assert!(load_installed(&sys).dirs.is_empty(), "nothing was installed");
    assert!(super::apply(&sys, &detect::detect(&sys), &approved, &Fake::new(&sys), Some(me)).unwrap().ok);
}

/// The request file is read with its bound whatever it claims, and only
/// when it is a regular file the account that asked owns. Nothing about
/// it can make the root side wait.
#[test]
fn request_files_are_bounded_regular_and_never_wait() {
    let dir = tempfile::tempdir().unwrap();
    let me = rustix::process::getuid().as_raw();
    let approved = Approved { request: Request::LimineStyle { style: LimineStyle { backdrop: Some("101010".into()), ..Default::default() } }, digest: "ab".repeat(32) };
    let good = dir.path().join("good.json");
    std::fs::write(&good, serde_json::to_vec(&approved).unwrap()).unwrap();
    assert_eq!(read_request(&good, Some(me)).unwrap(), approved);
    assert!(read_request(&good, Some(me + 1)).unwrap_err().contains("doesn't belong"), "someone else's file");
    let big = dir.path().join("big.json");
    std::fs::write(&big, vec![b' '; REQUEST_MAX as usize + 1]).unwrap();
    assert!(read_request(&big, Some(me)).is_err());
    // A folder, and a FIFO nobody writes to (opening it to read would
    // wait forever): both refused at once.
    let fifo = dir.path().join("fifo");
    rustix::fs::mknodat(rustix::fs::CWD, &fifo, rustix::fs::FileType::Fifo, rustix::fs::Mode::from_raw_mode(0o600), 0).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let (folder, pipe) = (dir.path().to_path_buf(), fifo.clone());
    std::thread::spawn(move || {
        let _ = tx.send((read_request(&folder, Some(me)).is_err(), read_request(&pipe, Some(me)).is_err()));
    });
    assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)).expect("reading the request waited"), (true, true));
}

/// Only one apply or restore runs at a time: a second is refused while
/// the first holds the lock, and allowed once it ended.
#[test]
fn changes_run_one_at_a_time() {
    let root = tempfile::tempdir().unwrap();
    let sys = Sys::under(root.path());
    let first = exclusive(&sys).unwrap();
    assert!(exclusive(&sys).unwrap_err().contains("still running"));
    drop(first);
    assert!(exclusive(&sys).is_ok());
}

/// The lock is a file only its owner (root, for real) can open: the state
/// folder everyone may read is never what is locked, an existing lock file
/// is made private again, and a link in its place is refused.
#[test]
fn the_lock_is_private_to_the_root_side() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().unwrap();
    let sys = Sys::under(root.path());
    let state = sys.path(STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Someone holding the readable state folder holds up nothing.
    let folder = std::fs::File::open(&state).unwrap();
    folder.try_lock().unwrap();
    let lock = exclusive(&sys).unwrap();
    let meta = std::fs::metadata(state.join(LOCK_NAME)).unwrap();
    assert!(meta.is_file() && meta.permissions().mode() & 0o777 == 0o600, "{:o}", meta.permissions().mode());
    drop(lock);
    std::fs::set_permissions(state.join(LOCK_NAME), std::fs::Permissions::from_mode(0o644)).unwrap();
    drop(exclusive(&sys).unwrap());
    assert_eq!(std::fs::metadata(state.join(LOCK_NAME)).unwrap().permissions().mode() & 0o777, 0o600);
    std::fs::remove_file(state.join(LOCK_NAME)).unwrap();
    std::os::unix::fs::symlink(root.path().join("elsewhere"), state.join(LOCK_NAME)).unwrap();
    assert!(exclusive(&sys).is_err(), "a link is never followed");
    assert!(!root.path().join("elsewhere").exists());
}

/// Every operation that names an id is noted: running while it holds the
/// lock, then its outcome, a refusal included; a caller that stopped
/// waiting reads how it ended.
#[test]
fn operations_are_noted_from_start_to_outcome() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), false);
    let sys = Sys::under(root.path());
    let me = rustix::process::getuid().as_raw();
    let stage = tempfile::tempdir().unwrap();
    let approved = approve(&sys, plan::Request::MenuTheme { theme: grub_stage(stage.path(), "mandara-image"), gfxmode: None });
    let file = stage.path().join("request.json");
    std::fs::write(&file, serde_json::to_vec(&approved).unwrap()).unwrap();
    let finished = |op: &str| match operation(&sys, op) {
        OpState::Finished(o) => o,
        other => panic!("{op}: {other:?}"),
    };
    // While it runs (the lock held), the note says so.
    let peek = Peek { inner: Fake::new(&sys), op: "19a2b3c4-01", seen: RefCell::new(Vec::new()) };
    let (code, outcome) = run(&sys, Action::Apply(file.clone()), Some("19a2b3c4-01"), me, &peek);
    assert_eq!(code, EXIT_OK, "{}", outcome.message);
    let seen = peek.seen.borrow();
    assert!(!seen.is_empty() && seen.iter().all(|s| *s == "running"), "{seen:?}");
    let noted = finished("19a2b3c4-01");
    assert!(noted.ok && noted.backup.is_some() && noted.backup == outcome.backup);
    // Refused while another change runs: noted, never left "running".
    let lock = exclusive(&sys).unwrap();
    let (code, _) = run(&sys, Action::Restore("latest".into()), Some("19a2b3c4-02"), me, &Fake::new(&sys));
    assert_eq!(code, EXIT_FAILED);
    assert!(finished("19a2b3c4-02").message.contains("still running"));
    drop(lock);
    // A request that can't be read: noted as well.
    let (code, _) = run(&sys, Action::Apply(stage.path().join("absent.json")), Some("19a2b3c4-03"), me, &Fake::new(&sys));
    assert_eq!(code, EXIT_USAGE);
    assert!(!finished("19a2b3c4-03").ok);
    // The restore runs, and its note says so; no id, no note.
    let (code, _) = run(&sys, Action::Restore("latest".into()), Some("19a2b3c4-04"), me, &Fake::new(&sys));
    assert_eq!(code, EXIT_OK);
    assert!(finished("19a2b3c4-04").ok);
    assert_eq!(run(&sys, Action::Restore("latest".into()), None, me, &Fake::new(&sys)).0, EXIT_FAILED, "nothing left to restore");
    assert_eq!(operations(&sys).len(), 4);
}

/// Runs the tools like [`Fake`] and reads the operation's note at each.
struct Peek<'a> {
    inner: Fake<'a>,
    op: &'static str,
    seen: RefCell<Vec<&'static str>>,
}

impl Runner for Peek<'_> {
    fn run(&self, argv: &[String]) -> Result<String, String> {
        self.seen.borrow_mut().push(operation(self.inner.sys, self.op).name());
        self.inner.run(argv)
    }
}

/// Only the newest notes are kept.
#[test]
fn operation_notes_are_bounded() {
    let root = tempfile::tempdir().unwrap();
    let sys = Sys::under(root.path());
    let outcome = Outcome { ok: true, backup: None, message: String::new(), plan: None };
    for n in 0..OPERATIONS_KEPT + 3 {
        note(&sys, &format!("19a2b3c4-{n:03}"), &Note::Finished { outcome: outcome.clone() }, false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let kept = operations(&sys);
    assert_eq!(kept.len(), OPERATIONS_KEPT);
    assert_eq!(kept[0].0, format!("19a2b3c4-{:03}", OPERATIONS_KEPT + 2), "the newest stays");
}

/// A change that still runs keeps its note however many others end
/// meanwhile (each refused while it holds the lock): its caller can still
/// follow it, and `boot status` still lists it.
#[test]
fn a_running_change_keeps_its_note_while_others_end() {
    let root = tempfile::tempdir().unwrap();
    let sys = Sys::under(root.path());
    let me = rustix::process::getuid().as_raw();
    assert_eq!(note(&sys, "19a2b3c4-run", &Note::Running { pid: std::process::id(), started: now(), boot: boot_id() }, false), Noted::Written);
    let lock = exclusive(&sys).unwrap();
    for n in 0..OPERATIONS_KEPT + 4 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        let (code, _) = run(&sys, Action::Restore("latest".into()), Some(&format!("19a2b3c4-{n:03}")), me, &Fake::new(&sys));
        assert_eq!(code, EXIT_FAILED);
    }
    drop(lock);
    assert!(matches!(operation(&sys, "19a2b3c4-run"), OpState::Running), "the running change is still noted");
    let listed = operations(&sys);
    assert_eq!(listed.len(), OPERATIONS_KEPT + 1, "the ended ones stay bounded");
    assert!(listed.iter().any(|(op, s)| op == "19a2b3c4-run" && s.name() == "running"));
    // Once it ended (its root side is gone), it is pruned like any other.
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    note(&sys, "19a2b3c4-run", &Note::Running { pid: dead, started: now(), boot: boot_id() }, true);
    std::thread::sleep(std::time::Duration::from_millis(5));
    note(&sys, "19a2b3c4-last", &Note::Finished { outcome: Outcome { ok: true, backup: None, message: String::new(), plan: None } }, false);
    let listed = operations(&sys);
    assert_eq!(listed.len(), OPERATIONS_KEPT, "counted with the others once it ended");
    assert!(listed.iter().any(|(op, s)| op == "19a2b3c4-run" && s.name() == "interrupted"));
}

/// An id names one change. A second invocation given an id another one
/// noted itself under (refused by the lock, refused for the id itself, or
/// reading a request that isn't there) leaves that note as it was, and
/// changes nothing.
#[test]
fn a_change_id_belongs_to_the_first_change_noted_under_it() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), false);
    let sys = Sys::under(root.path());
    let me = rustix::process::getuid().as_raw();
    let op = "19a2b3c4-dup";
    let running = || matches!(operation(&sys, op), OpState::Running);
    assert_eq!(note(&sys, op, &Note::Running { pid: std::process::id(), started: now(), boot: boot_id() }, false), Noted::Written);
    // Refused by the lock the first one holds.
    let lock = exclusive(&sys).unwrap();
    let (code, outcome) = run(&sys, Action::Restore("latest".into()), Some(op), me, &Fake::new(&sys));
    assert!(code == EXIT_FAILED && outcome.message.contains("still running"), "{}", outcome.message);
    assert!(running(), "the first change's note stays");
    drop(lock);
    // Refused for the id itself, before anything changes.
    let fake = Fake::new(&sys);
    let (code, outcome) = run(&sys, Action::Restore("latest".into()), Some(op), me, &fake);
    assert!(code == EXIT_USAGE && outcome.message.contains("already in use"), "{}", outcome.message);
    assert!(fake.calls.borrow().is_empty() && running());
    // A request that can't be read.
    let (code, _) = run(&sys, Action::Apply(root.path().join("absent.json")), Some(op), me, &Fake::new(&sys));
    assert_eq!(code, EXIT_USAGE);
    assert!(running());
    // An id whose change ended keeps that outcome too.
    let done = Outcome { ok: true, backup: Some("20261216-101010-menu".into()), message: "the first".into(), plan: None };
    note(&sys, op, &Note::Finished { outcome: done }, true);
    let (code, _) = run(&sys, Action::Restore("latest".into()), Some(op), me, &Fake::new(&sys));
    assert_eq!(code, EXIT_USAGE);
    let OpState::Finished(kept) = operation(&sys, op) else { panic!() };
    assert_eq!((kept.message.as_str(), kept.backup.as_deref()), ("the first", Some("20261216-101010-menu")));
    // No scratch file of the exclusive writes is left beside the notes.
    let names: Vec<String> = std::fs::read_dir(sys.path(OPERATIONS_DIR)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, [format!("{op}.json")]);
}

/// A theme folder is replaced whole or not at all: a copy that fails
/// (here a file over the theme limits) leaves the folder that was there as
/// it was, never half a theme, and nothing beside it.
#[test]
fn a_theme_folder_is_replaced_whole_or_not_at_all() {
    let root = tempfile::tempdir().unwrap();
    let themes = root.path().join("themes");
    let real = themes.join("mandara-image");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("theme.txt"), "old").unwrap();
    std::fs::write(real.join("background.png"), "old picture").unwrap();
    let broken = root.path().join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("theme.txt"), "new").unwrap();
    std::fs::File::create(broken.join("huge.png")).unwrap().set_len(archive::INSTALL_LIMITS.file_bytes + 1).unwrap();
    assert!(replace_dir(&broken, &real).is_err());
    assert_eq!((std::fs::read_to_string(real.join("theme.txt")).unwrap(), std::fs::read_to_string(real.join("background.png")).unwrap()), ("old".into(), "old picture".into()));
    let beside = |dir: &Path| -> Vec<String> { std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect() };
    assert_eq!(beside(&themes), ["mandara-image"]);
    // A copy that works replaces every file, and the older ones go.
    let good = root.path().join("good");
    std::fs::create_dir_all(&good).unwrap();
    std::fs::write(good.join("theme.txt"), "new").unwrap();
    replace_dir(&good, &real).unwrap();
    assert_eq!(archive::files(&real), [PathBuf::from("theme.txt")]);
    assert_eq!(std::fs::read_to_string(real.join("theme.txt")).unwrap(), "new");
    assert_eq!(beside(&themes), ["mandara-image"]);
    // Where nothing was, it is made.
    replace_dir(&good, &themes.join("other")).unwrap();
    assert!(themes.join("other/theme.txt").is_file());
}

/// A restore whose older theme can't be copied back fails with the
/// installed theme still whole.
#[test]
fn a_restore_that_cant_copy_the_older_theme_keeps_the_current_one() {
    let root = tempfile::tempdir().unwrap();
    arch_grub(root.path(), false);
    let sys = Sys::under(root.path());
    let stage = tempfile::tempdir().unwrap();
    let theme = grub_stage(stage.path(), "mandara-image");
    apply(&sys, &detect::detect(&sys), &approve(&sys, plan::Request::MenuTheme { theme: theme.clone(), gfxmode: None }), &Fake::new(&sys)).unwrap();
    std::fs::write(theme.dir.join("background.png"), "second").unwrap();
    let second = apply(&sys, &detect::detect(&sys), &approve(&sys, plan::Request::MenuTheme { theme, gfxmode: None }), &Fake::new(&sys)).unwrap();
    let backup = sys.path(BACKUP_DIR).join(second.backup.unwrap());
    let previous = records(&sys)[0].dirs[0].previous.clone().unwrap();
    std::fs::File::create(backup.join(previous).join("huge.png")).unwrap().set_len(archive::INSTALL_LIMITS.file_bytes + 1).unwrap();
    assert!(restore(&sys, "latest", &Fake::new(&sys)).is_err());
    let installed = sys.path("/boot/grub/themes/mandara-image");
    assert_eq!(read(&sys, "/boot/grub/themes/mandara-image/background.png"), "second", "the current theme is whole");
    assert!(installed.join("theme.txt").is_file());
    let beside: Vec<String> = std::fs::read_dir(installed.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(beside, ["mandara-image"]);
}
