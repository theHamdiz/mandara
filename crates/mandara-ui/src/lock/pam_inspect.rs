//! Read-only PAM stack inspector for Mandara Lock.
//!
//! Resolves the PAM service Mandara Lock will authenticate against
//! (`mandara-lock`, falling back to `login` just like [`super::pam::pam_service`])
//! and walks its `auth` rules — including `@include`, `include`, and `substack`
//! directives — to detect common biometric or passwordless PAM modules
//! (`pam_fprintd`, `pam_u2f`, `pam_howdy`, `pam_gaze`, etc.).
//!
//! Everything here is strictly **read-only**: Mandara never modifies
//! `/etc/pam.d/`. Every entry point takes a root [`Path`] so unit tests run
//! against isolated fixture directories.

use std::collections::HashSet;
use std::io::{Error, ErrorKind, Read as _};
use std::path::{Path, PathBuf};

/// Dedicated PAM service name for Mandara Lock.
pub const LOCK_SERVICE: &str = "mandara-lock";
/// Fallback PAM service used when `mandara-lock` is not installed.
pub const FALLBACK_SERVICE: &str = "login";

/// PAM configuration directories checked in order of precedence.
#[cfg(not(target_os = "freebsd"))]
pub const PAM_DIRS: [&str; 2] = ["/etc/pam.d", "/usr/lib/pam.d"];
/// FreeBSD OpenPAM configuration directories (base, then ports).
#[cfg(target_os = "freebsd")]
pub const PAM_DIRS: [&str; 2] = ["/etc/pam.d", "/usr/local/etc/pam.d"];

/// Maximum include depth followed while scanning a PAM stack (matches libpam's
/// own recursion guard).
const MAX_INCLUDE_DEPTH: usize = 8;

/// Maximum bytes read from a single PAM configuration file. Standard PAM
/// service files are a few hundred bytes; capping reads avoids hanging or
/// unbounded memory use if a symlink points at a huge or special file.
const MAX_PAM_FILE_BYTES: u64 = 64 * 1024;

/// Maximum number of different PAM files inspected in one walk.
const MAX_INCLUDED_FILES: usize = 64;

/// Debian's form of an include, a line of its own.
const INCLUDE_LINE: &str = "@include";

/// Category of a detected biometric or passwordless PAM module.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BiometricKind {
    Fingerprint,
    Face,
    SecurityKey,
    SmartCard,
}

impl BiometricKind {
    /// Translated short category label for Studio's PAM hint.
    pub fn label(self) -> &'static str {
        match self {
            Self::Fingerprint => mandara_i18n::t("Fingerprint"),
            Self::Face => mandara_i18n::t("Face recognition"),
            Self::SecurityKey => mandara_i18n::t("Security key"),
            Self::SmartCard => mandara_i18n::t("Smart card"),
        }
    }
}

/// Known biometric and passwordless PAM modules (canonical stem without `.so`).
const KNOWN_MODULES: &[(&str, BiometricKind)] = &[
    ("pam_fprintd", BiometricKind::Fingerprint),
    ("pam_fprint", BiometricKind::Fingerprint),
    ("pam_howdy", BiometricKind::Face),
    ("pam_gaze", BiometricKind::Face),
    ("pam_face", BiometricKind::Face),
    ("pam_face_authentication", BiometricKind::Face),
    ("pam_u2f", BiometricKind::SecurityKey),
    ("pam_fido2", BiometricKind::SecurityKey),
    ("pam_yubico", BiometricKind::SecurityKey),
    ("pam_pkcs11", BiometricKind::SmartCard),
    ("pam_p11", BiometricKind::SmartCard),
];

/// A biometric or passwordless PAM module referenced in the active `auth` stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetectedModule {
    /// Module file name as normalized stem with `.so` (e.g. `"pam_fprintd.so"`).
    pub module: String,
    /// Plain-language category of the module.
    pub kind: BiometricKind,
    /// System-relative PAM file path where the rule was found.
    pub file: String,
}

