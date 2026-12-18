//! What Boot look detected about this machine: which bootloader it boots
//! with, where every tool keeps its files and how the initramfs is
//! rebuilt. The detection itself runs in the `mandara-boot-look` companion
//! (read-only probes; see [`super::client`]); these are its answers.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Programs are only taken from these folders (root-owned system folders;
/// never `/usr/local`, where wrappers may prompt or differ).
pub const TOOL_DIRS: &[&str] = &["/usr/sbin", "/usr/bin", "/sbin", "/bin"];
/// Where Plymouth keeps its themes.
pub const PLYMOUTH_THEMES: &str = "/usr/share/plymouth/themes";

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Loader {
    Grub,
    Limine,
    Refind,
    SystemdBoot,
}

impl Loader {
    pub fn name(self) -> &'static str {
        match self {
            Loader::Grub => "GRUB",
            Loader::Limine => "Limine",
            Loader::Refind => "rEFInd",
            Loader::SystemdBoot => "systemd-boot",
        }
    }

    /// What a loader name or EFI path names.
    pub fn classify(text: &str) -> Option<Loader> {
        let s = text.to_ascii_lowercase();
        if s.contains("limine") {
            Some(Loader::Limine)
        } else if s.contains("refind") {
            Some(Loader::Refind)
        } else if s.contains("systemd-boot") || s.contains("systemd") || s.contains("linux boot manager") {
            Some(Loader::SystemdBoot)
        } else if s.contains("grub") || s.contains("shim") {
            Some(Loader::Grub)
        } else {
            None
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Firmware {
    Uefi,
    Bios,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Os {
    pub id: String,
    pub id_like: Vec<String>,
    pub pretty: String,
}

impl Os {
    /// Whether this is (or derives from) one of `ids`.
    pub fn is(&self, ids: &[&str]) -> bool {
        ids.iter().any(|i| self.id == *i || self.id_like.iter().any(|l| l == i))
    }

    /// Distributions whose GRUB is `grub2-*` with `/boot/grub2`.
    pub fn grub2_naming(&self) -> bool {
        self.is(&["fedora", "rhel", "centos", "suse", "opensuse", "opensuse-tumbleweed", "opensuse-leap", "sles", "mageia"])
    }
}

/// GRUB's files on this system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grub {
    /// `/boot/grub` or `/boot/grub2`.
    #[serde(with = "mandara_version::wire_path")]
    pub dir: PathBuf,
    /// The config GRUB reads (`<dir>/grub.cfg`).
    #[serde(with = "mandara_version::wire_path")]
    pub cfg: PathBuf,
    /// `/etc/default/grub`.
    #[serde(with = "mandara_version::wire_path")]
    pub defaults: PathBuf,
    /// `/etc/default/grub.d` when this system's `grub-mkconfig` reads it
    /// (Debian, Ubuntu, Mint): settings then go in a drop-in.
    #[serde(default, with = "mandara_version::wire_path::option")]
    pub dropin_dir: Option<PathBuf>,
    #[serde(with = "mandara_version::wire_path")]
    pub mkconfig: PathBuf,
    #[serde(default, with = "mandara_version::wire_path::option")]
    pub script_check: Option<PathBuf>,
    #[serde(default, with = "mandara_version::wire_path::option")]
    pub mkfont: Option<PathBuf>,
    /// A full `grub.cfg` on the ESP (older layouts): unsupported.
    #[serde(default, with = "mandara_version::wire_path::option")]
    pub efi_full_config: Option<PathBuf>,
    /// Whether `/boot/grub*` could be read (without root it often can't).
    pub readable: bool,
    /// The settings in effect now.
    pub current: GrubSettings,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrubSettings {
    pub theme: Option<String>,
    pub background: Option<String>,
    pub gfxmode: Option<String>,
    pub terminal_output: Option<String>,
    pub terminal_input: Option<String>,
    pub terminal: Option<String>,
    /// `GRUB_TIMEOUT_STYLE=hidden` or `GRUB_TIMEOUT=0`: the menu is never
    /// shown, so its theme isn't either.
    pub menu_hidden: bool,
}

/// Limine's files on this system.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limine {
    /// The FAT partition holding the config.
    #[serde(with = "mandara_version::wire_path")]
    pub esp: PathBuf,
    /// The config Limine reads.
    #[serde(with = "mandara_version::wire_path")]
    pub config: PathBuf,
    /// Whether `config` was seen (an unreadable `/boot` hides it).
    pub config_seen: bool,
    /// CachyOS's `limine-entry-tool` manages the entries (and the
    /// initramfs is rebuilt with `limine-mkinitcpio`).
    pub entry_tool: bool,
    /// `ENABLE_ENROLL_LIMINE_CONFIG=yes`: the config's hash is enrolled in
    /// the Limine binary, so every change must be enrolled again.
    pub enroll: bool,
    #[serde(default, with = "mandara_version::wire_path::option")]
    pub enroll_tool: Option<PathBuf>,
    /// `ENABLE_VERIFICATION=yes`: entries carry file hashes.
    pub verification: bool,
    /// A config Limine finds before [`Self::config`] (so changing that one
    /// would change nothing, or the wrong file).
    #[serde(default, with = "mandara_version::wire_path::option")]
    pub shadowed_by: Option<PathBuf>,
}

/// The config Limine reads instead of the one Mandara would change.
pub fn limine_shadow(l: &Limine) -> Option<&PathBuf> {
    l.shadowed_by.as_ref()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refind {
    #[serde(with = "mandara_version::wire_path")]
    pub dir: PathBuf,
    #[serde(with = "mandara_version::wire_path")]
    pub conf: PathBuf,
}

/// How this system rebuilds its initramfs (Plymouth themes live in it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tool", content = "path", rename_all = "kebab-case")]
pub enum Initramfs {
    /// CachyOS + Limine: rebuilds and re-hashes the Limine entries.
    LimineMkinitcpio(#[serde(with = "mandara_version::wire_path")] PathBuf),
    Mkinitcpio(#[serde(with = "mandara_version::wire_path")] PathBuf),
    Dracut(#[serde(with = "mandara_version::wire_path")] PathBuf),
    UpdateInitramfs(#[serde(with = "mandara_version::wire_path")] PathBuf),
}

impl Initramfs {
    /// The fixed argv that rebuilds every initramfs.
    pub fn argv(&self) -> Vec<String> {
        let p = |p: &PathBuf| p.display().to_string();
        match self {
            Initramfs::LimineMkinitcpio(t) => vec![p(t)],
            Initramfs::Mkinitcpio(t) => vec![p(t), "-P".into()],
            Initramfs::Dracut(t) => vec![p(t), "--force".into(), "--regenerate-all".into()],
            Initramfs::UpdateInitramfs(t) => vec![p(t), "-u".into(), "-k".into(), "all".into()],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plymouth {
    #[serde(with = "mandara_version::wire_path")]
    pub themes_dir: PathBuf,
    #[serde(with = "mandara_version::wire_path")]
    pub set_default: PathBuf,
    /// The theme in effect (`plymouthd.conf`, else the distribution's default).
    pub current: Option<String>,
    /// Installed theme folders (each with a `.plymouth` file).
    pub installed: Vec<String>,
    /// Splash plugins available (`two-step`, `script`, …).
    pub modules: Vec<String>,
    pub initramfs: Option<Initramfs>,
    /// Whether the initramfs includes Plymouth (`None`: can't tell).
    pub in_initramfs: Option<bool>,
    /// `splash` on the running kernel's command line.
    pub splash_on_cmdline: bool,
}

/// Everything detected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detection {
    /// `false` on FreeBSD (its loader is out of scope).
    pub supported: bool,
    pub os: Os,
    pub firmware: Firmware,
    pub secure_boot: Option<bool>,
    /// The bootloader this machine booted with.
    pub in_use: Option<Loader>,
    /// How [`Self::in_use`] was found.
    pub evidence: String,
    /// The bootloaders with a config here.
    pub installed: Vec<Loader>,
    pub grub: Option<Grub>,
    pub limine: Option<Limine>,
    pub refind: Option<Refind>,
    pub systemd_boot: bool,
    pub plymouth: Option<Plymouth>,
    /// The first connected display's native mode (what the splash draws at).
    pub screen: Option<(u32, u32)>,
}

impl Detection {
    /// The bootloader whose menu Mandara may restyle: the one in use, and
    /// only when its config was found.
    pub fn menu_target(&self) -> Option<Loader> {
        self.in_use.filter(|l| self.installed.contains(l))
    }

    /// The FreeBSD answer.
    pub fn unsupported() -> Self {
        Self { supported: false, os: Os::default(), firmware: Firmware::Bios, secure_boot: None, in_use: None, evidence: "FreeBSD's loader is not supported".into(), installed: Vec::new(), grub: None, limine: None, refind: None, systemd_boot: false, plymouth: None, screen: None }
    }
}
