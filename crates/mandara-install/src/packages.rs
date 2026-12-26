//! What `mandara install` installs on each distribution family.
//!
//! * **run** — runtime libraries (always; a failure stops the install);
//! * **build** — the toolchain for source builds (`--from-source` only);
//! * **opt** — fonts (every interface language's script: Arabic, Persian
//!   and Urdu, CJK, Devanagari, Bengali and Telugu; distributions that split Noto
//!   by script list each one), desktop portals, extra Vulkan drivers,
//!   colour emoji, icons, `xdg-utils`, Bash for imported app setup, the
//!   optional backup, Flatpak and filesystem-maintenance command-line tools,
//!   and `ffmpeg` (converts MP4 / VP9 video wallpapers to AV1 once);
//! * **svc** — the system services Studio and the plugins talk to, the same
//!   set on every family: AccountsService (Users), GeoClue (location), the
//!   freedesktop sound theme (event sounds), UDisks2 (drives), UPower +
//!   power-profiles-daemon (battery, profiles), i2c-tools (DDC/CI monitor
//!   brightness), NetworkManager + its OpenVPN plugin (Network panel,
//!   `.ovpn` import), PipeWire + WirePlumber (sound; plus, where a
//!   distribution splits them out, the filter-chain biquads and `pw-cli`
//!   the opt-in equalizer runs on), BlueZ (Bluetooth),
//!   polkit (admin prompts) and GNOME Keyring with its PAM module (secrets
//!   unlocked at login, also used by Translator and Home Assistant);
//! * **greeter** — Mandara Login's runtime: greetd and the cage kiosk.
//!
//! Graphics packages cover Vulkan and OpenGL. A VM's accelerated OpenGL
//! driver remains useful when its Vulkan driver renders on the CPU.
//!
//! The optional command agent uses the binary's CPU inference engines and
//! separately downloaded models. It needs no system inference server or GPU
//! package; installing Mandara never downloads or enables those models.
//!
//! opt and svc are tried one package at a time, so a name a release doesn't
//! carry never blocks the rest. Gentoo names are full atoms
//! (`category/name`).
//!
//! FreeBSD (names checked against the FreeBSD:14:amd64 `latest` and the
//! FreeBSD:15:amd64 `quarterly` package catalogues) has no
//! NetworkManager, BlueZ, UDisks2 or power-profiles-daemon: Studio locks
//! those panels there. Its services
//! are D-Bus, seatd (seat access for the compositor), ConsoleKit2
//! (sessions, which polkit tracks, and the login screen's power buttons
//! through Mandara's polkit rule), BSDisks (UDisks2's interface) and
//! PipeWire with its OSS plugin. greetd isn't packaged for FreeBSD yet
//! (`docs/login-manager.md` builds it). Fonts: Alexandria and JetBrains
//! Mono ship inside Mandara (JetBrains Mono's package is added too); Inter
//! has no package of its own, only inside `google-fonts` (1.1 GiB), which
//! is left to the user: Latin text falls back to Alexandria. Arabic is set
//! in Alexandria, with Noto Sans Arabic (`noto-sans-arabic`) behind it.

use crate::family::Family;

/// One family's package groups.
#[derive(Debug)]
pub struct PackageSet {
    pub run: &'static [&'static str],
    pub build: &'static [&'static str],
    pub opt: &'static [&'static str],
    pub svc: &'static [&'static str],
    pub greeter: &'static [&'static str],
}

