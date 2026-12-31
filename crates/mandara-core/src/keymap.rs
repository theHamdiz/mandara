//! The keyboard layouts of the compositor's keymap, by name. Every
//! compositor sends its keymap to every client, so this needs no request of
//! its own per compositor.

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_keyboard, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use xkbcommon::xkb;

/// Round trips until the keymap is here: the seat says it has a keyboard,
/// and the keyboard asked for sends the keymap.
const ROUNDS: usize = 3;

#[derive(Default)]
struct State {
    keyboard: Option<wl_keyboard::WlKeyboard>,
    layouts: Option<Vec<String>>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(can) } = event
            && can.contains(wl_seat::Capability::Keyboard)
            && state.keyboard.is_none()
        {
            state.keyboard = Some(seat.get_keyboard(qh, ()));
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } = event else { return };
        if size == 0 {
            return;
        }
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        // SAFETY: the compositor hands us a readable keymap fd of `size` bytes.
        match unsafe { xkb::Keymap::new_from_fd(&context, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) } {
            Ok(Some(keymap)) => state.layouts = Some(names(&keymap)),
            Ok(None) => tracing::warn!("the compositor's keymap can't be read"),
            Err(err) => tracing::warn!("the compositor's keymap: {err}"),
        }
    }
}

fn names(keymap: &xkb::Keymap) -> Vec<String> {
    keymap.layouts().map(str::to_owned).collect()
}

/// The names of the layouts in the compositor's keymap (`English (US)`,
/// `Arabic`), in switching order; none without a keyboard. Waits for the
/// compositor: call it off the UI thread.
pub fn keyboard_layouts() -> anyhow::Result<Vec<String>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let seat: wl_seat::WlSeat = globals.bind(&queue.handle(), 1..=1, ())?;
    let mut state = State::default();
    for _ in 0..ROUNDS {
        queue.roundtrip(&mut state)?;
        if state.layouts.is_some() {
            break;
        }
    }
    drop(seat);
    Ok(state.layouts.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keymap_names_its_layouts_in_order() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let Some(keymap) = xkb::Keymap::new_from_names(&context, "", "", "us,ara,de", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS) else {
            return; // no xkeyboard-config here
        };
        assert_eq!(names(&keymap), ["English (US)", "Arabic", "German"]);
    }
}
