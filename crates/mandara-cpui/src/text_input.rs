//! `zwp_text_input_v3` bridge for Fcitx5.
//!
//! CPUI's `Input::preedit`/`Input::text` is filled from the events the compositor
//! forwards from the active input method. The bridge owns its own Wayland
//! connection so it can bind the seat independently of the layer surface.

use anyhow::{Context as _, Result};
use cpui::KeyCode;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_v3,
};

/// The live composition, including the byte range CPUI should underline.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Composition {
    pub text: String,
    pub cursor_begin: i32,
    pub cursor_end: i32,
}

/// Which CPUI surface owns text-input-v3 focus right now.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ImeTarget {
    /// No surface: the launcher is mapped but its query is not focused. The
    /// bar underneath must not silently consume its input.
    #[default]
    None,
    Bar,
    Launcher,
}

impl ImeTarget {
    /// The mapped launcher owns IME only while its query has focus. While it is
    /// mapped without focus, neither surface accepts text.
    pub fn for_launcher(launcher_open: bool, query_focused: bool) -> Self {
        match (launcher_open, query_focused) {
            (false, _) => Self::Bar,
            (true, true) => Self::Launcher,
            (true, false) => Self::None,
        }
    }
}

fn composition_cursor(composition: &Composition) -> Option<(usize, usize)> {
    (composition.cursor_begin >= 0 && composition.cursor_end >= composition.cursor_begin).then_some(
        (
            composition.cursor_begin as usize,
            composition.cursor_end as usize,
        ),
    )
}

/// Applies one IME update to exactly one surface's CPUI input. Returns true if
/// the destination input changed, so the caller can request a frame.
pub fn route_ime(
    target: ImeTarget,
    commit: Option<&str>,
    composition: &Composition,
    bar: Option<&mut cpui::Input>,
    launcher: Option<&mut cpui::Input>,
) -> bool {
    let input = match target {
        ImeTarget::Bar => bar,
        ImeTarget::Launcher => launcher,
        ImeTarget::None => None,
    };
    let Some(input) = input else {
        return false;
    };
    let mut changed = false;
    if let Some(text) = commit.filter(|text| !text.is_empty()) {
        input.text.push_str(text);
        changed = true;
    }
    if target == ImeTarget::Launcher {
        // The query owns its composition: replace it so a finished one leaves
        // no stale underline behind.
        if input.preedit != composition.text {
            input.preedit = composition.text.clone();
            changed = true;
        }
        input.preedit_cursor = composition_cursor(composition);
    } else if !composition.text.is_empty() {
        // The bar keeps its existing behaviour: forward a non-empty preedit.
        input.preedit = composition.text.clone();
        input.preedit_cursor = composition_cursor(composition);
        changed = true;
    }
    changed
}

/// Drops queued text and composition from one CPUI input, e.g. when a layer
/// that owned IME closes.
pub fn clear_ime_input(input: &mut cpui::Input) {
    input.text.clear();
    input.preedit.clear();
    input.preedit_cursor = None;
}

struct State {
    text_input: Option<zwp_text_input_v3::ZwpTextInputV3>,
    composition: Composition,
    commit: Option<String>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _state: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _state: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for State {
    fn event(
        _state: &mut Self,
        _: &zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        _: zwp_text_input_manager_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for State {
    fn event(
        state: &mut Self,
        _: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                state.composition = Composition {
                    text: text.unwrap_or_default(),
                    cursor_begin,
                    cursor_end,
                };
            }
            zwp_text_input_v3::Event::CommitString { text } => state.commit = text,
            zwp_text_input_v3::Event::DeleteSurroundingText { .. } => {
                // CPUI owns the text buffer and applies deletes itself.
            }
            _ => {}
        }
    }
}

/// Client side of the input-method protocol.
pub struct TextInput {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
}

impl TextInput {
    /// Connects and binds the first seat that advertises text input v3.
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().context("connecting to Wayland")?;
        let (globals, queue) = registry_queue_init::<State>(&conn).context("Wayland globals")?;
        let qh = queue.handle();
        let manager: zwp_text_input_manager_v3::ZwpTextInputManagerV3 = globals
            .bind(&qh, 1..=1, ())
            .context("zwp_text_input_manager_v3")?;
        let seat = globals
            .contents()
            .with_list(|list| {
                list.iter().find(|g| g.interface == "wl_seat").map(|g| {
                    globals.registry().bind::<wl_seat::WlSeat, _, _>(
                        g.name,
                        g.version.min(7),
                        &qh,
                        (),
                    )
                })
            })
            .context("no wl_seat")?;
        let text_input = manager.get_text_input(&seat, &qh, ());
        Ok(Self {
            conn,
            queue,
            state: State {
                text_input: Some(text_input),
                composition: Composition::default(),
                commit: None,
            },
        })
    }

    fn with_input(&mut self, apply: impl FnOnce(&zwp_text_input_v3::ZwpTextInputV3)) {
        if let Some(input) = self.state.text_input.as_ref() {
            apply(input);
            input.commit();
            let _ = self.conn.flush();
        }
    }