impl PackageSet {
    /// Every group, labelled (tests and `--dry-run` listings).
    pub fn groups(&self) -> [(&'static str, &'static [&'static str]); 5] {
        [("run", self.run), ("build", self.build), ("opt", self.opt), ("svc", self.svc), ("greeter", self.greeter)]
    }
}

const GREETD_CAGE: &[&str] = &["greetd", "cage"];

const ARCH: PackageSet = PackageSet {
    run: &["libxkbcommon", "wayland", "vulkan-icd-loader", "mesa", "fontconfig", "freetype2"],
    build: &["base-devel", "git", "curl", "pkgconf", "cmake"],
    opt: &["restic", "ffmpeg", "flatpak", "btrfs-progs", "util-linux", "bash", "xdg-desktop-portal", "xdg-desktop-portal-gtk", "noto-fonts", "noto-fonts-cjk", "inter-font", "ttf-jetbrains-mono", "pipewire-pulse", "pacman-contrib", "noto-fonts-emoji", "papirus-icon-theme", "xdg-utils"],
    svc: &["accountsservice", "geoclue", "sound-theme-freedesktop", "udisks2", "upower", "power-profiles-daemon", "i2c-tools", "networkmanager-openvpn", "pipewire", "pipewire-audio", "wireplumber", "networkmanager", "bluez", "bluez-utils", "polkit", "gnome-keyring"],
    greeter: GREETD_CAGE,
};

const DEBIAN: PackageSet = PackageSet {
    run: &["libxkbcommon0", "libwayland-client0", "libvulkan1", "mesa-vulkan-drivers", "libfontconfig1", "libfreetype6", "ca-certificates"],
    build: &["build-essential", "git", "curl", "pkg-config", "cmake", "libxkbcommon-dev", "libwayland-dev", "libfontconfig-dev", "libfreetype-dev"],
    opt: &["restic", "ffmpeg", "flatpak", "btrfs-progs", "util-linux", "bash", "xdg-desktop-portal", "xdg-desktop-portal-gtk", "fonts-noto-core", "fonts-noto-cjk", "fonts-inter", "fonts-jetbrains-mono", "pipewire-pulse", "fonts-noto-color-emoji", "papirus-icon-theme", "xdg-utils"],
    svc: &["accountsservice", "geoclue-2.0", "sound-theme-freedesktop", "udisks2", "upower", "power-profiles-daemon", "i2c-tools", "network-manager-openvpn", "pipewire", "wireplumber", "network-manager", "bluez", "polkitd", "pkexec", "gnome-keyring", "libpam-gnome-keyring"],
    greeter: GREETD_CAGE,
};

const FEDORA: PackageSet = PackageSet {
    run: &["libxkbcommon", "libwayland-client", "vulkan-loader", "mesa-vulkan-drivers", "fontconfig", "freetype"],
    build: &["gcc", "gcc-c++", "make", "git", "curl", "pkgconf-pkg-config", "cmake", "libxkbcommon-devel", "wayland-devel", "fontconfig-devel", "freetype-devel"],
    opt: &["restic", "ffmpeg-free", "flatpak", "btrfs-progs", "util-linux", "bash", "xdg-desktop-portal", "xdg-desktop-portal-gtk", "google-noto-sans-fonts", "google-noto-sans-arabic-fonts", "google-noto-sans-devanagari-fonts", "google-noto-sans-bengali-fonts", "google-noto-sans-telugu-fonts", "google-noto-sans-cjk-fonts", "rsms-inter-fonts", "jetbrains-mono-fonts", "pipewire-pulseaudio", "google-noto-color-emoji-fonts", "papirus-icon-theme", "xdg-utils"],
    svc: &["accountsservice", "geoclue2", "sound-theme-freedesktop", "udisks2", "upower", "power-profiles-daemon", "i2c-tools", "NetworkManager-openvpn", "pipewire", "pipewire-utils", "wireplumber", "NetworkManager", "bluez", "polkit", "gnome-keyring", "gnome-keyring-pam"],
    greeter: GREETD_CAGE,
};

const SUSE: PackageSet = PackageSet {
    run: &["libxkbcommon0", "libwayland-client0", "libvulkan1", "Mesa-vulkan-device-select", "fontconfig", "libfreetype6"],
    build: &["gcc", "gcc-c++", "make", "git", "curl", "pkgconf", "cmake", "libxkbcommon-devel", "wayland-devel", "fontconfig-devel", "freetype2-devel"],
    opt: &["restic", "ffmpeg", "flatpak", "btrfsprogs", "util-linux", "bash", "xdg-desktop-portal", "xdg-desktop-portal-gtk", "google-noto-sans-fonts", "noto-sans-arabic-fonts", "noto-sans-devanagari-fonts", "noto-sans-bengali-fonts", "noto-sans-telugu-fonts", "noto-sans-cjk-fonts", "inter-fonts", "jetbrains-mono-fonts", "pipewire-pulseaudio", "libvulkan_radeon", "libvulkan_intel", "noto-coloremoji-fonts", "papirus-icon-theme", "xdg-utils"],
    svc: &["accountsservice", "geoclue2", "sound-theme-freedesktop", "udisks2", "upower", "power-profiles-daemon", "i2c-tools", "NetworkManager-openvpn", "pipewire", "wireplumber", "NetworkManager", "bluez", "polkit", "gnome-keyring", "gnome-keyring-pam"],
    greeter: GREETD_CAGE,
};

// PipeWire itself is in svc, not repeated in opt.
const VOID: PackageSet = PackageSet {
    run: &["libxkbcommon", "wayland", "vulkan-loader", "mesa-dri", "fontconfig", "freetype"],
    build: &["base-devel", "git", "curl", "pkg-config", "cmake", "libxkbcommon-devel", "wayland-devel", "fontconfig-devel", "freetype-devel"],
    opt: &["restic", "ffmpeg", "flatpak", "btrfs-progs", "util-linux", "bash", "xdg-desktop-portal", "xdg-desktop-portal-gtk", "noto-fonts-ttf", "noto-fonts-cjk", "font-inter", "font-jetbrains-mono", "mesa-vulkan-radeon", "mesa-vulkan-intel", "noto-fonts-emoji", "papirus-icon-theme", "xdg-utils"],
    svc: &["accountsservice", "geoclue2", "sound-theme-freedesktop", "udisks2", "upower", "power-profiles-daemon", "i2c-tools", "NetworkManager-openvpn", "pipewire", "wireplumber", "NetworkManager", "bluez", "polkit", "gnome-keyring"],
    greeter: GREETD_CAGE,
};

const ALPINE: PackageSet = PackageSet {
    run: &["libxkbcommon", "wayland-libs-client", "vulkan-loader", "mesa-dri-gallium", "fontconfig", "freetype"],
    build: &["build-base", "git", "curl", "pkgconf", "cmake", "libxkbcommon-dev", "wayland-dev", "fontconfig-dev", "freetype-dev"],
    opt: &["restic", "ffmpeg", "flatpak", "btrfs-progs", "fstrim", "bash", "xdg-desktop-portal", "xdg-desktop-portal-gtk", "font-noto", "font-noto-arabic", "font-noto-devanagari", "font-noto-bengali", "font-noto-telugu", "font-noto-cjk", "font-inter", "font-jetbrains-mono", "mesa-vulkan-ati", "mesa-vulkan-intel", "pipewire-pulse", "font-noto-emoji", "papirus-icon-theme", "xdg-utils"],
    svc: &["accountsservice", "geoclue", "sound-theme-freedesktop", "udisks2", "upower", "power-profiles-daemon", "i2c-tools", "networkmanager-openvpn", "pipewire", "pipewire-filter-graph", "pipewire-filter-graph-builtin", "pipewire-tools", "wireplumber", "networkmanager", "bluez", "polkit", "gnome-keyring"],
    greeter: GREETD_CAGE,
};

const GENTOO: PackageSet = PackageSet {
    run: &["x11-libs/libxkbcommon", "dev-libs/wayland", "media-libs/vulkan-loader", "media-libs/mesa", "media-libs/fontconfig", "media-libs/freetype"],
    build: &["dev-vcs/git", "net-misc/curl", "virtual/pkgconfig", "dev-build/cmake"],
    opt: &["app-backup/restic", "media-video/ffmpeg", "sys-apps/flatpak", "sys-fs/btrfs-progs", "sys-apps/util-linux", "app-shells/bash", "sys-apps/xdg-desktop-portal", "sys-apps/xdg-desktop-portal-gtk", "media-fonts/noto", "media-fonts/noto-cjk", "media-fonts/inter", "media-fonts/jetbrains-mono", "media-fonts/noto-emoji", "x11-themes/papirus-icon-theme", "x11-misc/xdg-utils"],
    svc: &[
        "sys-apps/accountsservice",
        "app-misc/geoclue",
        "x11-themes/sound-theme-freedesktop",
        "sys-fs/udisks",
        "sys-power/upower",
        "sys-power/power-profiles-daemon",
        "sys-apps/i2c-tools",
        "net-vpn/networkmanager-openvpn",
        "media-video/pipewire",
        "media-video/wireplumber",
        "net-misc/networkmanager",
        "net-wireless/bluez",
        "sys-auth/polkit",
        "gnome-base/gnome-keyring",
    ],
    greeter: &["gui-libs/greetd", "gui-wm/cage"],
};

// Solus has no greetd package: Mandara Login is set up by hand there.
const SOLUS: PackageSet = PackageSet {
    run: &["libxkbcommon", "wayland", "vulkan", "mesalib", "fontconfig", "freetype2"],
    build: &["git", "curl", "pkgconf", "cmake", "libxkbcommon-devel", "wayland-devel", "fontconfig-devel", "freetype2-devel"],
    opt: &["restic", "ffmpeg", "flatpak", "btrfs-progs", "util-linux", "bash", "xdg-desktop-portal", "xdg-desktop-portal-gtk", "noto-sans-ttf", "inter", "jetbrains-mono", "noto-emoji", "papirus-icon-theme", "xdg-utils"],
    svc: &["accountsservice", "geoclue", "sound-theme-freedesktop", "udisks2", "upower", "power-profiles-daemon", "i2c-tools", "networkmanager-openvpn", "pipewire", "wireplumber", "networkmanager", "bluez", "polkit", "gnome-keyring"],
    greeter: &[],
};

const FREEBSD: PackageSet = PackageSet {
    run: &["libxkbcommon", "wayland", "vulkan-loader", "mesa-libs", "mesa-dri", "fontconfig", "freetype2", "ca_root_nss"],
    build: &["git", "curl", "pkgconf", "cmake", "gmake"],
    opt: &[
        "restic",
        "ffmpeg",
        "bash",
        "xdg-desktop-portal",
        "xdg-desktop-portal-gtk",
        "noto-basic",
        "noto-sans-arabic",
        "noto-sans-devanagari",
        "noto-sans-bengali",
        "noto-sans-telugu",
        "noto-sc",
        "noto-tc",
        "noto-jp",
        "noto-kr",
        "jetbrains-mono",
        "noto-emoji",
        "papirus-icon-theme",
        "xdg-utils",
        "wl-clipboard",
    ],
    svc: &["dbus", "seatd", "consolekit2", "accountsservice", "geoclue", "freedesktop-sound-theme", "bsdisks", "upower", "i2c-tools", "openvpn", "pipewire", "pipewire-spa-oss", "wireplumber", "polkit", "gnome-keyring"],
    greeter: &["cage"],
};

/// FreeBSD services `mandara install` enables (`sysrc <name>_enable=YES`)
/// and starts (`service <name> start`) once their packages are in: D-Bus
/// (every service Mandara talks to) and seatd (the compositor's seat).
/// ConsoleKit2 has no rc script: D-Bus starts it when asked.
pub const FREEBSD_SERVICES: &[&str] = &["dbus", "seatd"];
/// The group seatd hands its socket to (`seatd_args="-g video"`).
pub const FREEBSD_SEAT_GROUP: &str = "video";

/// The package groups of `family` (`None`: NixOS and unknown systems get
/// hints instead).
pub fn for_family(family: Family) -> Option<&'static PackageSet> {
    match family {
        Family::Arch => Some(&ARCH),
        Family::Debian => Some(&DEBIAN),
        Family::Fedora => Some(&FEDORA),
        Family::Suse => Some(&SUSE),
        Family::Void => Some(&VOID),
        Family::Alpine => Some(&ALPINE),
        Family::Gentoo => Some(&GENTOO),
        Family::Solus => Some(&SOLUS),
        Family::FreeBSD => Some(&FREEBSD),
        Family::NixOS | Family::Unknown => None,
    }
}

/// A compositor's screen-sharing / remote-desktop portal: (compositor
/// program, package, Gentoo atom). MangoWM, Sway, River, scroll and dwl use wlr's, Niri GNOME's.
const PORTALS: &[(&str, &str, &str)] = &[
    ("mango", "xdg-desktop-portal-wlr", "gui-libs/xdg-desktop-portal-wlr"),
    ("sway", "xdg-desktop-portal-wlr", "gui-libs/xdg-desktop-portal-wlr"),
    ("river", "xdg-desktop-portal-wlr", "gui-libs/xdg-desktop-portal-wlr"),
    ("scrollmsg", "xdg-desktop-portal-wlr", "gui-libs/xdg-desktop-portal-wlr"),
    ("dwl", "xdg-desktop-portal-wlr", "gui-libs/xdg-desktop-portal-wlr"),
    ("Hyprland", "xdg-desktop-portal-hyprland", "gui-libs/xdg-desktop-portal-hyprland"),
    ("niri", "xdg-desktop-portal-gnome", "sys-apps/xdg-desktop-portal-gnome"),
];

/// The portal packages of every compositor installed (`has_program`).
pub fn portal_packages(family: Family, has_program: impl Fn(&str) -> bool) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for package in PORTALS.iter().filter(|(prog, _, _)| has_program(prog)).map(|(_, plain, atom)| if family == Family::Gentoo { *atom } else { *plain }) {
        if !out.contains(&package) {
            out.push(package);
        }
    }
    out
}

