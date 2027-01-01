//! Example Mandara plugin (Rust → WebAssembly component) that works with what
//! the person hands it: it reads QR codes from a part of the screen, a
//! picture file, the camera or the copied picture, and makes codes from text.
//!
//! It shows how such a plugin asks (PLUGINS.md, "What the person hands you"):
//!
//! * one permission for each source, and buttons only for those it has;
//! * each source from a click: the host freezes the screen, opens the file
//!   dialog or starts the camera, and answers when the person is done;
//! * the camera's live picture in an `image` node, which is what keeps the
//!   camera on, and a `scan` that waits for a code;
//! * a text area with a limit, a counter and an error;
//! * a picture of its own, from pixels, that can be copied and saved.
//!
//! Build with `cargo build --release --target wasm32-wasip2`, then copy the
//! `.wasm` next to `plugin.toml` as `plugin.wasm` (with `locales/`) in
//! `~/.local/share/mandara/plugins-dev/code-scanner/`.
//!
//! Building your own from this? Meet PLUGINS.md's "Design and quality
//! standard" (mandatory for AI agents).

mod tree;

use std::cell::RefCell;

wit_bindgen::generate!({ world: "plugin", path: "../../../crates/mandara-plugins/wit" });

use mandara::plugin::types::Tone;
use mandara::plugin::ui::{self, Kind as K, Surface, Value};
use mandara::plugin::{broker, host};
use serde_json::{Value as Json, json};

use tree::Tree;

/// What this plugin uses; an older Mandara without one of them says so
/// instead of loading it.
const FEATURES: &[&str] = &["ui.layout", "ui.input", "ui.choice", "ui.grid", "ui.image", "ui.text-area", "ui.validation", "ui.image-fit", "broker", "files.pick", "screen.capture", "camera", "clipboard.image", "pictures"];

/// Where a code can come from: the button's action, its icon and label, and
/// the permission it needs.
const SOURCES: [(&str, &str, &str, &str); 4] = [
    ("screen", "crop", "From the screen", "screen.capture"),
    ("file", "image", "From a picture", "files.pick"),
    ("camera", "camera", "With the camera", "camera.use"),
    ("copied", "clipboard", "The copied picture", "clipboard.image"),
];

/// Sizes and spacing (logical px) on Mandara's 4 px rhythm.
const BAR_ICON_PX: f32 = 15.0;
const ICON_PX: f32 = 15.0;
const CAPTION_PX: f32 = 12.0;
const TIGHT_GAP: f32 = 6.0;
const ROW_GAP: f32 = 8.0;
const SECTION_GAP: f32 = 16.0;
const LIVE: (f32, f32) = (328.0, 200.0);
const CODE_PX: f32 = 184.0;
const RADIUS: f32 = 12.0;
/// Longest text made into a code, in characters.
const MAX_TEXT: usize = 300;
/// White modules around a code, and the pixels of one.
const QUIET: i32 = 4;
const MODULE_PX: u32 = 8;

/// What an answer is for.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    /// A picture of the person's, with its codes.
    Codes,
    File,
    /// The codes of the chosen file.
    FileCodes,
    Camera,
    /// A code in front of the camera.
    Scan,
    /// The code of the text, as of this change of it.
    Made(u64),
    Done,
}

