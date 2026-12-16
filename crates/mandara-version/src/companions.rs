//! First-party **companions**: optional executables Mandara ships beside the
//! shell for features whose dependencies would otherwise sit in every
//! install (the on-device AI agent's inference runtime is the first one).
//!
//! A companion is built from this workspace with the shell, released with the
//! shell (one archive per target, signed in the same `SHA256SUMS`) and always
//! runs the **same version** as the shell that starts it. It lives next to the
//! shell executable (`~/.local/bin`, `/usr/bin`, a Nix store path or cargo's
//! `target/<profile>/`), so finding it needs no configuration;
//! [`DIR_ENV`] overrides the folder for tests.
//!
//! Every party (the shell, the installer, the updater, the release tooling and
//! the companions themselves) reads this one table, so a new companion is one
//! entry here plus its crate.

use std::path::{Path, PathBuf};

/// Overrides the folder companions are looked for in (tests, sandboxes).
pub const DIR_ENV: &str = "MANDARA_COMPANION_DIR";
/// The flag every companion answers with one JSON line:
/// `{"id":…,"version":…,"protocol":…}`.
pub const INFO_FLAG: &str = "--companion-info";

/// One companion executable.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Companion {
    /// Stable id used on the command line and in `update.json`
    /// (`mandara companion install agent`).
    pub id: &'static str,
    /// The executable's file name, next to `mandara`.
    pub binary: &'static str,
    /// The cargo package that builds it.
    pub package: &'static str,
    /// The wire protocol between the shell and this companion. Bumped on any
    /// incompatible change; a companion refuses a shell that speaks another
    /// one, and the shell reports it as needing an update.
    pub protocol: u32,
    /// The English name shown in Studio and the CLI (translate with `tr`).
    pub title: &'static str,
    /// The feature it serves (the configuration table it belongs to).
    pub feature: &'static str,
}

impl Companion {
    /// `mandara-agent-<version>-<target>.tar.gz`: its release archive for
    /// the release target key (`x86_64-linux-gnu`, `…-x86-64-v3`).
    pub fn archive_name(&self, version: &str, target: &str) -> String {
        format!("{}-{}-{target}.tar.gz", self.binary, version.trim_start_matches('v'))
    }

    /// `bin/mandara-agent`: the executable inside its archive.
    pub fn archive_binary(&self) -> String {
        format!("bin/{}", self.binary)
    }

    /// The JSON line [`INFO_FLAG`] prints, for `version`.
    pub fn info_json(&self, version: &str) -> String {
        format!("{{\"id\":{},\"version\":{},\"protocol\":{}}}", json_string(self.id), json_string(version), self.protocol)
    }
}

/// The on-device AI agent: semantic command retrieval and the local command
/// compiler (`mandara-agent worker`), started by the launcher's `!` queries
/// and Studio → AI Shell Agent.
pub const AGENT: Companion = Companion { id: "agent", binary: "mandara-agent", package: "mandara-agent", protocol: 1, title: "AI Shell Agent", feature: "launcher.agent" };

/// Every companion, in display order.
pub const ALL: &[&Companion] = &[&AGENT];

/// A companion by its id.
pub fn find(id: &str) -> Option<&'static Companion> {
    ALL.iter().copied().find(|c| c.id == id)
}

/// The folder companions of the shell at `shell_exe` live in: [`DIR_ENV`]
/// when set to an absolute path, else the shell's own folder. `None` when
/// neither is absolute: a bare `mandara` (its path unknown) must not make a
/// companion resolve against the caller's working folder.
pub fn dir_for(shell_exe: &Path) -> Option<PathBuf> {
    dir_with(shell_exe, std::env::var_os(DIR_ENV).map(PathBuf::from))
}

fn dir_with(shell_exe: &Path, overridden: Option<PathBuf>) -> Option<PathBuf> {
    match overridden.filter(|d| d.is_absolute()) {
        Some(dir) => Some(dir),
        None => shell_exe.parent().filter(|p| p.is_absolute()).map(Path::to_path_buf),
    }
}

/// Where `companion` belongs for the shell at `shell_exe` (`None`: see
/// [`dir_for`]).
pub fn path_for(companion: &Companion, shell_exe: &Path) -> Option<PathBuf> {
    dir_for(shell_exe).map(|dir| dir.join(companion.binary))
}

/// A JSON string literal (the info line carries only ids and versions, but
/// a hand-built version string must still not break the line).
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn companions_are_unique_and_named_after_the_shell() {
        for (i, c) in ALL.iter().enumerate() {
            assert!(c.binary.starts_with("mandara-"), "{}", c.binary);
            assert!(c.protocol > 0);
            assert!(!c.id.is_empty() && c.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
            assert!(ALL[i + 1..].iter().all(|o| o.id != c.id && o.binary != c.binary));
            assert_eq!(find(c.id), Some(*c));
        }
        assert_eq!(find("nope"), None);
    }

    #[test]
    fn companions_live_next_to_the_shell_unless_overridden() {
        for exe in ["/home/u/.local/bin/mandara", "/usr/bin/mandara", "/nix/store/abc-mandara-0.54.0/bin/mandara", "/src/m/target/release/mandara"] {
            let exe = Path::new(exe);
            assert_eq!(dir_with(exe, None).as_deref(), exe.parent());
        }
        // A shell whose path is unknown (`self_exe`'s bare `mandara`) or
        // relative has no companions, rather than ones resolved against the
        // caller's working folder.
        for exe in ["mandara", "./mandara", "bin/mandara", ""] {
            assert_eq!(dir_with(Path::new(exe), None), None, "{exe:?}");
            assert_eq!(dir_with(Path::new(exe), Some("rel".into())), None, "{exe:?}");
        }
        assert_eq!(dir_with(Path::new("mandara"), Some("/tmp/c".into())), Some(PathBuf::from("/tmp/c")));
        assert_eq!(dir_with(Path::new("/usr/bin/mandara"), Some("/tmp/c".into())), Some(PathBuf::from("/tmp/c")));
        // A relative override is ignored rather than resolved against the
        // caller's folder.
        assert_eq!(dir_with(Path::new("/usr/bin/mandara"), Some("rel".into())), Some(PathBuf::from("/usr/bin")));
    }

    #[test]
    fn archive_and_info_names() {
        assert_eq!(AGENT.archive_name("v0.54.0", "x86_64-linux-gnu-x86-64-v3"), "mandara-agent-0.54.0-x86_64-linux-gnu-x86-64-v3.tar.gz");
        assert_eq!(AGENT.archive_binary(), "bin/mandara-agent");
        assert_eq!(AGENT.info_json("0.54.0"), r#"{"id":"agent","version":"0.54.0","protocol":1}"#);
        assert_eq!(json_string("a\"b\\\n"), r#""a\"b\\\u000a""#);
    }
}