    /// Called when a CPUI `TextInput` gains focus.
    pub fn enable(&mut self) {
        self.with_input(|input| input.enable());
    }

    /// Called when a CPUI `TextInput` loses focus. Any commit or composition
    /// already delivered but not yet consumed is discarded, so closing the
    /// launcher cannot leak its last IME event into the bar.
    pub fn disable(&mut self) {
        self.with_input(|input| input.disable());
        self.state.composition = Composition::default();
        self.state.commit = None;
    }

    /// Positions Fcitx5's candidate window, in surface-local logical pixels.
    pub fn set_cursor_rectangle(&mut self, x: i32, y: i32, width: i32, height: i32) {
        self.with_input(|input| input.set_cursor_rectangle(x, y, width, height));
    }

    /// The current preedit, including the underlined byte range.
    pub fn composition(&self) -> &Composition {
        &self.state.composition
    }

    /// A committed string, once, if Fcitx5 produced one since the last call.
    pub fn take_commit(&mut self) -> Option<String> {
        self.state.commit.take()
    }

    /// Dispatches pending input-method events; no waiting or polling.
    pub fn dispatch(&mut self) -> Result<()> {
        self.queue
            .dispatch_pending(&mut self.state)
            .context("text input dispatch")?;
        self.conn.flush().context("text input flush")?;
        Ok(())
    }
}

/// Maps an X11/XKB keysym to CPUI's short-cut key, using the same xkbcommon
/// conversion libxkbcommon itself uses for UTF-8.
pub fn keysym_to_keycode(raw: u32) -> Option<KeyCode> {
    let text = xkbcommon::xkb::keysym_to_utf8(xkbcommon::xkb::Keysym::new(raw));
    let mut chars = text.chars();
    let first = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    Some(KeyCode::Char(if first.is_ascii_uppercase() {
        first.to_ascii_lowercase()
    } else {
        first
    }))
}

/// Maps a Smithay key event's UTF-8 interpretation to a CPUI key.
pub fn key_event_to_keycode(
    event: &smithay_client_toolkit::seat::keyboard::KeyEvent,
) -> Option<KeyCode> {
    event
        .utf8
        .as_deref()
        .and_then(|s| s.chars().next())
        .map(KeyCode::Char)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_keysyms_map_to_lowercase_characters() {
        assert_eq!(keysym_to_keycode(0x61), Some(KeyCode::Char('a')));
        assert_eq!(keysym_to_keycode(0x41), Some(KeyCode::Char('a')));
    }

    #[test]
    fn ime_target_follows_launcher_open_and_focus_lifecycle() {
        let mut open = false;
        let mut focused = false;
        assert_eq!(ImeTarget::for_launcher(open, focused), ImeTarget::Bar);

        open = true;
        assert_eq!(ImeTarget::for_launcher(open, focused), ImeTarget::None);
        focused = true;
        assert_eq!(ImeTarget::for_launcher(open, focused), ImeTarget::Launcher);
        focused = false;
        assert_eq!(ImeTarget::for_launcher(open, focused), ImeTarget::None);
        open = false;
        assert_eq!(ImeTarget::for_launcher(open, focused), ImeTarget::Bar);
    }

    #[test]
    fn committed_text_reaches_only_the_focused_surface() {
        let mut bar = cpui::Input::default();
        let mut launcher = cpui::Input::default();
        let composition = Composition::default();

        route_ime(
            ImeTarget::Launcher,
            Some("term"),
            &composition,
            Some(&mut bar),
            Some(&mut launcher),
        );
        assert_eq!(launcher.text, "term");
        assert!(bar.text.is_empty());

        route_ime(
            ImeTarget::Bar,
            Some("files"),
            &composition,
            Some(&mut bar),
            Some(&mut launcher),
        );
        assert_eq!(bar.text, "files");
        assert_eq!(launcher.text, "term");

        route_ime(
            ImeTarget::None,
            Some("ignored"),
            &composition,
            Some(&mut bar),
            Some(&mut launcher),
        );
        assert_eq!(bar.text, "files");
        assert_eq!(launcher.text, "term");
    }

    #[test]
    fn preedit_is_routed_to_the_launcher_and_dropped_when_cleared() {
        let mut bar = cpui::Input::default();
        let mut launcher = cpui::Input::default();
        let composition = Composition {
            text: "にほん".into(),
            cursor_begin: 0,
            cursor_end: 3,
        };

        route_ime(
            ImeTarget::Launcher,
            Some("nihon"),
            &composition,
            Some(&mut bar),
            Some(&mut launcher),
        );
        assert_eq!(launcher.text, "nihon");
        assert_eq!(launcher.preedit, "にほん");
        assert_eq!(launcher.preedit_cursor, Some((0, 3)));
        assert!(bar.preedit.is_empty());

        clear_ime_input(&mut launcher);
        clear_ime_input(&mut bar);
        assert!(launcher.text.is_empty());
        assert!(launcher.preedit.is_empty());
        assert_eq!(launcher.preedit_cursor, None);
    }
}
