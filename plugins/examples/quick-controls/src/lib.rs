//! Example Mandara plugin (Rust → WebAssembly component) that controls the
//! shell: a volume slider for any bar, and a panel with the volume, the night
//! light, do not disturb and a restart button.
//!
//! It shows the four things such a plugin needs (PLUGINS.md, "Controlling the
//! shell"):
//!
//! * one `shell.control:<area>` permission for each part of the shell, and a
//!   view that holds up with any of them missing;
//! * `subscribe`, so it always shows what is true now, without a timer;
//! * `run`, at once for a slider or a switch;
//! * a command Mandara asks the person about first (`session do reboot`).
//!
//! Build with `cargo build --release --target wasm32-wasip2`, then copy the
//! `.wasm` next to `plugin.toml` as `plugin.wasm` (with `locales/`) in
//! `~/.local/share/mandara/plugins-dev/quick-controls/`.
//!
//! Building your own from this? Meet PLUGINS.md's "Design and quality
//! standard" (mandatory for AI agents).

mod json;
mod tree;

use std::cell::RefCell;

wit_bindgen::generate!({ world: "plugin", path: "../../../crates/mandara-plugins/wit" });

use mandara::plugin::types::Tone;
use mandara::plugin::ui::{self, Kind as K, Surface, Value};
use mandara::plugin::{broker, host};

use tree::Tree;

/// What this plugin uses; an older Mandara without one of them says so
/// instead of loading it.
const FEATURES: &[&str] = &["ui.layout", "ui.toggle", "ui.slider", "ui.item-panel", "ui.bar", "broker", "shell.control"];

const SOUND: &str = "shell.control:audio";
const DISPLAY: &str = "shell.control:display";
const NOTIFICATIONS: &str = "shell.control:notifications";
const SESSION: &str = "shell.control:session";

/// The answer when the person refuses a command Mandara asked them about.
const SAID_NO: &str = "the person said no";

/// What it follows: the permission and the command whose answer it shows.
const FOLLOWED: [(&str, &[&str]); 3] = [(SOUND, &["audio", "status"]), (DISPLAY, &["nightlight", "status"]), (NOTIFICATIONS, &["notifications", "status"])];

/// Sizes and spacing (logical px) on Mandara's 4 px rhythm.
const BAR_ICON_PX: f32 = 15.0;
const ICON_PX: f32 = 16.0;
const EMPTY_ICON_PX: f32 = 28.0;
const TITLE_PX: f32 = 15.0;
const CAPTION_PX: f32 = 12.0;
const PERCENT_W_PX: f32 = 40.0;
const TIGHT_GAP: f32 = 6.0;
const ROW_GAP: f32 = 12.0;
const SECTION_GAP: f32 = 16.0;
/// How much one step of the wheel changes the volume, in percent.
const WHEEL_STEP: f32 = 5.0;
/// How often a state that can't be followed is asked for again.
const MAX_TRIES: u8 = 3;
const FULL: f32 = 100.0;

/// Everything the views show. Numbers and switches: nothing here grows.
struct State {
    /// The subscription of each of `FOLLOWED`, while its permission lasts.
    following: [Option<u64>; FOLLOWED.len()],
    /// How often each was asked for since it last answered.
    tries: [u8; FOLLOWED.len()],
    percent: f32,
    muted: bool,
    night: bool,
    quiet: bool,
    /// The newest change that hasn't been answered yet. Until it is, the
    /// view keeps what the person chose.
    changing: Option<u64>,
    /// What the shell last said, and whether the view still has to show it.
    known: [Option<String>; FOLLOWED.len()],
    waiting: [bool; FOLLOWED.len()],
    /// The restart Mandara is asking the person about.
    restart: Option<u64>,
    /// Why the last command failed.
    problem: String,
}

