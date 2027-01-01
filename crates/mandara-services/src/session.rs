//! Session / power actions and idle inhibition over logind's D-Bus API
//! (ConsoleKit2's on FreeBSD, with the base system's `shutdown` and
//! `acpiconf` as the fallback).

use mandara_i18n::{t, tf};
use serde::Serialize;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionAction {
    Lock,
    Logout,
    Suspend,
    Hibernate,
    Reboot,
    Shutdown,
}

impl SessionAction {
    pub const ALL: [SessionAction; 6] = [
        SessionAction::Lock,
        SessionAction::Logout,
        SessionAction::Suspend,
        SessionAction::Hibernate,
        SessionAction::Reboot,
        SessionAction::Shutdown,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SessionAction::Lock => "lock",
            SessionAction::Logout => "logout",
            SessionAction::Suspend => "suspend",
            SessionAction::Hibernate => "hibernate",
            SessionAction::Reboot => "reboot",
            SessionAction::Shutdown => "shutdown",
        }
    }

    /// The action's name in the current language.
    pub fn label(self) -> &'static str {
        match self {
            SessionAction::Lock => t("Lock"),
            SessionAction::Logout => t("Log out"),
            SessionAction::Suspend => t("Sleep"),
            SessionAction::Hibernate => t("Hibernate"),
            SessionAction::Reboot => t("Restart"),
            SessionAction::Shutdown => t("Shut down"),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    /// Whether the action ends the session or powers the machine off.
    pub fn is_destructive(self) -> bool {
        matches!(self, SessionAction::Logout | SessionAction::Reboot | SessionAction::Shutdown)
    }

    /// The logind call this action makes (documentation / diagnostics).
    #[cfg(target_os = "freebsd")]
    pub fn describe(self) -> &'static str {
        match self {
            SessionAction::Lock => "ConsoleKit.Session.Lock",
            SessionAction::Logout => "compositor quit",
            SessionAction::Suspend => "ConsoleKit.Manager.Suspend / acpiconf -s 3",
            SessionAction::Hibernate => "ConsoleKit.Manager.Hibernate",
            SessionAction::Reboot => "ConsoleKit.Manager.Reboot / shutdown -r now",
            SessionAction::Shutdown => "ConsoleKit.Manager.PowerOff / shutdown -p now",
        }
    }

    /// The logind call this action makes (documentation / diagnostics).
    #[cfg(not(target_os = "freebsd"))]
    pub fn describe(self) -> &'static str {
        match self {
            SessionAction::Lock => "login1.Session.Lock",
            SessionAction::Logout => "compositor quit / the desktop's logout / login1.Session.Terminate",
            SessionAction::Suspend => "login1.Manager.Suspend",
            SessionAction::Hibernate => "login1.Manager.Hibernate",
            SessionAction::Reboot => "login1.Manager.Reboot",
            SessionAction::Shutdown => "login1.Manager.PowerOff",
        }
    }

    /// Runs the action over logind's D-Bus API (no external tools). Logout
    /// asks the running compositor to quit first (MangoWM, Niri, Hyprland,
    /// Sway), or Plasma or COSMIC to log out; only when neither answers does
    /// it fall back to logind `Session.Terminate`.
    ///
    /// Blocks the calling thread (D-Bus round trips, compositor sockets):
    /// call it from a worker thread, never from the UI or a service task.
    pub fn run(self) -> Result<(), String> {
        crate::runtime::block_on(self.call())
    }

    /// Whether the action takes the session's VT back to text mode (logind
    /// restores it when the compositor exits or the machine goes down).
    pub fn ends_session(self) -> bool {
        matches!(self, SessionAction::Logout | SessionAction::Reboot | SessionAction::Shutdown)
    }

    /// Whether the desktop shows its own way out: Plasma's logout screen, and
    /// apps that ask about unsaved work, which nothing may cover.
    pub fn desktop_shows_it(self) -> bool {
        self == SessionAction::Logout && DesktopLogout::current() == Some(DesktopLogout::Plasma)
    }

    async fn call(self) -> Result<(), String> {
        use crate::actor::proxy;
        let err = |e: zbus::Error| tf("{action} failed ({call}): {error}", &[("action", &self.label()), ("call", &self.describe()), ("error", &e)]);
        // The console is blanked first, whichever compositor runs (MangoWM,
        // Niri, Hyprland, Sway, Umbriel, any other) and whether it or
        // logind ends the session.
        let quit = before_session_end(self, |graphics| {
            crate::vt::session_end(crate::vt::fill(), graphics);
        }, || (self == SessionAction::Logout).then(compositor_quit));
        if let Some(quit) = quit {
            match quit {
                Ok(how) => {
                    tracing::info!("log out: {how}");
                    return Ok(());
                }
                // No compositor socket, or a stale one: the desktop's own
                // logout, or logind ends the session instead.
                Err(CompositorQuit::Unreachable(e)) => match DesktopLogout::current() {
                    Some(desktop) => {
                        let asked = match crate::runtime::session().await {
                            Ok(conn) => desktop.ask(&conn).await,
                            Err(e) => Err(e),
                        };
                        match asked {
                            Ok(()) => {
                                tracing::info!("log out: {desktop:?}'s own logout");
                                return Ok(());
                            }
                            Err(e) => tracing::warn!("log out: {desktop:?} didn't answer ({e}); asking logind"),
                        }
                    }
                    None => tracing::warn!("log out: {e}; asking logind"),
                },
                Err(CompositorQuit::Refused { call, error }) => {
                    return Err(tf("{action} failed ({call}): {error}", &[("action", &self.label()), ("call", &call), ("error", &error)]));
                }
            }
        }
        #[cfg(target_os = "freebsd")]
        if self == SessionAction::Logout {
            // ConsoleKit2 sessions can't be terminated over D-Bus; the
            // compositor ends the session when it quits.
            return Err(tf("{action} failed ({call}): {error}", &[("action", &self.label()), ("call", &self.describe()), ("error", &t("Quit the compositor to log out"))]));
        }
        use crate::logind::bus::{DEST, MANAGER, MANAGER_PATH, SESSION};
        match self {
            SessionAction::Lock | SessionAction::Logout => {
                // logind's Lock is only a signal: with nobody subscribed it
                // would "succeed" and lock nothing.
                #[cfg(not(target_os = "freebsd"))]
                if self == SessionAction::Lock && !crate::logind::lock_requests_handled() {
                    return Err(t("The lock screen did not confirm that the session is locked").into());
                }
                let conn = crate::runtime::system().await.map_err(err)?;
                // This shell's own session (the one the lock screen answers
                // for), not logind's "auto" guess.
                let path = crate::logind::session_path(&conn).await.map_err(err)?;
                let session = proxy(&conn, DEST, path.as_str(), SESSION).await.map_err(err)?;
                // COSMIC starts a compositor that is asked to quit again.
                if self == SessionAction::Logout
                    && DesktopLogout::current().is_none()
                    && session.get_property::<String>("Service").await.is_ok_and(|service| started_by_sddm(&service))
                    && let Some(compositor) = mandara_compositor::detect().and_then(|_| mandara_compositor::display_server_pid())
                    && end_process(compositor, COMPOSITOR_QUITS_WITHIN).await
                {
                    tracing::info!("log out: the compositor quit");
                    return Ok(());
                }
                let method = if self == SessionAction::Lock { "Lock" } else { "Terminate" };
                session.call::<_, _, ()>(method, &()).await.map_err(err)
            }
            _ => {
                let method = match self {
                    SessionAction::Suspend => "Suspend",
                    SessionAction::Hibernate => "Hibernate",
                    SessionAction::Reboot => "Reboot",
                    _ => "PowerOff",
                };
                // A system bus that can't be reached counts like a manager
                // that isn't on it (FreeBSD falls back below).
                let result = async {
                    let conn = crate::runtime::system().await?;
                    let manager = proxy(&conn, DEST, MANAGER_PATH, MANAGER).await?;
                    // `interactive = true` lets polkit prompt when required.
                    manager.call::<_, _, ()>(method, &(true,)).await
                }
                .await;
                // FreeBSD without ConsoleKit2: the base system's own tools,
                // as root through pkexec and Mandara's password prompt.
                #[cfg(target_os = "freebsd")]
                if let Err(e) = &result
                    && crate::freebsd::power::bus_missing(e)
                {
                    return crate::freebsd::power::run(method, crate::freebsd::power::Via::Pkexec).map_err(|e| tf("{action} failed ({call}): {error}", &[("action", &self.label()), ("call", &self.describe()), ("error", &e)]));
                }
                result.map_err(err)
            }
        }
    }
}

