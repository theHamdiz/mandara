//! Zoolander driver: its control socket,
//! `$XDG_RUNTIME_DIR/zoolander-<display>.sock`
//! (<https://docs.otter-shell.org/zoolander/ipc/zoolanderctl.md>).
//!
//! * The server greets with `ZLCTL 1`; then one line is one command and its
//!   answer is `OK …` or `ERR …`. `watch` answers `OK watch`, one JSON
//!   snapshot of everything, and a JSON line per event from then on.
//! * An event that carries the whole window (a title, an app id, urgency) is
//!   applied as it is. Everything else moves windows or workspaces about, so
//!   a burst of it is answered with one fresh snapshot: Zoolander has no
//!   event for a scratchpad that was put away, nor for the windows a new one
//!   pushed aside.
//! * A workspace is a name on one monitor, and two monitors may each have a
//!   `1`. Its number is what the bar shows and asks for; a workspace with
//!   another name gets an id from it, as Sway's do.
//! * Zoolander's settings are the person's own Lua program: Mandara writes
//!   nothing there
//!   ([`mandara_config::compositor::Target::self_configured`]).

mod state;
#[cfg(test)]
mod tests;

use std::ffi::OsStr;
use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::Value;

use crate::backend::CompositorBackend;
use crate::model::{ClientInfo, CompositorEvent, CompositorKind, LiveBind, MonitorInfo, NavigationModel};
use crate::stream::{Backoff, Burst, Dedup, Inbox, Next, SkipLog};
use state::{Change, State};

/// The first line of every connection, up to the protocol's version.
const GREETING: &str = "ZLCTL ";
/// The longest command line Zoolander reads, its newline included.
const MAX_COMMAND: usize = 2048;
/// Between the fields and the entries of a list that `eval` returns as one
/// string (it turns line breaks into spaces).
const FIELD: char = '\u{1f}';
const ENTRY: char = '\u{1e}';

/// The control socket of the Wayland display `display` (a name, or a path
/// whose last part names it).
pub fn socket_path(runtime: &Path, display: &OsStr) -> Option<PathBuf> {
    let name = Path::new(display).file_name()?.to_str()?;
    Some(runtime.join(format!("zoolander-{name}.sock")))
}

/// This session's control socket, when there is one.
fn session_socket() -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    socket_path(&runtime, &std::env::var_os("WAYLAND_DISPLAY")?).filter(|socket| socket.exists())
}

/// Whether Zoolander serves this Wayland display: it exports no variable of
/// its own, but its socket is named after the display.
pub fn present() -> bool {
    session_socket().is_some_and(|socket| UnixStream::connect(socket).is_ok())
}

/// `text` as a Lua string literal that can't end early, whatever it holds.
fn lua_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for b in text.bytes() {
        match b {
            b'"' | b'\\' => {
                out.push('\\');
                out.push(b as char);
            }
            0x20..=0x7e => out.push(b as char),
            // Lua's decimal escape, in bytes: any name in any script.
            _ => out.push_str(&format!("\\{b:03}")),
        }
    }
    out.push('"');
    out
}

pub struct ZoolanderDriver {
    socket: PathBuf,
}

impl ZoolanderDriver {
    pub fn from_env() -> Option<Self> {
        session_socket().map(Self::new)
    }

    pub fn new(socket: PathBuf) -> Self {
        Self { socket }
    }

    /// Connects, sends `command` and returns the text after `OK`, with the
    /// connection for whatever follows it.
    fn open(&self, command: &str) -> Result<(String, Inbox)> {
        if command.len() >= MAX_COMMAND || command.contains(['\n', '\r', '\0']) {
            bail!("zoolander: not one command line: {command:?}");
        }
        let mut stream = UnixStream::connect(&self.socket).with_context(|| format!("connecting {}", self.socket.display()))?;
        stream.set_write_timeout(Some(crate::REQUEST_TIMEOUT))?;
        stream.write_all(format!("{command}\n").as_bytes())?;
        let mut inbox = Inbox::new(stream);
        let greeting = answer(&mut inbox)?;
        if !greeting.starts_with(GREETING) {
            bail!("zoolander: unexpected greeting {greeting:?}");
        }
        let reply = answer(&mut inbox)?;
        match reply.split_once(' ').unwrap_or((reply.as_str(), "")) {
            ("OK", text) => Ok((text.to_string(), inbox)),
            ("ERR", text) => bail!("zoolander: {text}"),
            _ => bail!("zoolander: unexpected answer {reply:?}"),
        }
    }