thread_local! {
    static STATE: RefCell<State> = const {
        RefCell::new(State { following: [None; FOLLOWED.len()], tries: [0; FOLLOWED.len()], percent: 0.0, muted: false, night: false, quiet: false, changing: None, known: [const { None }; FOLLOWED.len()], waiting: [false; FOLLOWED.len()], restart: None, problem: String::new() })
    };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

// ── The shell ────────────────────────────────────────────────────────────

fn submit(capability: &str, operation: &str, words: &[&str]) -> Result<u64, String> {
    broker::submit(&broker::Request { capability: capability.into(), operation: operation.into(), payload: json::command(words) })
}

/// Follows each state that is allowed and not followed yet. A change of any
/// permission ends every subscription, so this looks at each render; one
/// that keeps failing is left alone until its permission comes back.
fn follow() -> Vec<String> {
    let granted = broker::granted();
    with(|s| {
        for (i, (capability, words)) in FOLLOWED.iter().enumerate() {
            let allowed = granted.iter().any(|g| g == capability);
            if !allowed {
                (s.following[i], s.tries[i]) = (None, 0);
            } else if s.following[i].is_none() && s.tries[i] < MAX_TRIES {
                s.tries[i] += 1;
                s.following[i] = submit(capability, "subscribe", words).ok();
            }
        }
    });
    granted
}

/// Runs a command that changes something at once.
fn change(capability: &str, words: &[&str]) {
    let sent = submit(capability, "run", words);
    with(|s| match sent {
        Ok(id) => {
            s.changing = Some(id);
            s.problem.clear();
        }
        Err(why) => {
            s.problem = why;
            put_back(s);
        }
    });
}

/// A change didn't happen: show what the shell last said again, once
/// nothing newer is on its way.
fn put_back(s: &mut State) {
    s.waiting = [true; FOLLOWED.len()];
    settle(s);
}

fn settle(s: &mut State) {
    if s.changing.is_some() {
        return;
    }
    for followed in 0..FOLLOWED.len() {
        if std::mem::take(&mut s.waiting[followed])
            && let Some(state) = s.known[followed].take()
        {
            update(s, followed, &state);
            s.known[followed] = Some(state);
        }
    }
}

fn set_volume(percent: f32) {
    let percent = percent.clamp(0.0, FULL).round();
    with(|s| s.percent = percent);
    // Every step of a drag may be sent: a newer one replaces the ones that
    // still wait, so the last always lands.
    change(SOUND, &["audio", "volume", "set", &percent.to_string()]);
}

fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// A new state from the shell.
fn update(s: &mut State, followed: usize, state: &str) {
    match FOLLOWED[followed].0 {
        SOUND => {
            let output = json::after(state, "output").unwrap_or_default();
            s.percent = json::number(output, "volume").map_or(s.percent, |v| (v * FULL).round());
            s.muted = json::is_true(output, "muted");
        }
        DISPLAY => s.night = json::is_true(state, "enabled"),
        _ => s.quiet = json::is_true(state, "dnd"),
    }
}

fn answered(reply: ui::Reply) {
    with(|s| {
        if let Some(followed) = s.following.iter().position(|id| *id == Some(reply.id)) {
            match reply.outcome {
                Ok(state) => {
                    s.tries[followed] = 0;
                    s.known[followed] = Some(state);
                    s.waiting[followed] = true;
                    settle(s);
                }
                Err(_) => s.following[followed] = None,
            }
            return;
        }
        if s.changing == Some(reply.id) {
            s.changing = None;
            settle(s);
        }
        if s.restart == Some(reply.id) {
            s.restart = None;
        }
        // Saying no to the restart is an answer, not a problem.
        if let Err(why) = reply.outcome
            && why != SAID_NO
        {
            s.problem = why;
            put_back(s);
        }
    });
}

// ── Views ────────────────────────────────────────────────────────────────

fn speaker() -> &'static str {
    match with(|s| (s.muted, s.percent)) {
        (true, _) => "volume-mute",
        (_, p) if p <= 0.0 => "volume-off",
        (_, p) if p < FULL / 2.0 => "volume-low",
        _ => "volume-high",
    }
}

/// The speaker: a click mutes, and never opens the panel.
fn mute_button(t: &mut Tree, size: f32) -> u32 {
    let icon = t.add(K::Icon, speaker());
    let muted = with(|s| s.muted);
    t.tone(icon, if muted { Tone::Muted } else { Tone::Accent });
    let n = t.node(icon);
    n.id = "mute".into();
    n.action = "mute".into();
    n.hint = host::translate("Mute or unmute");
    n.style.size = size;
    t.gesture(icon, "panel", "none");
    icon
}

fn volume_slider(t: &mut Tree) -> u32 {
    let percent = with(|s| s.percent);
    let slider = t.add(K::Slider, "");
    let n = t.node(slider);
    n.id = "volume".into();
    n.action = "volume".into();
    n.hint = host::translate("Volume");
    (n.min, n.max, n.step, n.value) = (0.0, FULL, 1.0, percent);
    slider
}

/// The bar item: the speaker and the volume, upright on a side bar. The
/// wheel anywhere on it changes the volume.
fn bar(context: &ui::Context, granted: &[String]) -> ui::View {
    let mut t = Tree::default();
    let root = if granted.iter().any(|g| g == SOUND) {
        let speaker = mute_button(&mut t, BAR_ICON_PX);
        let slider = volume_slider(&mut t);
        let item = if context.instance == "vertical" { t.column(TIGHT_GAP, &[slider, speaker]) } else { t.row(TIGHT_GAP, &[speaker, slider]) };
        t.node(item).style.align = ui::Align::Center;
        t.node(item).id = "item".into();
        t.gesture(item, "scroll", "wheel");
        item
    } else {
        let icon = t.add(K::Icon, "volume-off");
        t.tone(icon, Tone::Muted);
        t.node(icon).style.size = BAR_ICON_PX;
        icon
    };
    t.view(root, "")
}