/// Runs `end` (the compositor quit, or nothing for logind's calls) after
/// `console`, when `action` ends the session: the session's VT is left
/// empty, cursorless and in the login screen's colour before anything can
/// put it back into text mode. Restart and power-off keep it in graphics
/// mode too (`console(true)`), so nothing at all shows until the machine
/// goes down.
fn before_session_end<T>(action: SessionAction, console: impl FnOnce(bool), end: impl FnOnce() -> T) -> T {
    if action.ends_session() {
        console(matches!(action, SessionAction::Reboot | SessionAction::Shutdown));
    }
    end()
}

/// How long a compositor gets to acknowledge a quit.
const QUIT_REPLY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Why the compositor didn't quit.
#[derive(Debug, PartialEq)]
enum CompositorQuit {
    /// No known compositor socket, or it couldn't be reached.
    Unreachable(String),
    /// It answered with an error.
    Refused { call: String, error: String },
}

/// A desktop whose session manager logs out itself, on the session bus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopLogout {
    /// As its own menu does: apps may ask about unsaved work, then the
    /// session ends.
    Plasma,
    Cosmic,
}

impl DesktopLogout {
    /// The desktop this session runs, if it is one of them.
    fn current() -> Option<Self> {
        Self::named(&std::env::var("XDG_CURRENT_DESKTOP").ok()?)
    }

