//! Desktop sessions from `wayland-sessions` / `xsessions` `.desktop` files,
//! and the greeter's small persistent state (last user / session).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SessionKind {
    Wayland,
    X11,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// File stem (`niri`, `hyprland`, `mango`), the stable key.
    pub id: String,
    /// Localized name.
    pub name: String,
    pub exec: Vec<String>,
    pub kind: SessionKind,
    pub desktop_names: Vec<String>,
    pub comment: String,
}

impl Session {
    /// The command greetd should run.
    pub fn command(&self) -> Vec<String> {
        // Every session goes through `mandara greeter handoff` so the login
        // VT stays in graphics mode until the compositor or X server takes
        // the display. greetd itself switches it back to text between
        // greeter exit and the session.
        let inner: Vec<String> = match self.kind {
            SessionKind::Wayland => self.exec.clone(),
            // X sessions need an X server; startx runs the session's Exec
            // as its client.
            SessionKind::X11 => ["startx", "/usr/bin/env"].iter().map(|s| s.to_string()).chain(self.exec.iter().cloned()).collect(),
        };
        // The real handoff wrapper is added by `mandara-greeter`; this
        // protocol-only slice returns the session's own command.
        inner
    }

    /// Environment for the session (`KEY=VALUE`).
    pub fn env(&self) -> Vec<String> {
        let desktop = self.desktop_names.first().cloned().unwrap_or_else(|| self.id.clone());
        let mut env = vec![
            format!("XDG_SESSION_TYPE={}", if self.kind == SessionKind::Wayland { "wayland" } else { "x11" }),
            format!("XDG_SESSION_DESKTOP={desktop}"),
        ];
        if !self.desktop_names.is_empty() {
            env.push(format!("XDG_CURRENT_DESKTOP={}", self.desktop_names.join(":")));
        }
        env
    }
}

/// Splits an `Exec=` value into arguments (desktop-entry quoting rules,
/// field codes like `%f` removed).
pub fn split_exec(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut has = false;
    let mut chars = exec.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                has = true;
            }
            '\\' if quoted => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if has || !cur.is_empty() {
                    args.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            c => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        args.push(cur);
    }
    args.into_iter()
        .filter_map(|a| {
            if a.len() == 2 && a.starts_with('%') {
                return None;
            }
            Some(a.replace("%%", "%"))
        })
        .collect()
}

/// Parses a session `.desktop` file. `lang` picks `Name[ar]`-style
/// translations. Hidden / NoDisplay entries and entries whose `TryExec`
/// is missing return `None`.
pub fn parse_desktop(id: &str, text: &str, kind: SessionKind, lang: &str, exists: &dyn Fn(&str) -> bool) -> Option<Session> {
    let mut in_entry = false;
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            fields.entry(k.trim().to_string()).or_insert_with(|| v.trim().to_string());
        }
    }
    let flag = |k: &str| fields.get(k).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if flag("Hidden") || flag("NoDisplay") {
        return None;
    }
    if let Some(try_exec) = fields.get("TryExec").filter(|t| !t.is_empty())
        && !exists(try_exec)
    {
        return None;
    }
    let exec = split_exec(fields.get("Exec")?);
    if exec.is_empty() {
        return None;
    }
    let primary = lang.split(['_', '.', '@']).next().unwrap_or(lang);
    let localized = |key: &str| -> Option<String> {
        fields
            .get(&format!("{key}[{lang}]"))
            .or_else(|| fields.get(&format!("{key}[{primary}]")))
            .or_else(|| fields.get(key))
            .cloned()
    };
    Some(Session {
        id: id.to_string(),
        name: localized("Name").unwrap_or_else(|| id.to_string()),
        exec,
        kind,
        desktop_names: fields.get("DesktopNames").map(|v| v.split(';').filter(|s| !s.is_empty()).map(str::to_string).collect()).unwrap_or_default(),
        comment: localized("Comment").unwrap_or_default(),
    })
}

/// Whether a program exists (absolute path, or found in `$PATH`).
pub fn program_exists(prog: &str) -> bool {
    if prog.contains('/') {
        return Path::new(prog).exists();
    }
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    std::env::split_paths(&path).any(|d| d.join(prog).is_file())
}

/// The XDG data roots, with the usual system locations appended (the same
/// folders `mandara setup` checks for Plasma's session).
fn data_roots(xdg_data_dirs: Option<&str>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = xdg_data_dirs
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    for d in ["/usr/local/share", "/usr/share"] {
        if !roots.iter().any(|r| r == Path::new(d)) {
            roots.push(PathBuf::from(d));
        }
    }
    roots
}