/// Result of inspecting the active lock PAM stack's `auth` rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockPamState {
    /// At least one known biometric or passwordless module is wired into `auth`.
    BiometricReady { modules: Vec<DetectedModule> },
    /// The active PAM file was read, but no known biometric/passwordless module
    /// was found in its `auth` stack.
    PasswordOnly,
    /// The active PAM file exists on disk, but could not be read (e.g. permissions).
    Unreadable { error: String },
    /// Neither `mandara-lock` nor the `login` fallback PAM file was found.
    Missing,
}

/// Read-only inspection report shown on Studio's Lock tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockPamReport {
    /// PAM service Mandara Lock will pass to `pam_start` (`"mandara-lock"` or `"login"`).
    pub service: &'static str,
    /// Resolved system path of the service file, if found.
    pub file: Option<String>,
    /// `true` when `mandara-lock` was not found and Mandara Lock falls back to `login`.
    pub using_fallback: bool,
    /// Outcome of scanning the `auth` stack.
    pub state: LockPamState,
}

impl LockPamReport {
    /// Returns the first detected biometric kind in PAM `auth` execution order.
    pub fn primary_biometric(&self) -> Option<BiometricKind> {
        match &self.state {
            LockPamState::BiometricReady { modules } => modules.first().map(|m| m.kind),
            LockPamState::PasswordOnly | LockPamState::Unreadable { .. } | LockPamState::Missing => None,
        }
    }
}

/// Inspects the real host's PAM configuration (read-only).
pub fn inspect_system() -> LockPamReport {
    inspect_in(Path::new("/"))
}

/// Inspects the lock PAM configuration rooted at `root` (read-only).
pub fn inspect_in(root: &Path) -> LockPamReport {
    let (service, using_fallback, resolved) = match resolve_service(root, LOCK_SERVICE) {
        Some(path) => (LOCK_SERVICE, false, Some(path)),
        None => match resolve_service(root, FALLBACK_SERVICE) {
            Some(path) => (FALLBACK_SERVICE, true, Some(path)),
            None => (FALLBACK_SERVICE, true, None),
        },
    };
    let Some(sys_path) = resolved else {
        let denied = denied_service(root, service);
        let state = match denied {
            Some(_) => LockPamState::Unreadable { error: Error::from(ErrorKind::PermissionDenied).to_string() },
            None => LockPamState::Missing,
        };
        return LockPamReport { service, file: denied, using_fallback, state };
    };
    let host_path = join_under_root(root, &sys_path);
    let text = match read_pam_file(&host_path) {
        Ok(text) => text,
        Err(err) => {
            return LockPamReport {
                service,
                file: Some(sys_path),
                using_fallback,
                state: LockPamState::Unreadable { error: err.to_string() },
            };
        }
    };
    let mut walker = Walker::new(root, &sys_path);
    walker.walk(&text, &sys_path, 0);
    let state = if !walker.modules.is_empty() {
        LockPamState::BiometricReady { modules: walker.modules }
    } else if let Some(error) = walker.incomplete {
        LockPamState::Unreadable { error }
    } else {
        LockPamState::PasswordOnly
    };
    LockPamReport { service, file: Some(sys_path), using_fallback, state }
}

/// Joins an absolute system path like `"/etc/pam.d/login"` under `root`.
fn join_under_root(root: &Path, sys_path: &str) -> PathBuf {
    root.join(sys_path.trim_start_matches('/'))
}

/// Reads a regular PAM configuration file up to [`MAX_PAM_FILE_BYTES`].
fn read_pam_file(path: &Path) -> std::io::Result<String> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_PAM_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PAM_FILE_BYTES {
        return Err(Error::new(ErrorKind::InvalidData, "PAM configuration file exceeds size limit"));
    }
    String::from_utf8(bytes).map_err(|err| Error::new(ErrorKind::InvalidData, err))
}

/// Resolves `service` in [`PAM_DIRS`], returning the system path when present.
/// Decides with `Path::exists` like [`super::pam::PamAuthenticator::system`]
/// (and libpam, which goes on to the next directory), so Studio and Mandara
/// Lock always agree on which file is used.
fn resolve_service(root: &Path, service: &str) -> Option<String> {
    service_paths(service).find(|sys| join_under_root(root, sys).exists())
}

/// Where `service` may be but can't be looked up, for a service that
/// [`resolve_service`] doesn't find: a missing file and a folder this user
/// can't search are different answers.
fn denied_service(root: &Path, service: &str) -> Option<String> {
    service_paths(service)
        .find(|sys| std::fs::metadata(join_under_root(root, sys)).is_err_and(|err| err.kind() == ErrorKind::PermissionDenied))
}