    /// The first of `desktops` (`XDG_CURRENT_DESKTOP`) that is one of them.
    fn named(desktops: &str) -> Option<Self> {
        desktops.split(':').find_map(|d| match d {
            d if d.eq_ignore_ascii_case("KDE") => Some(Self::Plasma),
            d if d.eq_ignore_ascii_case("COSMIC") => Some(Self::Cosmic),
            _ => None,
        })
    }

    /// The bus name (its interface too), the object and the method.
    fn call(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Plasma => ("org.kde.Shutdown", "/Shutdown", "logout"),
            Self::Cosmic => ("com.system76.CosmicSession", "/com/system76/CosmicSession", "Exit"),
        }
    }

    /// Asks it to log out. Plasma answers before it asks the apps.
    async fn ask(self, conn: &zbus::Connection) -> zbus::Result<()> {
        const ANSWER_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);
        let (name, object, method) = self.call();
        let call = async { crate::actor::proxy(conn, name, object, name).await?.call::<_, _, ()>(method, &()).await };
        crate::runtime::timeout(ANSWER_WITHIN, call).await.unwrap_or_else(|| Err(zbus::Error::Failure("no answer".into())))
    }
}

/// Whether SDDM started the session (its logind `Service`: `sddm`,
/// `sddm-autologin`). `Session.Terminate` kills SDDM's helper as well, which
/// then exits as if the login had failed: SDDM leaves the screen black and
/// never shows its login screen (#616). Its session has to end by itself.
fn started_by_sddm(service: &str) -> bool {
    service.starts_with("sddm")
}

/// How long a compositor gets to quit by itself before logind ends the session.
const COMPOSITOR_QUITS_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

/// Asks process `pid` to quit (`SIGTERM`); whether it did in time.
async fn end_process(pid: u32, within: std::time::Duration) -> bool {
    use rustix::process::{Pid, Signal, kill_process, test_kill_process};
    const LOOK_EVERY: std::time::Duration = std::time::Duration::from_millis(50);
    let Some(pid) = i32::try_from(pid).ok().filter(|pid| *pid > 1).and_then(Pid::from_raw) else {
        return false;
    };
    if kill_process(pid, Signal::TERM).is_err() {
        return false;
    }
    let gone = async {
        while test_kill_process(pid).is_ok() {
            async_io::Timer::after(LOOK_EVERY).await;
        }
    };
    crate::runtime::timeout(within, gone).await.is_some()
}

/// Asks the running compositor to quit so its session wrapper (niri-session,
/// etc.) can tear down `graphical-session.target` cleanly. logind
/// `Session.Terminate` alone kills that wrapper first and leaves long-lived
/// user services (like `niri.service`) behind — see #209.
fn compositor_quit() -> Result<&'static str, CompositorQuit> {
    compositor_quit_with(|key| std::env::var_os(key))
}

/// Looks up compositor sockets through `env` so tests can pass fixed values
/// without mutating process-wide environment variables.
fn compositor_quit_with(env: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<&'static str, CompositorQuit> {
    let mut last_unreachable = None;
    let mut try_one = |label: &'static str, result: Result<(), CompositorQuit>| -> Option<Result<&'static str, CompositorQuit>> {
        match result {
            Ok(()) => Some(Ok(label)),
            Err(CompositorQuit::Refused { call, error }) => Some(Err(CompositorQuit::Refused { call, error })),
            Err(CompositorQuit::Unreachable(e)) => {
                last_unreachable = Some(e);
                None
            }
        }
    };
    if let Some(sock) = env("MANGO_INSTANCE_SIGNATURE")
        && let Some(done) = try_one("MangoWM dispatch quit", mango_quit(std::path::Path::new(&sock)))
    {
        return done;
    }
    if let Some(sock) = env("NIRI_SOCKET")
        && let Some(done) = try_one("niri Action::Quit", niri_quit(std::path::Path::new(&sock)))
    {
        return done;
    }
    if let Some(sig) = env("HYPRLAND_INSTANCE_SIGNATURE") {
        let result = match env("XDG_RUNTIME_DIR") {
            Some(runtime) => hyprland_exit(std::path::Path::new(&runtime).join("hypr").join(sig).join(".socket.sock")),
            None => Err(CompositorQuit::Unreachable("HYPRLAND_INSTANCE_SIGNATURE set but XDG_RUNTIME_DIR is missing".into())),
        };
        if let Some(done) = try_one("hyprland dispatch exit", result) {
            return done;
        }
    }
    if let Some(sock) = env("SWAYSOCK").or_else(|| env("I3SOCK"))
        && let Some(done) = try_one("sway/i3 exit", sway_exit(std::path::Path::new(&sock)))
    {
        return done;
    }
    Err(CompositorQuit::Unreachable(last_unreachable.unwrap_or_else(|| "no compositor quit socket in the environment".into())))
}