/// The package that installs Plasma's login session
/// (`share/wayland-sessions/plasma.desktop`, openSUSE's
/// `plasmawayland.desktop`) on each family. KWin is packaged on its own
/// (`kwin`, `kwin6`, `kwin-wayland`, `plasma6-kwin`), and that package
/// brings `kwin_wayland` but no session, so a login screen can't offer
/// Plasma until this one is installed. Checked against each family's file
/// lists (Arch extra, Debian 13 and sid, Ubuntu 26.04, Fedora 44, openSUSE
/// Tumbleweed, Void, Alpine 3.24, Solus, FreeBSD's ports tree) and
/// Gentoo's ebuild.
const PLASMA_SESSION: &[(Family, &str)] = &[
    (Family::Arch, "plasma-workspace"),
    (Family::Debian, "plasma-workspace"),
    (Family::Fedora, "plasma-workspace"),
    (Family::Suse, "plasma6-session"),
    (Family::Void, "plasma-workspace"),
    (Family::Alpine, "plasma-workspace"),
    (Family::Gentoo, "kde-plasma/plasma-workspace"),
    (Family::Solus, "plasma-workspace"),
    (Family::FreeBSD, "plasma6-plasma-workspace"),
];

/// Ubuntu (26.04) and the distributions built on it split the session
/// into its own package, which depends on `plasma-workspace`; Debian keeps
/// it in `plasma-workspace`.
const UBUNTU_PLASMA_SESSION: &str = "plasma-session-wayland";