/// The system paths `service` may have, best first; none for a name that
/// would leave the folders.
fn service_paths(service: &str) -> impl Iterator<Item = String> {
    let valid = !service.is_empty() && !service.contains('/') && service != "." && service != "..";
    PAM_DIRS.into_iter().filter(move |_| valid).map(move |dir| format!("{dir}/{service}"))
}

/// One parsed line of a PAM service file.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Rule {
    /// `auth` / `account` / `password` / `session` (leading `-` stripped);
    /// `None` for Debian-style `@include`.
    stage: Option<String>,
    /// Control keyword in lower case (`sufficient`, `required`, `include`,
    /// `substack`, `@include`, or `[success=1 default=ignore]`): PAM reads the
    /// keywords without regard to case.
    control: String,
    /// Module path or included service name.
    target: String,
    /// Optional trailing arguments passed to the module (e.g. Howdy 2.x's
    /// script path passed to `pam_python.so`).
    args: Vec<String>,
}

impl Rule {
    /// Reads one of the [`logical_lines`].
    fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_whitespace();
        let stage = words.next()?.trim_start_matches('-').to_ascii_lowercase();
        if stage == INCLUDE_LINE {
            return Some(Self { stage: None, control: stage, target: words.next()?.into(), args: Vec::new() });
        }
        let mut control = words.next()?.to_ascii_lowercase();
        // Bracketed controls like `[success=1 default=ignore]` span multiple tokens.
        if control.starts_with('[') {
            while !control.ends_with(']') {
                let word = words.next()?;
                control.push(' ');
                control.push_str(&word.to_ascii_lowercase());
            }
        }
        let target = words.next()?.to_string();
        let args = words.map(str::to_string).collect();
        Some(Self { stage: Some(stage), control, target, args })
    }
}