/// Asks MangoWM to quit (ending the session it runs) and waits for its
/// answer: MangoWM only carries out a command once it has written the reply,
/// so a client that hangs up straight after sending it never logs out.
fn mango_quit(sock: &std::path::Path) -> Result<(), CompositorQuit> {
    use std::io::{BufRead as _, Write as _};
    let mut stream = std::os::unix::net::UnixStream::connect(sock).map_err(|e| CompositorQuit::Unreachable(format!("MangoWM socket: {e}")))?;
    let _ = stream.set_read_timeout(Some(QUIT_REPLY_TIMEOUT));
    writeln!(stream, "dispatch quit").map_err(|e| CompositorQuit::Unreachable(format!("MangoWM socket: {e}")))?;
    let mut reply = String::new();
    // No reply (it quit before answering, or timed out) still counts: the
    // command was delivered.
    let _ = std::io::BufReader::new(&stream).read_line(&mut reply);
    match mango_reply_error(&reply) {
        Some(error) => Err(CompositorQuit::Refused { call: "MangoWM dispatch quit".into(), error }),
        None => Ok(()),
    }
}

/// The error in a MangoWM reply line (`{"error":"…"}`), if any.
fn mango_reply_error(reply: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(reply.trim()).ok()?;
    v.get("error").and_then(|e| e.as_str()).map(str::to_string)
}