fn switch(t: &mut Tree, id: &str, label: &str, on: bool) -> u32 {
    let toggle = t.add(K::Toggle, label);
    let n = t.node(toggle);
    n.id = id.into();
    n.action = id.into();
    n.value = if on { 1.0 } else { 0.0 };
    toggle
}

/// The panel and the sidebar card: a group for each thing it may control.
fn panel(granted: &[String]) -> ui::View {
    let mut t = Tree::default();
    let may = |capability: &str| granted.iter().any(|g| g == capability);
    let (percent, night, quiet, asking, problem) = with(|s| (s.percent, s.night, s.quiet, s.restart.is_some(), s.problem.clone()));
    let mut sections = Vec::new();
    if may(SOUND) {
        let speaker = mute_button(&mut t, ICON_PX);
        let slider = volume_slider(&mut t);
        t.grow(slider);
        let value = t.text(&format!("{percent:.0}%"), 0.0);
        t.tone(value, Tone::Muted);
        t.node(value).style.width = PERCENT_W_PX;
        let row = t.row(ROW_GAP, &[speaker, slider, value]);
        t.grow(row);
        sections.push(t.group(&[row]));
    }
    let mut switches = Vec::new();
    if may(DISPLAY) {
        switches.push(switch(&mut t, "night", "Night light", night));
    }
    if may(NOTIFICATIONS) {
        switches.push(switch(&mut t, "quiet", "Do not disturb", quiet));
    }
    if !switches.is_empty() {
        sections.push(t.group(&switches));
    }
    if may(SESSION) {
        let label = t.text(&host::translate("Restart this computer"), 0.0);
        t.grow(label);
        let button = t.add(K::Button, "Restart…");
        let n = t.node(button);
        n.id = "restart".into();
        n.action = "restart".into();
        n.disabled = asking;
        let row = t.row(ROW_GAP, &[label, button]);
        t.grow(row);
        sections.push(t.group(&[row]));
    }
    if sections.is_empty() {
        sections.push(empty(&mut t));
    } else if !problem.is_empty() {
        let note = t.text(&problem, CAPTION_PX);
        t.tone(note, Tone::Error);
        sections.push(note);
    }
    let root = t.column(SECTION_GAP, &sections);
    t.view(root, "")
}

/// Nothing is allowed yet: what to do about it.
fn empty(t: &mut Tree) -> u32 {
    let icon = t.add(K::Icon, "volume-off");
    t.tone(icon, Tone::Muted);
    t.node(icon).style.size = EMPTY_ICON_PX;
    let title = t.text(&host::translate("Nothing to control yet"), TITLE_PX);
    t.node(title).style.bold = true;
    let how = t.text(&host::translate("Allow it in Studio → Plugins → Quick controls → Permissions."), CAPTION_PX);
    t.tone(how, Tone::Muted);
    t.column(TIGHT_GAP, &[icon, title, how])
}

// ── Events ───────────────────────────────────────────────────────────────

struct Plugin;

impl Guest for Plugin {
    fn negotiate(_host: HostInfo) -> Vec<String> {
        FEATURES.iter().map(|f| (*f).to_string()).collect()
    }

    fn init() -> Result<(), String> {
        Ok(())
    }

    /// Nothing to poll: the states arrive when they change.
    fn refresh_ms() -> u32 {
        0
    }

    fn render(_theme: Palette, context: ui::Context) -> Option<ui::View> {
        let granted = follow();
        match context.surface {
            Surface::Bar => Some(bar(&context, &granted)),
            Surface::Panel | Surface::Sidebar => Some(panel(&granted)),
            _ => None,
        }
    }

    fn on_event(event: ui::Event) {
        match (event.action.as_str(), event.value) {
            (_, Value::Replies(replies)) => replies.into_iter().for_each(answered),
            ("volume", Value::Number(percent)) => set_volume(percent),
            ("wheel", Value::Number(steps)) => set_volume(with(|s| s.percent) + steps * WHEEL_STEP),
            ("mute", Value::Activate) => {
                with(|s| s.muted = !s.muted);
                change(SOUND, &["audio", "mute"]);
            }
            ("night", Value::Checked(on)) => {
                with(|s| s.night = on);
                change(DISPLAY, &["nightlight", on_off(on)]);
            }
            ("quiet", Value::Checked(on)) => {
                with(|s| s.quiet = on);
                change(NOTIFICATIONS, &["notifications", "dnd", on_off(on)]);
            }
            // Mandara shows the person this very command and runs it only if
            // they allow it.
            ("restart", Value::Activate) => match submit(SESSION, "run", &["session", "do", "reboot", "confirm"]) {
                Ok(id) => with(|s| s.restart = Some(id)),
                Err(why) => with(|s| s.problem = why),
            },
            _ => {}
        }
    }

    fn launcher_query(_provider: String, _query: String, _limit: u32) -> Vec<ui::Hit> {
        Vec::new()
    }

    fn on_call(_caller: String, operation: String, _payload: String) -> Result<String, String> {
        Err(format!("no operation {operation}"))
    }
}

export!(Plugin);