#[derive(Default)]
struct State {
    making: bool,
    /// What the last code says.
    found: String,
    live: bool,
    /// The text to make a code of, how often it changed, and its picture.
    wanted: String,
    change: u64,
    made: u64,
    /// Requests under way.
    asked: Vec<(u64, Want)>,
    problem: String,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

// ── The host ─────────────────────────────────────────────────────────────

fn ask(want: Want, capability: &str, operation: &str, payload: &Json) {
    let sent = broker::submit(&broker::Request { capability: capability.into(), operation: operation.into(), payload: payload.to_string() });
    with(|s| match sent {
        Ok(id) => s.asked.push((id, want)),
        Err(why) => s.problem = why,
    });
}

/// The person chose a source. Each of these opens something of the host's:
/// the plugin sees nothing until they picked.
fn read_from(source: &str) {
    with(|s| s.problem.clear());
    match source {
        "screen" => ask(Want::Codes, "screen.capture", "region", &json!({ "codes": true })),
        "file" => ask(Want::File, "files.pick", "open", &json!({ "types": ["image/png", "image/jpeg", "image/webp"] })),
        "copied" => ask(Want::Codes, "clipboard.image", "picture", &json!({ "codes": true })),
        "camera" => ask(Want::Camera, "camera.use", "start", &json!({})),
        _ => {}
    }
}

fn stop_camera() {
    with(|s| s.live = false);
    ask(Want::Done, "camera.use", "stop", &json!({}));
}

/// Shows what was read, or that there was nothing.
fn read(answer: &Json) {
    let first = answer["codes"].as_array().and_then(|c| c.first()).and_then(|c| c["text"].as_str());
    with(|s| match first {
        Some(text) => s.found = text.into(),
        None => s.problem = host::translate("No code found there."),
    });
}

fn answered(reply: ui::Reply) {
    let Some(want) = with(|s| s.asked.iter().position(|(id, _)| *id == reply.id).map(|at| s.asked.swap_remove(at).1)) else { return };
    // The text changed since.
    if matches!(want, Want::Made(change) if change != with(|s| s.change)) {
        return;
    }
    let answer: Json = match reply.outcome {
        Ok(payload) => serde_json::from_str(&payload).unwrap_or_default(),
        Err(why) => {
            with(|s| {
                // The camera ended, by itself or because the panel closed:
                // the scan that waited ends with it, which is no problem.
                if matches!(want, Want::Camera | Want::Scan) {
                    s.live = false;
                }
                if want != Want::Scan {
                    s.problem = why;
                }
            });
            return;
        }
    };
    if answer["cancelled"] == true {
        return;
    }
    match want {
        Want::Codes if answer["picture"].is_null() => with(|s| s.problem = host::translate("No picture is copied.")),
        Want::Codes | Want::FileCodes => read(&answer),
        Want::File => match answer["files"][0]["picture"].as_u64() {
            Some(picture) => ask(Want::FileCodes, "pictures", "codes", &json!({ "picture": picture })),
            None => with(|s| s.problem = host::translate("No code found there.")),
        },
        Want::Camera => {
            with(|s| s.live = true);
            // Answered as soon as a code is in front of it.
            ask(Want::Scan, "camera.use", "scan", &json!({}));
        }
        Want::Scan => {
            read(&answer);
            stop_camera();
        }
        Want::Made(_) => with(|s| s.made = answer["picture"].as_u64().unwrap_or(0)),
        Want::Done => {}
    }
}

/// Makes the code of `text`: one byte a pixel, enlarged by the host.
fn make(text: String) {
    let change = with(|s| {
        s.problem.clear();
        s.wanted.clone_from(&text);
        s.made = 0;
        s.change += 1;
        s.change
    });
    if text.is_empty() || text.chars().count() > MAX_TEXT {
        return;
    }
    let Ok(code) = qrcodegen::QrCode::encode_text(&text, qrcodegen::QrCodeEcc::Medium) else { return };
    let side = code.size() + 2 * QUIET;
    let pixels: Vec<u8> = (0..side * side).map(|i| if code.get_module(i % side - QUIET, i / side - QUIET) { 0 } else { u8::MAX }).collect();
    ask(Want::Made(change), "pictures", "make", &json!({ "width": side, "height": side, "format": "gray", "scale": MODULE_PX, "base64": base64(&pixels) }));
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for three in bytes.chunks(3) {
        let bits = three.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - three.len()));
        for at in 0..4 {
            out.push(if at <= three.len() { DIGITS[(bits >> (18 - 6 * at) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

// ── Views ────────────────────────────────────────────────────────────────

fn button(t: &mut Tree, id: &str, icon: &str, label: &str, tone: Tone) -> u32 {
    let picture = t.add(K::Icon, icon);
    t.node(picture).style.size = ICON_PX;
    let button = t.add(K::Button, label);
    t.tone(button, tone);
    let n = t.node(button);
    (n.id, n.action) = (id.into(), id.into());
    t.children(button, &[picture])
}

fn reading(t: &mut Tree, granted: &[String], found: &str, live: bool) -> Vec<u32> {
    let may = |permission: &str| granted.iter().any(|g| g == permission);
    let mut parts = Vec::new();
    if live && may("camera.use") {
        // While this is on screen the camera stays on; closing the panel
        // turns it off.
        let view = t.add(K::Image, "camera:");
        let n = t.node(view);
        n.id = "live".into();
        n.hint = host::translate("Hold a code in front of the camera");
        (n.style.width, n.style.height, n.style.radius) = (LIVE.0, LIVE.1, RADIUS);
        let hint = t.text(&host::translate("Hold a code in front of the camera"), CAPTION_PX);
        t.tone(hint, Tone::Muted);
        t.grow(hint);
        let stop = button(t, "stop", "stop", "Stop the camera", Tone::Normal);
        let row = t.row(ROW_GAP, &[hint, stop]);
        parts.push(t.column(ROW_GAP, &[view, row]));
    } else {
        let sources: Vec<u32> = SOURCES.iter().filter(|(.., permission)| may(permission)).map(|(id, icon, label, _)| button(t, id, icon, label, Tone::Normal)).collect();
        if sources.is_empty() {
            let how = t.text(&host::translate("Allow a source in Studio → Plugins → Code scanner → Permissions."), CAPTION_PX);
            t.tone(how, Tone::Muted);
            return vec![how];
        }
        let grid = t.add(K::Grid, "");
        t.node(grid).index = 2;
        t.node(grid).style.gap = ROW_GAP;
        parts.push(t.children(grid, &sources));
    }
    if !found.is_empty() {
        let text = t.add(K::Input, found);
        let n = t.node(text);
        (n.id, n.action, n.hint) = ("found".into(), "found".into(), host::translate("What the code says"));
        t.gesture(text, "lines", "2");
        t.gesture(text, "max-lines", "6");
        let mut actions = Vec::new();
        if may("clipboard.write") {
            actions.push(button(t, "copy", "copy", "Copy", Tone::Accent));
        }
        if may("open.web") && found.starts_with("https://") {
            actions.push(button(t, "open", "external", "Open", Tone::Normal));
        }
        let actions = t.row(ROW_GAP, &actions);
        parts.push(t.column(ROW_GAP, &[text, actions]));
    }
    parts
}

fn making(t: &mut Tree, granted: &[String], wanted: &str, made: u64) -> Vec<u32> {
    let text = t.add(K::Input, wanted);
    let n = t.node(text);
    (n.id, n.action, n.hint) = ("wanted".into(), "wanted".into(), host::translate("Text or a web address"));
    t.gesture(text, "lines", "3");
    t.gesture(text, "max-lines", "5");
    t.gesture(text, "limit", &MAX_TEXT.to_string());
    if wanted.chars().count() > MAX_TEXT {
        t.gesture(text, "error", &host::translate("Too long for a code that is easy to read."));
    }
    let code = t.add(K::Image, "");
    let n = t.node(code);
    (n.id, n.image, n.hint) = ("code".into(), made, host::translate(if made == 0 { "Your code appears here" } else { "The code of your text" }));
    (n.style.width, n.style.height, n.style.radius) = (CODE_PX, CODE_PX, RADIUS);
    t.gesture(code, "fit", "contain");
    let mut actions = Vec::new();
    for (id, icon, label, permission) in [("copy-picture", "copy", "Copy picture", "clipboard.write"), ("save", "download", "Save…", "files.pick")] {
        if granted.iter().any(|g| g == permission) {
            let button = button(t, id, icon, label, Tone::Normal);
            t.node(button).disabled = made == 0;
            actions.push(button);
        }
    }
    let actions = t.row(ROW_GAP, &actions);
    let shown = t.column(ROW_GAP, &[code, actions]);
    t.node(shown).style.align = ui::Align::Center;
    vec![text, shown]
}

/// The host's reasons are parts of a sentence; here they stand alone.
fn sentence(reason: &str) -> String {
    let mut letters = reason.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

/// The panel and the sidebar card.
fn panel() -> ui::View {
    let granted = broker::granted();
    let (at, found, live, wanted, made, problem) = with(|s| (s.making, s.found.clone(), s.live, s.wanted.clone(), s.made, s.problem.clone()));
    let mut t = Tree::default();
    let tabs = t.add(K::Choice, "");
    let n = t.node(tabs);
    (n.id, n.action, n.index) = ("tabs".into(), "tabs".into(), u32::from(at));
    t.gesture(tabs, "read", &host::translate("Read"));
    t.gesture(tabs, "make", &host::translate("Make"));
    let mut parts = vec![tabs];
    parts.extend(if at { making(&mut t, &granted, &wanted, made) } else { reading(&mut t, &granted, &found, live) });
    if !problem.is_empty() {
        let note = t.text(&sentence(&problem), CAPTION_PX);
        t.tone(note, Tone::Error);
        parts.push(note);
    }
    let root = t.column(SECTION_GAP, &parts);
    t.view(root, "")
}

fn bar() -> ui::View {
    let mut t = Tree::default();
    let icon = t.add(K::Icon, "text-scan");
    t.node(icon).style.size = BAR_ICON_PX;
    let item = t.row(TIGHT_GAP, &[icon]);
    t.view(item, "")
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

    /// Nothing to poll: every answer arrives when it is there.
    fn refresh_ms() -> u32 {
        0
    }

    fn render(_theme: Palette, context: ui::Context) -> Option<ui::View> {
        match context.surface {
            Surface::Bar => Some(bar()),
            Surface::Panel | Surface::Sidebar => Some(panel()),
            _ => None,
        }
    }

    fn on_event(event: ui::Event) {
        match (event.action.as_str(), event.value) {
            (_, Value::Replies(replies)) => replies.into_iter().for_each(answered),
            ("tabs", Value::Choice(tab)) => {
                if with(|s| s.live) {
                    stop_camera();
                }
                with(|s| {
                    s.making = tab == "make";
                    s.problem.clear();
                });
            }
            ("found", Value::Text(text)) => with(|s| s.found = text),
            ("wanted", Value::Text(text)) => make(text),
            ("stop", Value::Activate) => stop_camera(),
            ("copy", Value::Activate) => ask(Want::Done, "clipboard.write", "text", &json!({ "text": with(|s| s.found.clone()) })),
            ("open", Value::Activate) => ask(Want::Done, "open.web", "open", &json!({ "url": with(|s| s.found.clone()) })),
            ("copy-picture", Value::Activate) => ask(Want::Done, "clipboard.write", "picture", &json!({ "picture": with(|s| s.made) })),
            ("save", Value::Activate) => ask(Want::Done, "files.pick", "save", &json!({ "name": "code.png", "picture": with(|s| s.made) })),
            (source, Value::Activate) => read_from(source),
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