    /// Everything the shell shows, as it is now.
    fn state(&self) -> Result<State> {
        // The snapshot comes whatever is asked for; `config_reloaded` is
        // the event least likely to follow it before the socket closes.
        let (_, mut inbox) = self.open("watch config_reloaded")?;
        State::from_snapshot(&serde_json::from_str(&answer(&mut inbox)?)?)
    }

    /// Runs an action that says whether it did anything.
    fn act(&self, command: &str) -> Result<()> {
        match self.open(command)?.0.as_str() {
            "false" => bail!("zoolander: nothing to do for {command:?}"),
            _ => Ok(()),
        }
    }

    /// One subscription's worth of events; `true` when the receiver is gone.
    fn follow(&self, tx: &async_channel::Sender<CompositorEvent>, dedup: &mut Dedup) -> Result<bool> {
        let (_, mut inbox) = self.open("watch")?;
        let mut state = State::from_snapshot(&serde_json::from_str(&answer(&mut inbox)?)?)?;
        if !dedup.send(tx, state.events()) {
            return Ok(true);
        }
        let mut skipped = SkipLog::default();
        loop {
            let first = match inbox.line(None)? {
                Next::Item(line) => line,
                Next::Idle => continue,
                Next::Closed => return Ok(false),
            };
            let mut change = Change::None;
            let mut note = |line: String| match serde_json::from_str::<Value>(&line).map_err(anyhow::Error::from).and_then(|event| state.apply(&event)) {
                Ok(more) => change = change.max(more),
                Err(err) => skipped.skip("zoolander event", &err),
            };
            note(first);
            let open = inbox.burst_lines(Burst::EVENTS, note)?;
            if change == Change::Everything {
                state = self.state()?;
            }
            if change != Change::None && !dedup.send(tx, state.events()) {
                return Ok(true);
            }
            if !open {
                return Ok(false);
            }
        }
    }
}

/// The next line of an answer; a silent or closed connection is an error.
fn answer(inbox: &mut Inbox) -> Result<String> {
    match inbox.line(Some(crate::REQUEST_TIMEOUT))? {
        Next::Item(line) => Ok(line),
        Next::Idle => bail!("{}", mandara_i18n::t("The compositor did not respond in time")),
        Next::Closed => bail!("zoolander: the socket closed before the answer"),
    }
}

/// The Lua that lists the config's shortcuts as one string.
const LIST_BINDS: &str = r#"local o={} for _,b in ipairs(zl.bindings()) do if b.kind=="key" then o[#o+1]=b.mods.."\31"..b.key.."\31"..b.description end end return table.concat(o,"\30")"#;

/// What [`LIST_BINDS`] returned.
fn parse_binds(text: &str) -> Vec<LiveBind> {
    text.split(ENTRY)
        .filter_map(|entry| {
            let mut fields = entry.splitn(3, FIELD);
            let (mods, key, description) = (fields.next()?, fields.next()?, fields.next()?);
            Some(LiveBind { chord: mandara_config::keybinds::normalize(&format!("{mods}+{key}"))?, description: description.trim().to_string(), group: String::new() })
        })
        .collect()
}

impl CompositorBackend for ZoolanderDriver {
    fn kind(&self) -> CompositorKind {
        CompositorKind::Zoolander
    }

