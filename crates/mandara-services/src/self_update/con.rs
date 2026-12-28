//! con (nowledge-co/con-terminal), a terminal you can add, on a home-folder
//! install, as agreed with its maintainers in nowledge-co/con-terminal#664:
//!
//! 1. **Only when you ask.** Nothing installs it by itself: the setup
//!    screen's row starts unticked, and Studio offers it in Applications →
//!    Mandara apps. Your terminal stays the one you chose.
//! 2. **Published releases only.** The newest release of [`REPO`] that
//!    GitHub doesn't mark as a pre-release and that carries this system's
//!    `con-<version>-linux-<arch>.tar.gz` and a `SHA256SUMS-linux.txt`
//!    listing it. con's versions are betas for now (`0.1.0-beta.248`).
//! 3. **A plain tarball app** ([`super::tarball`]). con updates itself only
//!    in `~/.local/bin`, where its own installer puts it; anywhere else it
//!    leaves updates to whoever installed it, so the two never meet.
//! 4. **In the app menu** with con's own entry, started as its maintainers
//!    suggest for a desktop ([`FLAGS`]): a font and an AI panel you chose in
//!    con win over both, and con's settings are never written.

use std::fs;

use mandara_i18n::tf;

use super::bundled::{App, Limits, Release, Rules, Status};
use super::tarball::{self, Layout, TarballApp, quoted_program};

/// con's GitHub repository.
pub const REPO: &str = "nowledge-co/con-terminal";
pub const NAME: &str = "con";
/// The desktop entry in con's tarball (its app id).
pub const DESKTOP_ENTRY: &str = "co.nowledge.con.desktop";
const TARBALL_ICON: &str = "co.nowledge.con.png";
/// The checksums of its Linux tarballs.
pub const SUMS_FILE: &str = "SHA256SUMS-linux.txt";
/// The desktop's defaults: no AI panel or input bar until you open them.
const FLAGS: &str = "--terminal-only";
/// Mandara's monospace font, which con uses unless you chose one. con draws a
/// font it can't find with uneven letters, so it is named only while
/// installed ([`font_installed`]); without it, con uses its own.
const FONT: &str = "CaskaydiaCove Nerd Font Mono";
/// How con's releases name this system (`None`: no build for it).
const ARCH: Option<&str> = if cfg!(target_arch = "x86_64") {
    Some("x86_64")
} else if cfg!(target_arch = "aarch64") {
    Some("arm64")
} else {
    None
};

/// con, for the code it shares with the other apps.
pub static CON: TarballApp = TarballApp {
    app: App {
        name: NAME,
        repo: REPO,
        binary: "con",
        source_file: mandara_install::files::CON_SOURCE_FILE,
        lock_file: ".con.lock",
        work_prefixes: [".con-download-", ".con-staging-", ".con-removed-"],
        cache_file: "con-update.json",
        unsupported: mandara_i18n::tk("{app} publishes its Linux build for 64-bit Intel, AMD and Arm systems with glibc only"),
        pick: pick_release,
        cache_holds: |_| true,
    },
    key: "con",
    dir: mandara_install::files::CON_DIR,
    packaged_program: "con",
    desktop_entry: DESKTOP_ENTRY,
    tarball_icon: TARBALL_ICON,
    icon: "icons/hicolor/256x256/apps/co.nowledge.con.png",
    entry,
    // 0.1.0-beta.248: 65 MB packed, 9 files, 170 MB unpacked.
    max_archive_bytes: 512 << 20,
    limits: Limits { entries: 10_000, bytes: 2 << 30 },
};

/// `con-0.1.0-beta.248-linux-x86_64.tar.gz`.
pub fn archive_name(version: &str) -> String {
    format!("con-{version}-linux-{}.tar.gz", ARCH.unwrap_or("none"))
}

/// con's newest usable release in a `releases` list: a final version or one
/// of its betas.
pub fn pick_release(body: &[u8]) -> Result<Option<Release>, String> {
    let accepts = |v: &semver::Version| v.pre.is_empty() || v.pre.as_str().starts_with("beta.");
    super::bundled::pick_release(body, &Rules { archive_name, sums_file: SUMS_FILE, accepts, wanted: |_| false })
}

/// con publishes builds for x86-64 and (since beta.250) 64-bit Arm, linked
/// against glibc.
pub fn supported() -> bool {
    cfg!(all(target_os = "linux", target_env = "gnu")) && ARCH.is_some()
}

/// The status for `[apps] con = enabled` ([`tarball::status`]).
pub fn status(enabled: bool) -> Status {
    tarball::status(&CON, supported(), enabled)
}

/// Whether [`FONT`] is installed, asked each time the entry is written: when
/// con is installed, updated or repaired.
fn font_installed() -> bool {
    let mut fonts = fontdb::Database::new();
    crate::system_fonts::load(&mut fonts);
    fonts.faces().any(|face| face.families.iter().any(|(family, _)| family == FONT))
}

/// The desktop entry of Mandara's copy ([`started_by_mandara`]).
fn entry(layout: &Layout) -> Result<String, String> {
    let program = quoted_program(layout)?;
    let path = layout.dir.join(DESKTOP_ENTRY);
    let theirs = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    started_by_mandara(&theirs, &program, font_installed()).ok_or_else(|| tf("{app} can't be started from {path}", &[("app", &NAME), ("path", &path.display())]))
}

/// con's own desktop entry (`theirs`), starting `program` with [`FLAGS`] and,
/// if it is there, [`FONT`]. What it says about running commands
/// (`X-TerminalArg…`) stays as con wrote it. `None`: it starts nothing.
fn started_by_mandara(theirs: &str, program: &str, with_font: bool) -> Option<String> {
    let font = if with_font { format!(" --default-font \"{FONT}\"") } else { String::new() };
    let mut out = String::with_capacity(theirs.len() + program.len() + FLAGS.len() + font.len());
    let mut started = false;
    for line in theirs.lines() {
        if line.starts_with("Exec=") {
            started = true;
            out.push_str(&format!("Exec={program} {FLAGS}{font} %U"));
        } else if line.starts_with("TryExec=") {
            continue;
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    started.then_some(out)
}

#[cfg(test)]
mod tests;