/// The package that adds Plasma's login session on `family` (`os` tells
/// Ubuntu from Debian), when it has one.
pub fn plasma_session_package(family: Family, os: &crate::family::OsRelease) -> Option<&'static str> {
    if family == Family::Debian && std::iter::once(&os.id).chain(&os.id_like).any(|id| id == "ubuntu") {
        return Some(UBUNTU_PLASMA_SESSION);
    }
    PLASMA_SESSION.iter().find(|(f, _)| *f == family).map(|(_, p)| *p)
}

/// The package providing a login-screen program (`greetd`, `cage`, a kiosk
/// compositor) on `family`: Gentoo needs the full atom.
pub fn login_package(family: Family, program: &str) -> String {
    const GENTOO_ATOMS: &[(&str, &str)] = &[("greetd", "gui-libs/greetd"), ("cage", "gui-wm/cage"), ("niri", "gui-wm/niri"), ("hyprland", "gui-wm/hyprland")];
    let name = program.to_ascii_lowercase();
    if family == Family::Gentoo
        && let Some((_, atom)) = GENTOO_ATOMS.iter().find(|(p, _)| *p == name)
    {
        return atom.to_string();
    }
    name
}

/// NixOS: Mandara's flake and NixOS module (`flake.nix`, `nix/`) set up
/// what the package tables do elsewhere, and Nix keeps it updated.
/// Local AI connects to an existing server; its provider presets do not add
/// an inference engine or model downloads to any distribution's package set.
/// Keyboard-layout reporting uses the compositor's session socket; it needs
/// neither device access nor an extra privileged service.
/// Offline flake inspection uses NixOS's standard util-linux `unshare` command.
pub const NIXOS_HINT: &[&str] = &[
    "inputs.mandara.url = \"github:theHamdiz/mandara\";      # in your flake.nix",
    "inputs.mandara.inputs.nixpkgs.follows = \"nixpkgs\";",
    "imports = [ inputs.mandara.nixosModules.default ];      # in configuration.nix",
    "programs.mandara.enable = true;                          # PAM, polkit, portals, fonts, services",
    "programs.mandara.greeter.enable = true;                  # optional: Mandara Login on greetd",
    "then `sudo nixos-rebuild switch`, and `mandara setup` to hook into your compositor",
    "Home Manager, `nix run` and `nix profile install`: https://github.com/theHamdiz/mandara/blob/main/docs/install.md#nixos",
];