/// `{"Action":{"Quit":{"skip_confirmation":true}}}` on `$NIRI_SOCKET`.
fn niri_quit(sock: &std::path::Path) -> Result<(), CompositorQuit> {
    use std::io::{BufRead as _, Write as _};
    let mut stream = std::os::unix::net::UnixStream::connect(sock).map_err(|e| CompositorQuit::Unreachable(format!("niri socket: {e}")))?;
    let _ = stream.set_read_timeout(Some(QUIT_REPLY_TIMEOUT));
    // skip_confirmation: the session menu already confirmed.
    writeln!(stream, r#"{{"Action":{{"Quit":{{"skip_confirmation":true}}}}}}"#).map_err(|e| CompositorQuit::Unreachable(format!("niri socket: {e}")))?;
    let mut reply = String::new();
    match std::io::BufReader::new(&stream).read_line(&mut reply) {
        // Clean close with no bytes: niri quit before answering.
        Ok(0) => Ok(()),
        Ok(_) => match niri_reply_error(&reply) {
            Some(error) => Err(CompositorQuit::Refused { call: "niri Action::Quit".into(), error }),
            None => Ok(()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {
            Err(CompositorQuit::Unreachable(format!("niri socket: {e}")))
        }
        // Broken pipe / connection reset after accept: treat as delivered.
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof || e.kind() == std::io::ErrorKind::ConnectionReset || e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(CompositorQuit::Unreachable(format!("niri socket: {e}"))),
    }
}

/// The error in a niri reply (`{"Err":…}`), if any.
fn niri_reply_error(reply: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(reply.trim()).ok()?;
    v.get("Err").map(|e| match e {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

/// Asks Hyprland to exit through its `.socket.sock`. With a Lua config (the
/// only kind from 0.57 on) a dispatch is a Lua call. With a hyprlang config
/// that call is no known dispatcher, so nothing happened yet and the old name
/// follows.
fn hyprland_exit(sock: impl AsRef<std::path::Path>) -> Result<(), CompositorQuit> {
    let sock = sock.as_ref();
    match hyprland_dispatch(sock, "hl.dsp.exit()") {
        Err(CompositorQuit::Refused { error, .. }) if error == HYPRLAND_UNKNOWN_DISPATCHER => hyprland_dispatch(sock, "exit"),
        result => result,
    }
}

/// What a hyprlang Hyprland answers to a dispatcher it doesn't know.
const HYPRLAND_UNKNOWN_DISPATCHER: &str = "Invalid dispatcher";

/// `dispatch <call>` on Hyprland's `.socket.sock`.
fn hyprland_dispatch(sock: &std::path::Path, call: &str) -> Result<(), CompositorQuit> {
    use std::io::{Read as _, Write as _};
    let mut stream = std::os::unix::net::UnixStream::connect(sock).map_err(|e| CompositorQuit::Unreachable(format!("Hyprland socket: {e}")))?;
    let _ = stream.set_read_timeout(Some(QUIT_REPLY_TIMEOUT));
    stream.write_all(format!("dispatch {call}").as_bytes()).map_err(|e| CompositorQuit::Unreachable(format!("Hyprland socket: {e}")))?;
    let mut reply = String::new();
    match stream.read_to_string(&mut reply) {
        Ok(0) => Ok(()),
        Ok(_) => {
            let trimmed = reply.trim();
            if trimmed.is_empty() || trimmed == "ok" || trimmed.starts_with("ok\n") {
                Ok(())
            } else {
                Err(CompositorQuit::Refused { call: format!("hyprland dispatch {call}"), error: trimmed.to_string() })
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {
            Err(CompositorQuit::Unreachable(format!("Hyprland socket: {e}")))
        }
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof || e.kind() == std::io::ErrorKind::ConnectionReset || e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(CompositorQuit::Unreachable(format!("Hyprland socket: {e}"))),
    }
}

/// i3-compatible `exit` on `$SWAYSOCK` / `$I3SOCK`.
fn sway_exit(sock: &std::path::Path) -> Result<(), CompositorQuit> {
    // Prefer the library path when linked; otherwise speak the i3 IPC payload
    // by hand so Mandara stays free of an optional sway dependency here.
    use std::io::{Read as _, Write as _};
    let mut stream = std::os::unix::net::UnixStream::connect(sock).map_err(|e| CompositorQuit::Unreachable(format!("Sway/i3 socket: {e}")))?;
    let _ = stream.set_read_timeout(Some(QUIT_REPLY_TIMEOUT));
    let payload = b"exit";
    let mut message = Vec::with_capacity(14 + payload.len());
    message.extend_from_slice(b"i3-ipc");
    message.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    message.extend_from_slice(&0u32.to_ne_bytes()); // RUN_COMMAND
    message.extend_from_slice(payload);
    stream.write_all(&message).map_err(|e| CompositorQuit::Unreachable(format!("Sway/i3 socket: {e}")))?;
    let mut header = [0u8; 14];
    match stream.read_exact(&mut header) {
        Ok(()) => {}
        // i3 closes the socket without a reply when exit runs.
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof
            || e.kind() == std::io::ErrorKind::ConnectionReset
            || e.kind() == std::io::ErrorKind::BrokenPipe =>
        {
            return Ok(());
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {
            return Err(CompositorQuit::Unreachable(format!("Sway/i3 socket: {e}")));
        }
        Err(e) => return Err(CompositorQuit::Unreachable(format!("Sway/i3 socket: {e}"))),
    }
    if &header[..6] != b"i3-ipc" {
        return Err(CompositorQuit::Refused { call: "sway/i3 exit".into(), error: t("malformed IPC reply").into() });
    }
    let len = u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
    let mut body = vec![0u8; len.min(4096)];
    match stream.read_exact(&mut body) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof
            || e.kind() == std::io::ErrorKind::ConnectionReset
            || e.kind() == std::io::ErrorKind::BrokenPipe =>
        {
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut => {
            Err(CompositorQuit::Unreachable(format!("Sway/i3 socket: {e}")))
        }
        Err(e) => Err(CompositorQuit::Unreachable(format!("Sway/i3 socket: {e}"))),
    }
}

/// Holds a logind idle/sleep inhibitor; dropping it releases the lock.
pub struct Inhibitor(#[allow(dead_code)] std::os::fd::OwnedFd);

/// Blocks idle and sleep (`Inhibit("idle:sleep", …, "block")`).
pub fn inhibit_idle(why: &str) -> Result<Inhibitor, String> {
    let why = why.to_string();
    crate::runtime::block_on(async move {
        {
            let conn = crate::runtime::system().await.map_err(|e| e.to_string())?;
            use crate::logind::bus;
            let manager = crate::actor::proxy(&conn, bus::DEST, bus::MANAGER_PATH, bus::MANAGER)
                .await
                .map_err(|e| e.to_string())?;
            let fd: zbus::zvariant::OwnedFd = manager
                .call("Inhibit", &("idle:sleep", "Mandara Shell", why.as_str(), "block"))
                .await
                .map_err(|e| tf("Could not keep the screen awake: {error}", &[("error", &e)]))?;
            Ok(Inhibitor(fd.into()))
        }
    })
}

/// Opens a file or folder the way the shell does (blocks: it reads the MIME
/// and app lists).
pub type OpenPath = std::sync::Arc<dyn Fn(&std::path::Path) -> Result<(), String> + Send + Sync>;

/// The browser chosen in Studio → Applications for links Mandara opens
/// (`None` = the system default through the portal), and what opens files
/// and folders: the portal refuses `file://` addresses.
static OPENERS: std::sync::RwLock<(Option<String>, Option<OpenPath>)> = std::sync::RwLock::new((None, None));

/// Sets the preferred browser command (empty = default) and what opens
/// files and folders.
pub fn set_openers(browser: &str, path: OpenPath) {
    if let Ok(mut openers) = OPENERS.write() {
        *openers = (Some(browser.trim().to_string()).filter(|b| !b.is_empty()), Some(path));
    }
}

/// The argv `browser` opens `uri` with, for a web address.
fn browser_argv(uri: &str, browser: &str) -> Option<Vec<String>> {
    let mut argv = mandara_config::apps::command_words(browser);
    if argv.is_empty() || !(uri.starts_with("http://") || uri.starts_with("https://")) {
        return None;
    }
    argv.push(uri.to_string());
    Some(argv)
}

/// Opens a URL with the user's default handler through the desktop portal
/// (`org.freedesktop.portal.OpenURI`) — pure D-Bus, no `xdg-open` — or with
/// the browser picked in Studio → Applications; a `file://` address as the
/// shell opens files and folders ([`set_openers`]). Blocks the calling
/// thread: service tasks must use [`open_uri_async`].
pub fn open_uri(uri: &str) -> Result<(), String> {
    crate::runtime::block_on(open_uri_async(uri))
}

/// [`open_uri`] for service tasks: awaits the portal instead of blocking an
/// executor thread.
pub async fn open_uri_async(uri: &str) -> Result<(), String> {
    let (browser, open_path) = OPENERS.read().map(|openers| openers.clone()).unwrap_or_default();
    if let (Some(path), Some(open)) = (uri.strip_prefix("file://"), open_path) {
        // Drives send encoded addresses (`/run/media/u/My%20Disk`).
        let path = std::path::PathBuf::from(crate::mpris::percent_decode(path));
        return crate::runtime::unblock(move || open(&path)).await;
    }
    if let Some(argv) = browser.and_then(|browser| browser_argv(uri, &browser)) {
        use std::os::unix::process::CommandExt as _;
        return crate::reaper::spawn(std::process::Command::new(&argv[0]).args(&argv[1..]).process_group(0)).map(|_| ()).map_err(|e| tf("Could not open {uri}: {error}", &[("uri", &uri), ("error", &e)]));
    }
    let conn = crate::runtime::session().await.map_err(|e| e.to_string())?;
    let portal = crate::actor::proxy(&conn, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.OpenURI")
        .await
        .map_err(|e| e.to_string())?;
    let options: std::collections::HashMap<&str, zbus::zvariant::Value> = std::collections::HashMap::new();
    portal
        .call::<_, _, zbus::zvariant::OwnedObjectPath>("OpenURI", &("", uri, options))
        .await
        .map(|_| ())
        .map_err(|e| tf("Could not open {uri}: {error}", &[("uri", &uri), ("error", &e)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sign-out, restart and power-off blank the console before the
    /// compositor (or logind) is asked; nothing else touches it.
    #[test]
    fn the_console_is_blanked_before_the_session_ends() {
        for action in SessionAction::ALL {
            let steps = std::cell::RefCell::new(Vec::new());
            let ended = before_session_end(action, |graphics| steps.borrow_mut().push(if graphics { "console+graphics" } else { "console" }), || {
                steps.borrow_mut().push("end");
                7
            });
            assert_eq!(ended, 7);
            let expected: &[&str] = match action {
                SessionAction::Logout => &["console", "end"],
                SessionAction::Reboot | SessionAction::Shutdown => &["console+graphics", "end"],
                _ => &["end"],
            };
            assert_eq!(steps.into_inner(), expected, "{action:?}");
            assert_eq!(action.ends_session(), expected.len() == 2);
        }
    }

    #[test]
    fn ids_round_trip_and_destructiveness() {
        for a in SessionAction::ALL {
            assert_eq!(SessionAction::from_id(a.id()), Some(a));
            assert!(a.describe().contains(crate::logind::bus::SHORT) || a == SessionAction::Logout);
        }
        assert!(SessionAction::Shutdown.is_destructive());
        assert!(!SessionAction::Lock.is_destructive());
    }

    /// The session dock's Log out did nothing on MangoWM: it hung up right
    /// after sending `dispatch quit`, and MangoWM only acts on a command
    /// once it has answered. A fake MangoWM that answers late checks that
    /// the answer is awaited.
    #[test]
    fn logout_waits_for_mango_to_answer() {
        use std::io::{BufRead as _, Write as _};
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("mango.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&stream).read_line(&mut line).unwrap();
            std::thread::sleep(ANSWER_AFTER);
            (&stream).write_all(b"{\"success\":true}\n").unwrap();
            line
        });
        const ANSWER_AFTER: std::time::Duration = std::time::Duration::from_millis(100);
        let start = std::time::Instant::now();
        assert_eq!(mango_quit(&sock), Ok(()));
        assert!(start.elapsed() >= ANSWER_AFTER, "returned before MangoWM answered");
        assert_eq!(server.join().unwrap(), "dispatch quit\n");
        assert!(matches!(mango_quit(&dir.path().join("missing.sock")), Err(CompositorQuit::Unreachable(_))));
        assert_eq!(mango_reply_error(r#"{"error":"unknown dispatcher"}"#).as_deref(), Some("unknown dispatcher"));
        assert_eq!(mango_reply_error(r#"{"success":true}"#), None);
        assert_eq!(mango_reply_error(""), None);
    }

    /// Counts the logouts it was asked for.
    struct Asked(std::sync::Arc<std::sync::atomic::AtomicUsize>);
    #[zbus::interface(name = "org.kde.Shutdown")]
    impl Asked {
        #[zbus(name = "logout")]
        fn logout(&self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    struct Cosmic(Asked);
    #[zbus::interface(name = "com.system76.CosmicSession")]
    impl Cosmic {
        fn exit(&self) {
            self.0.logout();
        }
    }

    /// Under SDDM the compositor is asked to quit; one that won't is left to
    /// logind.
    #[test]
    fn sddm_sessions_end_with_their_compositor() {
        assert!(started_by_sddm("sddm") && started_by_sddm("sddm-autologin"));
        assert!(!started_by_sddm("greetd") && !started_by_sddm("login") && !started_by_sddm(""));
        let run = |script: &str| std::process::Command::new("sh").args(["-c", script]).stdout(std::process::Stdio::piped()).spawn().unwrap();
        let ready = |child: &mut std::process::Child| {
            use std::io::Read as _;
            child.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
        };
        let mut quits = run("echo; exec sleep 60");
        ready(&mut quits);
        let pid = quits.id();
        let reaped = std::thread::spawn(move || quits.wait());
        assert!(crate::runtime::block_on(end_process(pid, COMPOSITOR_QUITS_WITHIN)));
        reaped.join().unwrap().unwrap();
        let mut stays = run("trap '' TERM; echo; exec sleep 60");
        ready(&mut stays);
        assert!(!crate::runtime::block_on(end_process(stays.id(), std::time::Duration::from_millis(200))));
        stays.kill().unwrap();
        stays.wait().unwrap();
        assert!(!crate::runtime::block_on(end_process(0, COMPOSITOR_QUITS_WITHIN)) && !crate::runtime::block_on(end_process(1, COMPOSITOR_QUITS_WITHIN)));
    }

    /// Plasma and COSMIC log out themselves; ending Plasma's session through
    /// logind left SDDM on a black screen (#616), and COSMIC starts its
    /// compositor again.
    #[test]
    fn desktops_with_a_logout_of_their_own_use_it() {
        assert_eq!(DesktopLogout::named("KDE"), Some(DesktopLogout::Plasma));
        assert_eq!(DesktopLogout::named("mandara:kde"), Some(DesktopLogout::Plasma));
        assert_eq!(DesktopLogout::named("COSMIC"), Some(DesktopLogout::Cosmic));
        assert_eq!(DesktopLogout::named("niri"), None);
        assert_eq!(DesktopLogout::named(""), None);
        crate::runtime::block_on(async {
            let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
            let server = zbus::connection::Builder::async_io_unix_stream(server)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p()
                .serve_at("/Shutdown", Asked(asked.clone()))
                .unwrap()
                .serve_at("/com/system76/CosmicSession", Cosmic(Asked(asked.clone())))
                .unwrap();
            let client = zbus::connection::Builder::async_io_unix_stream(client).p2p();
            let (client, server) = futures::join!(crate::runtime::connect(client), crate::runtime::connect(server));
            let (client, _server) = (client.unwrap(), server.unwrap());
            for (n, desktop) in [DesktopLogout::Plasma, DesktopLogout::Cosmic].into_iter().enumerate() {
                desktop.ask(&client).await.unwrap();
                assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), n + 1);
            }
        });
    }

    /// Niri must get `Quit` with skip_confirmation so niri-session can stop
    /// `niri.service`; Terminate alone leaves that service running (#209).
    #[test]
    fn logout_asks_niri_to_quit_without_confirmation() {
        use std::io::{BufRead as _, Write as _};
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("niri.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&stream).read_line(&mut line).unwrap();
            (&stream).write_all(b"{\"Ok\":{\"Handled\":null}}\n").unwrap();
            line
        });
        assert_eq!(niri_quit(&sock), Ok(()));
        let sent = server.join().unwrap();
        assert!(sent.contains(r#""Quit""#) && sent.contains(r#""skip_confirmation":true"#), "{sent}");
        assert_eq!(niri_reply_error(r#"{"Err":"busy"}"#).as_deref(), Some("busy"));
        assert_eq!(niri_reply_error(r#"{"Ok":{"Handled":null}}"#), None);
    }

    /// Logs out of a Hyprland that gives `replies`, one for each call.
    /// Returns the result and the calls it got.
    fn hyprland_logout(replies: &'static [&'static str]) -> (Result<(), CompositorQuit>, Vec<String>) {
        use std::io::{Read as _, Write as _};
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("hypr.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let answer = |reply: &&str| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = vec![0u8; 64];
                let n = stream.read(&mut buf).unwrap();
                stream.write_all(reply.as_bytes()).unwrap();
                String::from_utf8_lossy(&buf[..n]).into_owned()
            };
            replies.iter().map(answer).collect()
        });
        let result = hyprland_exit(&sock);
        (result, server.join().unwrap())
    }

    #[test]
    fn logout_asks_hyprland_to_exit_in_lua() {
        assert_eq!(hyprland_logout(&["ok"]), (Ok(()), vec!["dispatch hl.dsp.exit()".to_string()]));
    }

    #[test]
    fn logout_falls_back_to_the_hyprlang_exit() {
        let (result, calls) = hyprland_logout(&["Invalid dispatcher", "ok"]);
        assert_eq!(result, Ok(()));
        assert_eq!(calls, ["dispatch hl.dsp.exit()", "dispatch exit"]);
    }

    #[test]
    fn a_lua_error_at_logout_is_reported_as_it_is() {
        let (result, calls) = hyprland_logout(&["error: busy"]);
        assert_eq!(result, Err(CompositorQuit::Refused { call: "hyprland dispatch hl.dsp.exit()".into(), error: "error: busy".into() }));
        assert_eq!(calls.len(), 1);
    }

    #[test]
    fn logout_does_not_treat_a_silent_sway_socket_as_success() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("sway.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            // Accept the exit payload, then keep the socket open until the
            // client has finished — a sleep alone can close early and make
            // sway_exit see a disconnect (Ok) instead of a read timeout.
            let mut buf = [0u8; 64];
            let _ = std::io::Read::read(&mut &stream, &mut buf);
            let _ = release_rx.recv();
            drop(stream);
        });
        let result = sway_exit(&sock);
        let _ = release_tx.send(());
        server.join().unwrap();
        assert!(matches!(result, Err(CompositorQuit::Unreachable(_))), "{result:?}");
    }

    #[test]
    fn compositor_quit_prefers_niri_over_logind_when_socket_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("niri.sock");
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            use std::io::{BufRead as _, Write as _};
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&stream).read_line(&mut line).unwrap();
            (&stream).write_all(b"{\"Ok\":{\"Handled\":null}}\n").unwrap();
            line
        });
        let sock_os = sock.as_os_str().to_owned();
        let env = |key: &str| match key {
            "NIRI_SOCKET" => Some(sock_os.clone()),
            _ => None,
        };
        assert_eq!(compositor_quit_with(env), Ok("niri Action::Quit"));
        assert!(server.join().unwrap().contains("Quit"));
    }

    #[test]
    fn compositor_quit_skips_a_stale_mango_socket_and_tries_niri() {
        let dir = tempfile::tempdir().unwrap();
        let niri = dir.path().join("niri.sock");
        let listener = std::os::unix::net::UnixListener::bind(&niri).unwrap();
        let server = std::thread::spawn(move || {
            use std::io::{BufRead as _, Write as _};
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&stream).read_line(&mut line).unwrap();
            (&stream).write_all(b"{\"Ok\":{\"Handled\":null}}\n").unwrap();
            line
        });
        let stale = dir.path().join("missing-mango.sock");
        let niri_os = niri.as_os_str().to_owned();
        let stale_os = stale.as_os_str().to_owned();
        let env = |key: &str| match key {
            "MANGO_INSTANCE_SIGNATURE" => Some(stale_os.clone()),
            "NIRI_SOCKET" => Some(niri_os.clone()),
            _ => None,
        };
        assert_eq!(compositor_quit_with(env), Ok("niri Action::Quit"));
        assert!(server.join().unwrap().contains("Quit"));
    }

    #[test]
    fn web_addresses_open_in_the_browser_chosen() {
        assert_eq!(browser_argv("https://x.org", "firefox --new-tab"), Some(vec!["firefox".into(), "--new-tab".into(), "https://x.org".into()]));
        assert_eq!(browser_argv("https://x.org", "\"/opt/My Browser/run\" -n"), Some(vec!["/opt/My Browser/run".into(), "-n".into(), "https://x.org".into()]));
        assert_eq!(browser_argv("mailto:a@b.org", "firefox"), None);
        assert_eq!(browser_argv("https://x.org", ""), None);
    }

    #[test]
    fn files_and_folders_open_as_the_shell_opens_them() {
        let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = opened.clone();
        set_openers("", std::sync::Arc::new(move |path| {
            seen.lock().unwrap().push(path.to_path_buf());
            Err("no app".into())
        }));
        // A folder with a space arrives percent-encoded (drives).
        assert_eq!(open_uri("file:///run/media/u/My%20Disk"), Err("no app".into()));
        assert_eq!(*opened.lock().unwrap(), [std::path::PathBuf::from("/run/media/u/My Disk")]);
    }
}
