//! Mandara Shell's installer, in Rust: `mandara install` and
//! `mandara uninstall`. The optional download script hands off here.
//!
//! Getting Mandara is download, extract, run: the release tarball's
//! `bin/mandara install` copies itself to `~/.local/bin` (checking its own
//! SHA-256 against the release's `update.json` or `SHA256SUMS` when they can
//! be reached), installs the runtime packages of your distribution, hooks
//! into your compositor (`mandara setup`, one include line), offers Mandara
//! Login (greetd + cage) and keyring unlock, and offers DDC/CI monitor
//! brightness. `--version` / `--latest` download a release instead and
//! `--from-source` builds one.
//!
//! * [`family`] — distribution families from `/etc/os-release`;
//! * [`packages`] — what each family installs (data tables);
//! * [`pkg`] — package managers and privilege helpers, shared with
//!   `mandara greeter use --install`;
//! * [`index`] — package databases: missing ones found before installing,
//!   and how each manager brings them up to date;
//! * [`compositors`] — the compositors Mandara runs on and their packages,
//!   offered when none is installed; without one the installer stops before
//!   it changes anything;
//! * [`plasma`] — Plasma's login session, which KWin's own package lacks;
//! * [`image`] — image-based (immutable) systems: detection, and the
//!   tool that adds packages to the next image;
//! * [`installer`] — the flows, against a [`host::Host`] so tests (and
//!   `--dry-run`) change nothing;
//! * [`http`] — the HTTPS settings every download in Mandara starts from;
//! * `tui` — the wordmark and the arrow-key setup screen.

pub mod args;
pub mod compositors;
pub mod family;
pub mod files;
pub mod host;
pub mod http;
pub mod image;
pub mod index;
pub mod installer;
pub mod packages;
pub mod pkg;
pub mod plasma;
pub mod platform;
pub mod release;
mod tui;

pub use args::{InstallArgs, UninstallArgs};
pub use family::Family;
pub use image::ImageSystem;
pub use installer::{Facts, Installer, LoginProbe, LoginRemoval};
pub use pkg::{PackageManager, Privilege};

use host::SystemHost;

/// `mandara install`. `running` names the supported compositor of this
/// session, if it is one.
pub fn install(args: InstallArgs, probe: &dyn LoginProbe, running: Option<&str>) -> Result<(), String> {
    let mut host = SystemHost::new();
    let facts = Facts::detect(&host, args.repo.as_deref(), running);
    Installer::new(&mut host, probe, facts, args).install()
}

/// `mandara uninstall`.
pub fn uninstall(args: UninstallArgs, probe: &dyn LoginProbe) -> Result<(), String> {
    let mut host = SystemHost::new();
    let facts = Facts::detect(&host, None, None);
    let args = InstallArgs { prefix: args.prefix, dry_run: args.dry_run, no_greeter: args.keep_login_screen, uninstall: true, ..Default::default() };
    Installer::new(&mut host, probe, facts, args).uninstall()
}