    fn subscribe_events(&self) -> async_channel::Receiver<CompositorEvent> {
        let (tx, rx) = async_channel::bounded(crate::EVENT_QUEUE);
        let driver = Self::new(self.socket.clone());
        let _ = std::thread::Builder::new().name("zoolander-events".into()).spawn(move || {
            let mut backoff = Backoff::new(crate::RECONNECT_DELAY);
            let mut dedup = Dedup::default();
            loop {
                let began = Instant::now();
                match driver.follow(&tx, &mut dedup) {
                    Ok(true) => return,
                    Ok(false) => {}
                    Err(err) => tracing::debug!("zoolander event stream ended: {err:#}"),
                }
                if tx.is_closed() {
                    return;
                }
                std::thread::sleep(backoff.after(began.elapsed()));
            }
        });
        rx
    }

    fn get_navigation_state(&self) -> Result<Vec<(String, NavigationModel)>> {
        Ok(self.state()?.navigation())
    }

    fn get_active_client(&self) -> Result<Option<ClientInfo>> {
        Ok(self.state()?.focused())
    }

    fn get_all_clients(&self) -> Result<Vec<ClientInfo>> {
        Ok(self.state()?.clients())
    }

    fn get_monitors(&self) -> Result<Vec<MonitorInfo>> {
        Ok(self.state()?.monitors())
    }

    fn select_primary(&self, monitor: &str, id: u32) -> Result<()> {
        let state = self.state()?;
        let name = state.workspace_name(monitor, id).ok_or_else(|| anyhow!("zoolander: no workspace {id} on {monitor:?}"))?;
        if monitor.is_empty() {
            self.act(&format!("action workspace {name}"))
        } else {
            // Both monitors may have a workspace of this name.
            self.act(&format!("action workspace_on_monitor {monitor} {name}"))
        }
    }

    fn toggle_secondary(&self, monitor: &str, id: u32) -> Result<()> {
        // One workspace shows at a time: a switch, as on Niri and Hyprland.
        self.select_primary(monitor, id)
    }

    fn move_client_to(&self, client_id: Option<u64>, id: u32) -> Result<()> {
        let state = self.state()?;
        let window = match client_id {
            Some(address) => state.window(address).context("zoolander: no such window")?,
            None => state.focused_window().context("zoolander: no window has the focus")?,
        };
        let name = state.workspace_name(window.output(), id).ok_or_else(|| anyhow!("zoolander: no workspace {id}"))?;
        // Lua addresses windows by a handle of its own, in the order of the
        // snapshot. The window at that place is moved only if it is still
        // the one that was meant.
        let place = state.place(window.address).context("zoolander: no such window")? + 1;
        self.act(&format!(
            "eval local w=zl.get_windows()[{place}] return w~=nil and w.app_id=={} and w.workspace.name=={} and zl.move_window_workspace({},false,w.address)",
            lua_quote(&window.app_id),
            lua_quote(&window.workspace),
            lua_quote(&name),
        ))
    }

    fn toggle_client_tag(&self, client_id: Option<u64>, tag: u32) -> Result<()> {
        self.move_client_to(client_id, tag)
    }

    fn cycle_layout(&self, monitor: &str) -> Result<()> {
        // The action takes the focused monitor's workspace, so another
        // monitor gets the focus first: its own workspace, shown again.
        let state = self.state()?;
        if let Some(name) = state.shown_elsewhere(monitor) {
            self.act(&format!("action workspace_on_monitor {monitor} {name}"))?;
        }
        self.open("action layout layout_cycle next").map(|_| ())
    }

    fn dispatch_raw(&self, cmd: &str, args: &[&str]) -> Result<()> {
        self.open(&format!("action {cmd} {}", args.join(" "))).map(|_| ())
    }

    fn switch_keyboard_layout(&self) -> Result<()> {
        // Zoolander has no action for it: its layouts change with the
        // shortcut the person's keyboard options name.
        bail!("{}", mandara_i18n::t("Zoolander switches keyboard layouts with its own shortcut"))
    }

    fn live_binds(&self) -> Result<Vec<LiveBind>> {
        Ok(parse_binds(&self.open(&format!("eval {LIST_BINDS}"))?.0))
    }

    fn reload_config(&self) -> Result<()> {
        self.open("reload").map(|_| ())
    }
}