/// Unknown systems: what to install by hand (then rerun with `--no-deps`).
pub const UNKNOWN_HINT: &[&str] = &[
    "Unknown distribution: install libxkbcommon, wayland, a Vulkan loader + Mesa, fontconfig and",
    "FreeType (and for source builds a C toolchain, git, pkg-config, cmake), then rerun with --no-deps.",
];

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn sets() -> impl Iterator<Item = (Family, &'static PackageSet)> {
        Family::ALL.into_iter().filter_map(|f| for_family(f).map(|s| (f, s)))
    }

    #[test]
    fn every_family_has_run_and_svc() {
        let with_tables: Vec<Family> = sets().map(|(f, _)| f).collect();
        assert_eq!(with_tables, [Family::Arch, Family::Debian, Family::Fedora, Family::Suse, Family::Void, Family::Alpine, Family::Gentoo, Family::Solus, Family::FreeBSD]);
        for (f, s) in sets() {
            assert!(!s.run.is_empty(), "{f}: no runtime packages");
            assert!(!s.svc.is_empty(), "{f}: no service packages");
            assert!(!s.build.is_empty(), "{f}: no build packages");
            assert!(!s.opt.is_empty(), "{f}: no optional packages");
        }
    }

    #[test]
    fn imported_app_setup_has_an_optional_shell_without_installing_target_apps() {
        for (family, packages) in sets() {
            let bash = if family == Family::Gentoo { "app-shells/bash" } else { "bash" };
            assert!(packages.opt.contains(&bash), "{family}: no optional Bash");
            assert!(!packages.run.contains(&bash), "{family}: template setup is optional");
            for app in ["rofi", "spicetify", "firefox"] {
                assert!(!packages.groups().iter().any(|(_,group)|group.contains(&app)), "{family}: installing a catalog must not install its apps");
            }
        }
    }

    #[test]
    fn no_duplicates_within_a_family() {
        for (f, s) in sets() {
            let mut seen = HashSet::new();
            for (group, pkgs) in s.groups() {
                for p in pkgs {
                    assert!(seen.insert(*p), "{f}: {p} is listed twice (again in {group})");
                    assert!(!p.is_empty() && !p.contains(char::is_whitespace), "{f}: bad package name {p:?}");
                }
            }
        }
    }

    #[test]
    fn ffmpeg_for_video_wallpapers_is_optional_everywhere() {
        for (family, packages) in sets() {
            let ffmpeg = match family {
                Family::Gentoo => "media-video/ffmpeg",
                Family::Fedora => "ffmpeg-free",
                _ => "ffmpeg",
            };
            assert!(packages.opt.contains(&ffmpeg), "{family}: MP4 and VP9 wallpapers need ffmpeg to convert them");
            assert!(!packages.run.contains(&ffmpeg), "{family}: AV1 wallpapers play without ffmpeg");
        }
    }

    #[test]
    fn storage_and_permission_tools_are_optional_and_follow_the_platform() {
        for (family, packages) in sets() {
            let restic = if family == Family::Gentoo { "app-backup/restic" } else { "restic" };
            assert!(packages.opt.contains(&restic), "{family}: encrypted backups need restic");
            assert!(!packages.run.contains(&restic), "{family}: backup tools are optional");
            if family == Family::FreeBSD {
                for unsupported in ["flatpak", "btrfs-progs", "util-linux", "fstrim"] {
                    assert!(!packages.groups().iter().any(|(_, group)| group.contains(&unsupported)));
                }
                continue;
            }
            let tools: &[&str] = match family {
                Family::Gentoo => &["sys-apps/flatpak", "sys-fs/btrfs-progs", "sys-apps/util-linux"],
                Family::Suse => &["flatpak", "btrfsprogs", "util-linux"],
                Family::Alpine => &["flatpak", "btrfs-progs", "fstrim"],
                _ => &["flatpak", "btrfs-progs", "util-linux"],
            };
            for tool in tools {
                assert!(packages.opt.contains(tool), "{family}: no optional {tool}");
                assert!(!packages.run.contains(tool));
            }
        }
    }

    #[test]
    fn gentoo_atoms_have_a_category() {
        let s = for_family(Family::Gentoo).unwrap();
        for (group, pkgs) in s.groups() {
            for p in pkgs {
                let (cat, name) = p.split_once('/').unwrap_or_else(|| panic!("gentoo {group}: {p} has no category"));
                assert!(!cat.is_empty() && !name.is_empty() && !name.contains('/'), "gentoo {group}: {p}");
            }
        }
        for (_, _, atom) in PORTALS {
            assert!(atom.contains('/'), "{atom}");
        }
        assert_eq!(login_package(Family::Gentoo, "cage"), "gui-wm/cage");
        assert_eq!(login_package(Family::Gentoo, "Hyprland"), "gui-wm/hyprland");
        assert_eq!(login_package(Family::Arch, "Hyprland"), "hyprland");
    }

    #[test]
    fn every_family_covers_the_shared_services() {
        // Roles every svc list must cover (a substring of the package name).
        const ROLES: &[&str] = &["accountsservice", "geoclue", "sound-theme", "udisks", "upower", "power-profiles", "i2c-tools", "openvpn", "pipewire", "wireplumber", "bluez", "polkit", "gnome-keyring"];
        for (f, s) in sets().filter(|(f, _)| *f != Family::FreeBSD) {
            for role in ROLES {
                assert!(s.svc.iter().any(|p| p.to_ascii_lowercase().contains(role)), "{f}: svc lacks {role}");
            }
            assert!(s.svc.iter().any(|p| p.to_ascii_lowercase().replace('-', "").contains("networkmanager")), "{f}: svc lacks NetworkManager");
            for want in ["xdg-desktop-portal", "papirus-icon-theme", "xdg-utils"] {
                assert!(s.opt.iter().any(|p| p.ends_with(want)), "{f}: opt lacks {want}");
            }
            assert!(s.opt.iter().any(|p| p.contains("emoji")), "{f}: opt lacks a colour emoji font");
        }
    }

    /// FreeBSD has no NetworkManager, BlueZ, UDisks2 or
    /// power-profiles-daemon (Studio locks those panels); everything else
    /// has a FreeBSD package, plus its own session services.
    /// The equalizer runs `pipewire -c` with filter-chain biquads and sets
    /// gains with `pw-cli`; families that split those out of `pipewire`
    /// get the packages that carry them.
    #[test]
    fn the_equalizer_runtime_is_installed_where_it_is_split_out() {
        for (family, wanted) in [
            (Family::Arch, &["pipewire-audio"][..]),
            (Family::Fedora, &["pipewire-utils"][..]),
            (Family::Alpine, &["pipewire-filter-graph", "pipewire-filter-graph-builtin", "pipewire-tools"][..]),
        ] {
            let s = for_family(family).unwrap();
            for p in wanted {
                assert!(s.svc.contains(p), "{family}: svc lacks {p}");
            }
        }
    }

    #[test]
    fn freebsd_covers_what_it_has() {
        let s = for_family(Family::FreeBSD).unwrap();
        for role in ["accountsservice", "geoclue", "sound-theme", "disks", "upower", "i2c-tools", "openvpn", "pipewire", "wireplumber", "polkit", "gnome-keyring", "dbus", "seatd", "consolekit2"] {
            assert!(s.svc.iter().any(|p| p.contains(role)), "freebsd: svc lacks {role}");
        }
        for absent in ["networkmanager", "bluez", "udisks2", "power-profiles-daemon", "greetd"] {
            assert!(s.groups().iter().all(|(_, pkgs)| !pkgs.iter().any(|p| p.to_ascii_lowercase().contains(absent))), "freebsd has no {absent} package");
        }
        for want in ["xdg-desktop-portal", "papirus-icon-theme", "xdg-utils", "noto-emoji", "noto-sans-arabic"] {
            assert!(s.opt.contains(&want), "freebsd: opt lacks {want}");
        }
        assert_eq!(s.greeter, ["cage"], "greetd isn't packaged for FreeBSD");
        assert_eq!(FREEBSD_SERVICES, ["dbus", "seatd"]);
        assert_eq!(portal_packages(Family::FreeBSD, |p| p == "sway" || p == "niri"), ["xdg-desktop-portal-wlr", "xdg-desktop-portal-gnome"]);
    }

    #[test]
    fn portals_follow_installed_compositors() {
        assert!(portal_packages(Family::Arch, |_| false).is_empty());
        assert_eq!(portal_packages(Family::Arch, |p| p == "mango" || p == "niri"), ["xdg-desktop-portal-wlr", "xdg-desktop-portal-gnome"]);
        assert_eq!(portal_packages(Family::Gentoo, |p| p == "Hyprland"), ["gui-libs/xdg-desktop-portal-hyprland"]);
        assert_eq!(portal_packages(Family::Arch, |p| p == "mango" || p == "sway"), ["xdg-desktop-portal-wlr"], "one portal for both wlroots compositors");
    }
}
