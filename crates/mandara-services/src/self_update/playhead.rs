//! Playhead, Mandara's Music app (edinabazi/playhead), on a home-folder
//! install, as agreed with its author in edinabazi/playhead#130:
//!
//! 1. **Release tags only.** The newest published release of [`REPO`]
//!    (never `main`, a draft or a pre-release) that carries this system's
//!    `Playhead-linux-<arch>.tar.gz` and a `SHA256SUMS` listing it. A
//!    release without checksums is passed over.
//! 2. **A plain tarball app** ([`super::tarball`]): its own folder, checked
//!    against its checksums. Your library and settings are Playhead's own
//!    and stay when the copy is updated or removed.
//! 3. **In the app menu** as Playhead writes the entry itself, started as a
//!    [`BUNDLED`] copy: it shares no usage data until you turn that on in its
//!    settings.
//!
//! A tarball copy of Playhead never updates itself, so nobody is told
//! twice. Mandara manages Playhead only when `[apps] playhead` is on, on
//! 64-bit glibc Linux, for a Mandara installed in the home folder, and when
//! no other Playhead is installed ([`super::bundled::Blocked`]).

use super::bundled::{App, Limits, Release, Rules, Status};
use super::tarball::{self, TarballApp, quoted_program};

/// Playhead's GitHub repository.
pub const REPO: &str = "edinabazi/playhead";
pub const NAME: &str = "Playhead";
/// The program, inside its folder.
pub const BINARY: &str = "Playhead";
/// The program's name where a package puts it on PATH (the .deb's).
pub(super) const PACKAGED_PROGRAM: &str = "playhead";
/// The desktop entry Playhead writes, and its .deb installs.
pub const DESKTOP_ENTRY: &str = "playhead.desktop";
/// The icon, in the tarball and below the data folder.
pub(super) const TARBALL_ICON: &str = "playhead-icon.png";
const ICON: &str = "icons/hicolor/512x512/apps/playhead.png";
/// How Playhead's releases name this system (`None`: no build for it).
const ARCH: Option<&str> = if cfg!(target_arch = "x86_64") {
    Some("x64")
} else if cfg!(target_arch = "aarch64") {
    Some("arm64")
} else {
    None
};
/// Largest tarball downloaded (1.0.6's is 26 MB).
const MAX_ARCHIVE_BYTES: u64 = 256 << 20;
/// What extraction accepts, far above a release's (3 files, 66 MB in 1.0.6).
const LIMITS: Limits = Limits { entries: 10_000, bytes: 1 << 30 };

/// Playhead, for the code it shares with the other apps.
pub static PLAYHEAD: TarballApp = TarballApp {
    app: App {
        name: NAME,
        repo: REPO,
        binary: BINARY,
        source_file: mandara_install::files::PLAYHEAD_SOURCE_FILE,
        lock_file: ".playhead.lock",
        work_prefixes: [".playhead-download-", ".playhead-staging-", ".playhead-removed-"],
        cache_file: "playhead-update.json",
        unsupported: mandara_i18n::tk("{app} publishes its Linux build for 64-bit Intel, AMD and Arm systems with glibc only"),
        pick: pick_release,
        cache_holds: |_| true,
    },
    key: "playhead",
    dir: mandara_install::files::PLAYHEAD_DIR,
    packaged_program: PACKAGED_PROGRAM,
    desktop_entry: DESKTOP_ENTRY,
    tarball_icon: TARBALL_ICON,
    icon: ICON,
    entry: |layout| quoted_program(layout).map(|program| entry(&program)),
    max_archive_bytes: MAX_ARCHIVE_BYTES,
    limits: LIMITS,
};

/// `Playhead-linux-x64.tar.gz`: the same name in every release.
pub fn archive_name(_version: &str) -> String {
    format!("Playhead-linux-{}.tar.gz", ARCH.unwrap_or("none"))
}

/// Playhead's newest usable release in a `releases` list.
pub fn pick_release(body: &[u8]) -> Result<Option<Release>, String> {
    super::bundled::pick_release(body, &Rules::finals(archive_name, |_| false))
}

/// Playhead publishes builds for x86-64 and 64-bit Arm, linked against
/// glibc.
pub fn supported() -> bool {
    cfg!(all(target_os = "linux", target_env = "gnu")) && ARCH.is_some()
}

/// The status for `[apps] playhead = enabled` ([`tarball::status`]).
pub fn status(enabled: bool) -> Status {
    tarball::status(&PLAYHEAD, supported(), enabled)
}

/// Tells Playhead that it came with Mandara. It counts on the first launch,
/// which saves it: Playhead then writes its own entry over Mandara's.
const BUNDLED: &str = "PLAYHEAD_BUNDLED=1";

/// The desktop entry for `program`, as Playhead writes it at launch but for
/// [`BUNDLED`].
fn entry(program: &str) -> String {
    format!(
        "[Desktop Entry]\nName=Playhead\nComment=Local-first desktop music player\nExec=env {BUNDLED} {program} %U\nIcon=playhead\nType=Application\nCategories=AudioVideo;Audio;Player;\n\
         MimeType=x-scheme-handler/playhead;audio/mpeg;audio/flac;audio/x-flac;audio/wav;audio/x-wav;audio/mp4;audio/x-m4a;audio/aac;audio/ogg;audio/opus;audio/x-opus+ogg;audio/aiff;audio/x-aiff;audio/x-dsf;audio/x-dff;\n\
         StartupWMClass=playhead\n"
    )
}

#[cfg(test)]
mod tests;