/// The lines libpam acts on: comments (from a `#` to the end of the line) cut
/// off, then backslash-continued lines joined the way `pam.d(5)` specifies. A
/// backslash inside a comment continues nothing.
fn logical_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for raw in text.lines() {
        let rule = raw.split('#').next().unwrap_or_default();
        if let Some(prefix) = rule.strip_suffix('\\') {
            current.push_str(prefix);
            current.push(' ');
        } else {
            current.push_str(rule);
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Matches a PAM module token (bare name or full path, with or without `.so`)
/// against [`KNOWN_MODULES`], plus Howdy 2.x's `pam_python.so .../howdy/...`
/// (the script `pam_python` runs is its first argument).
fn classify_module(target: &str, args: &[String]) -> Option<(String, BiometricKind)> {
    let base = Path::new(target).file_name()?.to_str()?;
    let stem = base.strip_suffix(".so").unwrap_or(base);
    if let Some((_, kind)) = KNOWN_MODULES.iter().find(|(known, _)| *known == stem) {
        return Some((format!("{stem}.so"), *kind));
    }
    if stem == "pam_python"
        && args.first().is_some_and(|script| script.to_ascii_lowercase().contains("howdy"))
    {
        return Some(("pam_howdy (pam_python.so)".into(), BiometricKind::Face));
    }
    None
}

/// Stateful recursive walker for `auth` rules and includes across a PAM stack.
struct Walker<'a> {
    root: &'a Path,
    /// Every file read so far. Each is read once: again it could only name
    /// the same modules, and a file that includes itself ends here too.
    visited: HashSet<String>,
    seen_modules: HashSet<String>,
    modules: Vec<DetectedModule>,
    /// Why part of the stack wasn't looked at (the first reason): without a
    /// module found, nothing can be said about the whole stack then.
    incomplete: Option<String>,
}

impl<'a> Walker<'a> {
    fn new(root: &'a Path, entry_file: &str) -> Self {
        Self {
            root,
            visited: HashSet::from([entry_file.to_string()]),
            seen_modules: HashSet::new(),
            modules: Vec::new(),
            incomplete: None,
        }
    }

    /// Reads the included `service`, unless it was read already. One given
    /// as a whole path (`/etc/pam.d/keys`) is that file, as libpam opens it.
    fn include(&mut self, service: &str, depth: usize) {
        let whole = service.starts_with('/') && !service.split('/').any(|part| part == "..");
        let found = if whole { Some(service.to_string()) } else { resolve_service(self.root, service) };
        let Some(file) = found else {
            self.stopped(match denied_service(self.root, service) {
                Some(file) => format!("{file}: {}", Error::from(ErrorKind::PermissionDenied)),
                None => mandara_i18n::tf("No such file: {path}", &[("path", &service)]),
            });
            return;
        };
        if self.visited.contains(&file) {
            return;
        }
        if self.visited.len() >= MAX_INCLUDED_FILES || depth >= MAX_INCLUDE_DEPTH {
            self.stopped(mandara_i18n::t("too many included files").into());
            return;
        }
        self.visited.insert(file.clone());
        match read_pam_file(&join_under_root(self.root, &file)) {
            Ok(text) => self.walk(&text, &file, depth),
            Err(err) => self.stopped(format!("{file}: {err}")),
        }
    }

    fn stopped(&mut self, reason: String) {
        self.incomplete.get_or_insert(reason);
    }

    fn walk(&mut self, text: &str, file: &str, depth: usize) {
        for line in logical_lines(text) {
            let Some(rule) = Rule::parse(&line) else { continue };
            let is_include = rule.control == INCLUDE_LINE
                || (rule.stage.as_deref() == Some("auth") && matches!(rule.control.as_str(), "include" | "substack"));
            if is_include {
                self.include(&rule.target, depth + 1);
                continue;
            }
            if rule.stage.as_deref() != Some("auth") {
                continue;
            }
            if let Some((module, kind)) = classify_module(&rule.target, &rule.args)
                && self.seen_modules.insert(module.clone())
            {
                self.modules.push(DetectedModule { module, kind, file: file.to_string() });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_pam(root: &Path, rel: &str, content: &str) {
        let full = join_under_root(root, rel);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }

    #[test]
    fn custom_mandara_lock_with_biometric_module_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(
            dir.path(),
            "/etc/pam.d/mandara-lock",
            "#%PAM-1.0\nauth sufficient pam_fprintd.so\nauth include system-auth\n",
        );
        write_pam(
            dir.path(),
            "/etc/pam.d/system-auth",
            "auth required pam_unix.so\n",
        );
        let report = inspect_in(dir.path());
        assert_eq!(report.service, LOCK_SERVICE);
        assert_eq!(report.file.as_deref(), Some("/etc/pam.d/mandara-lock"));
        assert!(!report.using_fallback);
        assert_eq!(
            report.state,
            LockPamState::BiometricReady {
                modules: vec![DetectedModule {
                    module: "pam_fprintd.so".into(),
                    kind: BiometricKind::Fingerprint,
                    file: "/etc/pam.d/mandara-lock".into(),
                }],
            }
        );
    }

    #[test]
    fn falls_back_to_login_and_follows_includes_and_substacks() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(
            dir.path(),
            "/etc/pam.d/login",
            "#%PAM-1.0\n@include common-auth\n",
        );
        write_pam(
            dir.path(),
            "/etc/pam.d/common-auth",
            "-auth [success=2 default=ignore] /usr/lib/security/pam_gaze.so\nauth substack local-u2f\nauth required pam_unix.so\n",
        );
        write_pam(
            dir.path(),
            "/etc/pam.d/local-u2f",
            "auth sufficient pam_u2f.so cue\n",
        );
        let report = inspect_in(dir.path());
        assert_eq!(report.service, FALLBACK_SERVICE);
        assert_eq!(report.file.as_deref(), Some("/etc/pam.d/login"));
        assert!(report.using_fallback);
        assert_eq!(
            report.state,
            LockPamState::BiometricReady {
                modules: vec![
                    DetectedModule {
                        module: "pam_gaze.so".into(),
                        kind: BiometricKind::Face,
                        file: "/etc/pam.d/common-auth".into(),
                    },
                    DetectedModule {
                        module: "pam_u2f.so".into(),
                        kind: BiometricKind::SecurityKey,
                        file: "/etc/pam.d/local-u2f".into(),
                    },
                ],
            }
        );
    }

    #[test]
    fn password_only_stack_and_comments_do_not_false_positive() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(
            dir.path(),
            "/etc/pam.d/mandara-lock",
            "#%PAM-1.0\n# auth sufficient pam_howdy.so\nsession optional pam_fprintd.so\nauth required pam_unix.so\n",
        );
        let report = inspect_in(dir.path());
        assert_eq!(report.service, LOCK_SERVICE);
        assert!(!report.using_fallback);
        assert_eq!(report.state, LockPamState::PasswordOnly);
    }

    #[test]
    fn missing_pam_files_report_missing() {
        let dir = tempfile::tempdir().unwrap();
        let report = inspect_in(dir.path());
        assert_eq!(report.service, FALLBACK_SERVICE);
        assert!(report.using_fallback);
        assert_eq!(report.file, None);
        assert_eq!(report.state, LockPamState::Missing);
    }

    #[test]
    fn unreadable_pam_file_reports_unreadable() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        write_pam(dir.path(), "/etc/pam.d/mandara-lock", "auth sufficient pam_howdy.so\n");
        let full = join_under_root(dir.path(), "/etc/pam.d/mandara-lock");
        std::fs::set_permissions(&full, std::fs::Permissions::from_mode(0o000)).unwrap();
        let report = inspect_in(dir.path());
        // Restore permissions before tempdir drops.
        std::fs::set_permissions(&full, std::fs::Permissions::from_mode(0o644)).unwrap();
        // When running as root (some containers), mode 0000 is still readable.
        if rustix::process::geteuid().is_root() {
            assert!(matches!(report.state, LockPamState::BiometricReady { .. }));
        } else {
            assert_eq!(report.service, LOCK_SERVICE);
            assert_eq!(report.file.as_deref(), Some("/etc/pam.d/mandara-lock"));
            assert!(matches!(report.state, LockPamState::Unreadable { .. }));
        }
    }

    #[test]
    fn include_cycles_and_vendor_dir_resolve_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let vendor = PAM_DIRS[1];
        write_pam(
            dir.path(),
            &format!("{vendor}/mandara-lock"),
            "auth include loop-a\n",
        );
        write_pam(dir.path(), "/etc/pam.d/loop-a", "auth include loop-b\n");
        write_pam(
            dir.path(),
            "/etc/pam.d/loop-b",
            "auth include loop-a\nauth sufficient \\\n  pam_howdy.so\n",
        );
        let report = inspect_in(dir.path());
        assert_eq!(report.service, LOCK_SERVICE);
        assert!(!report.using_fallback);
        assert_eq!(
            report.state,
            LockPamState::BiometricReady {
                modules: vec![DetectedModule {
                    module: "pam_howdy.so".into(),
                    kind: BiometricKind::Face,
                    file: "/etc/pam.d/loop-b".into(),
                }],
            }
        );
    }

    #[test]
    fn comment_backslash_at_include_boundary_and_howdy_2x_are_handled() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(
            dir.path(),
            "/etc/pam.d/mandara-lock",
            "# trailing backslash in a comment \\\n\
             @includefoo bogus\n\
             auth sufficient pam_python.so /lib/security/howdy/pam.py\n",
        );
        let report = inspect_in(dir.path());
        assert_eq!(
            report.state,
            LockPamState::BiometricReady {
                modules: vec![DetectedModule {
                    module: "pam_howdy (pam_python.so)".into(),
                    kind: BiometricKind::Face,
                    file: "/etc/pam.d/mandara-lock".into(),
                }],
            }
        );
    }

    #[test]
    fn unreadable_included_file_reports_unreadable_when_no_biometric_found() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        write_pam(dir.path(), "/etc/pam.d/mandara-lock", "@include common-auth\n");
        write_pam(dir.path(), "/etc/pam.d/common-auth", "auth required pam_unix.so\n");
        let inc = join_under_root(dir.path(), "/etc/pam.d/common-auth");
        std::fs::set_permissions(&inc, std::fs::Permissions::from_mode(0o000)).unwrap();
        let report = inspect_in(dir.path());
        std::fs::set_permissions(&inc, std::fs::Permissions::from_mode(0o644)).unwrap();
        if rustix::process::geteuid().is_root() {
            assert_eq!(report.state, LockPamState::PasswordOnly);
        } else {
            assert!(matches!(report.state, LockPamState::Unreadable { .. }));
        }
    }

    #[test]
    fn dangling_symlink_falls_back_to_login_matching_pam_service() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(dir.path(), "/etc/pam.d/login", "auth required pam_unix.so\n");
        let link = join_under_root(dir.path(), "/etc/pam.d/mandara-lock");
        std::os::unix::fs::symlink("/nonexistent/mandara-lock", &link).unwrap();
        let report = inspect_in(dir.path());
        assert_eq!(report.service, FALLBACK_SERVICE);
        assert!(report.using_fallback);
        assert_eq!(report.file.as_deref(), Some("/etc/pam.d/login"));
        assert_eq!(report.state, LockPamState::PasswordOnly);
    }

    #[test]
    fn a_folder_that_cant_be_searched_is_skipped_like_the_locker_does() {
        use std::os::unix::fs::PermissionsExt as _;
        if rustix::process::geteuid().is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        write_pam(dir.path(), "/etc/pam.d/mandara-lock", "auth sufficient pam_howdy.so\n");
        let lock = |mode| std::fs::set_permissions(join_under_root(dir.path(), "/etc/pam.d"), std::fs::Permissions::from_mode(mode)).unwrap();
        lock(0o000);
        let alone = inspect_in(dir.path());
        lock(0o755);
        write_pam(dir.path(), &format!("{}/login", PAM_DIRS[1]), "auth required pam_unix.so\n");
        lock(0o000);
        let report = inspect_in(dir.path());
        let service = crate::lock::pam::pam_service(|p| join_under_root(dir.path(), &p.to_string_lossy()).exists());
        lock(0o755);
        assert!(matches!(alone.state, LockPamState::Unreadable { .. }), "{alone:?}");
        assert_eq!(report.service, service);
        assert_eq!(report.file.as_deref(), Some(format!("{}/login", PAM_DIRS[1]).as_str()));
        assert_eq!(report.state, LockPamState::PasswordOnly);
    }

    #[test]
    fn comments_after_a_rule_name_no_module_and_keywords_ignore_case() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(
            dir.path(),
            "/etc/pam.d/mandara-lock",
            "auth sufficient pam_python.so /lib/security/custom/pam.py # not howdy\n\
             auth sufficient pam_python.so /lib/security/custom/pam.py howdy\n\
             auth required pam_unix.so # pam_fprintd.so \\\nAUTH INCLUDE keys\n",
        );
        let inspect = || inspect_in(dir.path()).state;
        write_pam(dir.path(), "/etc/pam.d/keys", "auth required pam_unix.so\n");
        assert_eq!(inspect(), LockPamState::PasswordOnly);
        write_pam(dir.path(), "/etc/pam.d/keys", "@Include more\n");
        write_pam(dir.path(), "/etc/pam.d/more", "Auth Sufficient pam_u2f.so\n");
        assert!(matches!(inspect(), LockPamState::BiometricReady { modules } if modules[0].kind == BiometricKind::SecurityKey));
    }

    #[test]
    fn whole_paths_are_followed_and_missing_includes_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let inspect = |rule: &str| {
            write_pam(dir.path(), "/etc/pam.d/mandara-lock", &format!("{rule}\nauth required pam_unix.so\n"));
            inspect_in(dir.path()).state
        };
        for missing in ["biometric", "/etc/security/biometric", "/etc/pam.d/../biometric", "../biometric"] {
            let LockPamState::Unreadable { error } = inspect(&format!("auth include {missing}")) else { panic!("{missing}") };
            assert!(error.contains(missing), "{error}");
        }
        write_pam(dir.path(), "/etc/security/biometric", "auth sufficient pam_fprintd.so\n");
        for include in ["auth include", "auth substack", "@include"] {
            assert!(matches!(inspect(&format!("{include} /etc/security/biometric")), LockPamState::BiometricReady { .. }), "{include}");
        }
        // Named by its path and by its service: the same file.
        write_pam(dir.path(), "/etc/pam.d/keys", "auth required pam_unix.so\n");
        assert_eq!(inspect("auth include /etc/pam.d/keys\nauth include keys"), LockPamState::PasswordOnly);
    }

    #[test]
    fn a_stack_too_large_to_read_whole_is_never_called_password_only() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(dir.path(), "/etc/pam.d/password", "auth required pam_unix.so\n");
        write_pam(dir.path(), "/etc/pam.d/biometric", "auth sufficient pam_fprintd.so\n");
        // The same file over and over counts once.
        let repeated = "auth include password\n".repeat(MAX_INCLUDED_FILES * 2);
        write_pam(dir.path(), "/etc/pam.d/mandara-lock", &format!("{repeated}auth include biometric\n"));
        assert!(matches!(inspect_in(dir.path()).state, LockPamState::BiometricReady { .. }));
        // Too many different files, and files nested too deep.
        let mut many = String::new();
        for i in 0..MAX_INCLUDED_FILES {
            write_pam(dir.path(), &format!("/etc/pam.d/part{i}"), "auth required pam_unix.so\n");
            many.push_str(&format!("auth include part{i}\n"));
        }
        write_pam(dir.path(), "/etc/pam.d/mandara-lock", &many);
        assert!(matches!(inspect_in(dir.path()).state, LockPamState::Unreadable { .. }));
        write_pam(dir.path(), "/etc/pam.d/mandara-lock", "auth include part0\n");
        for i in 0..MAX_INCLUDE_DEPTH {
            write_pam(dir.path(), &format!("/etc/pam.d/part{i}"), &format!("auth include part{}\n", i + 1));
        }
        assert!(matches!(inspect_in(dir.path()).state, LockPamState::Unreadable { .. }));
    }

    #[test]
    fn oversized_pam_file_reports_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let huge = "#".repeat((MAX_PAM_FILE_BYTES as usize) + 16);
        write_pam(dir.path(), "/etc/pam.d/mandara-lock", &huge);
        let report = inspect_in(dir.path());
        assert_eq!(report.service, LOCK_SERVICE);
        assert!(matches!(report.state, LockPamState::Unreadable { .. }));
        assert_eq!(report.primary_biometric(), None);
    }

    #[test]
    fn primary_biometric_follows_pam_execution_order_and_recognizes_extra_modules() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(
            dir.path(),
            "/etc/pam.d/mandara-lock",
            "auth sufficient pam_face_authentication.so\nauth sufficient pam_fprint.so\nauth sufficient pam_u2f.so\n",
        );
        let report = inspect_in(dir.path());
        assert_eq!(report.primary_biometric(), Some(BiometricKind::Face));

        let dir_fp = tempfile::tempdir().unwrap();
        write_pam(
            dir_fp.path(),
            "/etc/pam.d/mandara-lock",
            "auth sufficient pam_fprint.so\nauth sufficient pam_face.so\n",
        );
        let fp_report = inspect_in(dir_fp.path());
        assert_eq!(fp_report.primary_biometric(), Some(BiometricKind::Fingerprint));

        let dir_face = tempfile::tempdir().unwrap();
        write_pam(
            dir_face.path(),
            "/etc/pam.d/mandara-lock",
            "auth sufficient pam_face.so\nauth required pam_unix.so\n",
        );
        assert_eq!(inspect_in(dir_face.path()).primary_biometric(), Some(BiometricKind::Face));

        let dir_empty = tempfile::tempdir().unwrap();
        assert_eq!(inspect_in(dir_empty.path()).primary_biometric(), None);

        let dir_pw = tempfile::tempdir().unwrap();
        write_pam(dir_pw.path(), "/etc/pam.d/mandara-lock", "auth required pam_unix.so\n");
        assert_eq!(inspect_in(dir_pw.path()).primary_biometric(), None);
    }

    #[test]
    fn diamond_include_graph_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        write_pam(dir.path(), "/etc/pam.d/mandara-lock", "auth include d0\n");
        for i in 0..6 {
            let next = i + 1;
            write_pam(
                dir.path(),
                &format!("/etc/pam.d/d{i}"),
                &format!("auth include d{next}\nauth include d{next}\nauth include d{next}\n"),
            );
        }
        write_pam(dir.path(), "/etc/pam.d/d6", "auth sufficient pam_fprintd.so\n");
        let report = inspect_in(dir.path());
        assert!(matches!(report.state, LockPamState::BiometricReady { .. }));
    }
}