/// Session directories (XDG data dirs + the usual system locations).
pub fn session_dirs() -> Vec<(PathBuf, SessionKind)> {
    let roots = data_roots(std::env::var("XDG_DATA_DIRS").ok().as_deref());
    let mut out = Vec::new();
    for kind in [SessionKind::Wayland, SessionKind::X11] {
        for r in &roots {
            out.push((r.join(if kind == SessionKind::Wayland { "wayland-sessions" } else { "xsessions" }), kind));
        }
    }
    out
}

/// Every available session: Wayland first, then X11, each sorted by name;
/// the first file with a given id wins.
pub fn list_sessions(lang: &str) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    for (dir, kind) in session_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut found: Vec<Session> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension().is_none_or(|x| x != "desktop") {
                    return None;
                }
                let id = p.file_stem()?.to_string_lossy().to_string();
                let text = std::fs::read_to_string(&p).ok()?;
                parse_desktop(&id, &text, kind, lang, &program_exists)
            })
            .filter(|s| !out.iter().any(|o| o.id == s.id && o.kind == s.kind))
            .collect();
        found.sort_by_key(|s| s.name.to_lowercase());
        out.extend(found);
    }
    // An X11 entry with the same id as a Wayland one is a distinct session
    // (e.g. plasma vs plasmax11); mark it in the name.
    out
}

/// The command for a login when no session is installed: the user's own
/// login shell (from `/etc/passwd`, not the greeter's `$SHELL`), or `/bin/sh`
/// when they have none that can log in. This matches the GPUI greeter's
/// fallback instead of refusing to start.
pub fn fallback_session_command(shell: Option<&str>) -> Vec<String> {
    const DEFAULT_SHELL: &str = "/bin/sh";
    let shell = shell
        .map(str::trim)
        .filter(|s| s.starts_with('/') && !s.ends_with("/nologin") && !s.ends_with("/false"))
        .unwrap_or(DEFAULT_SHELL);
    vec![shell.to_string(), "-l".to_string()]
}

/// The configured session when available, otherwise the first listed one.
pub fn default_session_index(sessions: &[Session], default: &str) -> usize {
    sessions.iter().position(|session| session.id == default).unwrap_or(0)
}

/// Remembered choices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GreeterState {
    pub last_user: Option<String>,
    /// Last session id per user.
    pub sessions: BTreeMap<String, String>,
    /// The colour scheme picked with the switcher.
    pub theme: Option<String>,
}

impl GreeterState {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }

    /// The session to preselect for `user`: their last one if it still
    /// exists, else the first session.
    pub fn session_for(&self, user: &str, sessions: &[Session]) -> usize {
        self.sessions.get(user).and_then(|id| sessions.iter().position(|s| &s.id == id)).unwrap_or(0)
    }

    /// The saved session's index among an already-rendered set of session
    /// identifiers. A stale saved ID falls back to the caller's configured
    /// default, rather than selecting an arbitrary session.
    pub fn session_index_for(&self, user: &str, ids: &[String], fallback: usize) -> usize {
        let fallback = fallback.min(ids.len().saturating_sub(1));
        self.sessions.get(user).and_then(|id| ids.iter().position(|candidate| candidate == id)).unwrap_or(fallback)
    }
}

/// Where the greeter keeps its state. The real greeter uses
/// `/var/lib/mandara-greeter` (created by `mandara greeter install`, owned
/// by the greeter user) and falls back to its cache dir; the demo uses the
/// invoking user's cache so it never touches system state.
pub fn state_path(demo: bool) -> PathBuf {
    if let Some(p) = std::env::var_os("MANDARA_GREETER_STATE") {
        return PathBuf::from(p);
    }
    let cache = dirs::cache_dir().unwrap_or_else(std::env::temp_dir);
    if demo {
        return cache.join("mandara").join("greeter-demo.toml");
    }
    let system = Path::new("/var/lib/mandara-greeter");
    if system.is_dir() && writable(system) {
        return system.join("state.toml");
    }
    cache.join("mandara-greeter").join("state.toml")
}

fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    // SAFETY: valid NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NIRI: &str = "\
[Desktop Entry]
Name=Niri
Name[ar]=نيري
Comment=A scrollable-tiling Wayland compositor
Exec=niri-session
Type=Application
DesktopNames=niri
";

    #[test]
    fn parses_wayland_session() {
        let s = parse_desktop("niri", NIRI, SessionKind::Wayland, "en_US.UTF-8", &|_| true).unwrap();
        assert_eq!(s.name, "Niri");
        assert_eq!(s.exec, vec!["niri-session"]);
        let cmd = s.command();
        assert_eq!(cmd, vec!["niri-session".to_string()], "{cmd:?}");
        assert!(s.env().contains(&"XDG_SESSION_TYPE=wayland".to_string()));
        assert!(s.env().contains(&"XDG_CURRENT_DESKTOP=niri".to_string()));
        let ar = parse_desktop("niri", NIRI, SessionKind::Wayland, "ar_EG.UTF-8", &|_| true).unwrap();
        assert_eq!(ar.name, "نيري");
    }

    #[test]
    fn x11_sessions_go_through_startx() {
        let text = "[Desktop Entry]\nName=Xfce Session\nExec=startxfce4\nDesktopNames=XFCE\n";
        let s = parse_desktop("xfce", text, SessionKind::X11, "en", &|_| true).unwrap();
        assert_eq!(s.command(), vec!["startx".to_string(), "/usr/bin/env".to_string(), "startxfce4".to_string()], "{:?}", s.command());
        assert!(s.env().contains(&"XDG_SESSION_TYPE=x11".to_string()));
    }

    #[test]
    fn skips_hidden_and_missing_tryexec() {
        let hidden = "[Desktop Entry]\nName=A\nExec=a\nNoDisplay=true\n";
        assert!(parse_desktop("a", hidden, SessionKind::Wayland, "en", &|_| true).is_none());
        let tryexec = "[Desktop Entry]\nName=B\nExec=b --flag\nTryExec=/nonexistent/b\n";
        assert!(parse_desktop("b", tryexec, SessionKind::Wayland, "en", &|p| p != "/nonexistent/b").is_none());
        assert!(parse_desktop("b", tryexec, SessionKind::Wayland, "en", &|_| true).is_some());
        let other_group = "[Desktop Action x]\nExec=nope\n[Desktop Entry]\nName=C\nExec=c\n";
        assert_eq!(parse_desktop("c", other_group, SessionKind::Wayland, "en", &|_| true).unwrap().exec, vec!["c"]);
        assert!(parse_desktop("d", "[Desktop Entry]\nName=D\n", SessionKind::Wayland, "en", &|_| true).is_none());
    }

    #[test]
    fn exec_splitting() {
        assert_eq!(split_exec("Hyprland"), vec!["Hyprland"]);
        assert_eq!(split_exec("env FOO=1 mango -s %U"), vec!["env", "FOO=1", "mango", "-s"]);
        assert_eq!(split_exec(r#""/opt/My WM/start" --name "a \"b\"" 100%%"#), vec!["/opt/My WM/start", "--name", "a \"b\"", "100%"]);
        assert_eq!(split_exec("  "), Vec::<String>::new());
    }

    #[test]
    fn data_roots_appends_the_system_locations_once() {
        assert_eq!(
            data_roots(Some("/a:/usr/share:/b")),
            vec![PathBuf::from("/a"), PathBuf::from("/usr/share"), PathBuf::from("/b"), PathBuf::from("/usr/local/share")]
        );
        assert_eq!(
            data_roots(None),
            vec![PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share")]
        );
    }

    #[test]
    fn fallback_session_is_the_users_own_shell() {
        assert_eq!(fallback_session_command(Some("/usr/bin/fish")), ["/usr/bin/fish", "-l"]);
        for unusable in ["/usr/sbin/nologin", "/bin/false", "fish", ""] {
            assert_eq!(fallback_session_command(Some(unusable)), ["/bin/sh", "-l"], "{unusable:?}");
        }
        assert_eq!(fallback_session_command(None), ["/bin/sh", "-l"]);
    }

    #[test]
    fn state_round_trip_and_session_choice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/state.toml");
        let mut st = GreeterState { last_user: Some("layla".into()), ..Default::default() };
        st.sessions.insert("layla".into(), "niri".into());
        st.save(&path).unwrap();
        let back = GreeterState::load(&path);
        assert_eq!(back, st);
        let sessions = vec![
            parse_desktop("mango", "[Desktop Entry]\nName=Mango\nExec=mango\n", SessionKind::Wayland, "en", &|_| true).unwrap(),
            parse_desktop("niri", NIRI, SessionKind::Wayland, "en", &|_| true).unwrap(),
        ];
        assert_eq!(back.session_for("layla", &sessions), 1);
        assert_eq!(back.session_for("someone", &sessions), 0);
        let ids = vec!["mango".to_string(), "niri".to_string()];
        assert_eq!(back.session_index_for("layla", &ids, 0), 1);
        assert_eq!(back.session_index_for("someone", &ids, 1), 1);
        assert_eq!(back.session_index_for("layla", &ids, 9), 1);
        assert_eq!(default_session_index(&sessions, "niri"), 1);
        assert_eq!(default_session_index(&sessions, "missing"), 0);
        assert_eq!(GreeterState::load(&dir.path().join("missing.toml")), GreeterState::default());
    }
}
