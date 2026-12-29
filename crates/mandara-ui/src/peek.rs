//! Panels that open at one part of a bar item: an app's button in the
//! taskbar, or any part a plugin marks.
//!
//! Resting the pointer on a part *peeks*: the panel comes out of it after a
//! moment, follows the pointer to the next part and leaves with it
//! ([`crate::shell`] watches that). A right click opens the same panel to
//! stay until it is dismissed. A pinned or floating panel is the person's
//! own, so resting never changes it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Bounds, Global, IntoElement, Pixels, Styled as _, Task, Window, canvas};

use crate::shell::ShellView;

/// How long the pointer rests on a part before its panel opens, and before
/// an open peek moves on to the next part (crossing one on the way to the
/// panel must not switch it).
const REST: Duration = Duration::from_millis(350);
const SWITCH: Duration = Duration::from_millis(90);

/// Where a part was last drawn, in its bar surface's coordinates.
pub type Place = Rc<Cell<Bounds<Pixels>>>;

/// The part under the pointer, waiting for its moment.
#[derive(Default)]
struct Resting(Option<Task<()>>);
impl Global for Resting {}

/// An invisible child that keeps `place` where its parent is drawn (the
/// parent must be `relative`).
pub fn track(place: &Place) -> impl IntoElement + use<> {
    let place = place.clone();
    canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}

/// The output whose bar `window` draws.
fn output_of(window: &Window, cx: &App) -> Option<String> {
    let bar = window.root::<ShellView>().flatten()?;
    Some(bar.read(cx).monitor().to_string())
}

/// What resting on a part of `plugin` may do now.
#[derive(Debug, PartialEq, Eq)]
enum Rested {
    /// Open the panel (nothing is open), after [`REST`].
    Open,
    /// Move the peek there, after [`SWITCH`].
    Move,
    /// Leave what is open alone.
    Nothing,
}

fn rested(plugin: &str, cx: &App) -> Rested {
    let shell = crate::state::shell(cx);
    let s = shell.read(cx);
    if crate::floating::is_floating(plugin, cx) || s.launcher_open || s.session_open || s.wallpaper_open {
        return Rested::Nothing;
    }
    match s.panel.as_deref() {
        None => Rested::Open,
        Some(_) if s.panel_peeks() => Rested::Move,
        Some(_) => Rested::Nothing,
    }
}

/// The pointer came to rest on the part at `place`: after a moment `show`
/// chooses what `plugin`'s panel is about, and (unless it returns `false`)
/// the panel opens there.
pub fn entered(plugin: impl Into<String>, place: &Place, window: &Window, show: impl FnOnce(&mut App) -> bool + 'static, cx: &mut App) {
    let (plugin, place) = (plugin.into(), place.clone());
    // (Hover is tested again on every repaint against the last pointer
    // position, stale once the pointer left the surface.)
    let Some(output) = window.is_window_hovered().then(|| output_of(window, cx)).flatten() else { return };
    let wait = match rested(&plugin, cx) {
        Rested::Nothing => return,
        Rested::Open => REST,
        Rested::Move => SWITCH,
    };
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            // The last act of this task: dropping its handle ends nothing.
            let done = cx.default_global::<Resting>().0.take();
            if rested(&plugin, cx) != Rested::Nothing && show(cx) {
                open(&plugin, &output, place.get(), true, cx);
            }
            drop(done);
        });
    });
    cx.default_global::<Resting>().0 = Some(task);
}

/// The pointer left the part: nothing opens for it any more.
pub fn left(cx: &mut App) {
    if cx.has_global::<Resting>() {
        cx.global_mut::<Resting>().0 = None;
    }
}

/// The pointer rests on a part whose panel is about to open.
pub fn resting(cx: &App) -> bool {
    cx.try_global::<Resting>().is_some_and(|r| r.0.is_some())
}

fn open(plugin: &str, output: &str, place: Bounds<Pixels>, peek: bool, cx: &mut App) {
    let shell = crate::state::shell(cx);
    crate::state::on_bar(output, cx, |cx| shell.update(cx, |s, cx| s.open_panel_at(plugin, place, peek, cx)));
}

/// A right click on the part at `place`: opens `plugin`'s panel there to
/// stay, or closes it when it already shows that part (`same`). One that
/// only peeked stays from now on. A floating card only closes for its own
/// part; for another it shows that one instead.
pub fn toggle(plugin: &str, place: &Place, same: bool, window: &Window, cx: &mut App) {
    left(cx);
    let shell = crate::state::shell(cx);
    if crate::floating::is_floating(plugin, cx) {
        if same {
            crate::floating::close(plugin, cx);
        }
        return;
    }
    let Some(output) = output_of(window, cx) else { return };
    // On this display: the same part of another display's bar opens it here.
    let shown = { let s = shell.read(cx); s.panel_on(&output) == Some(plugin) && !s.panel_peeks() };
    if shown && same {
        return shell.update(cx, |s, cx| s.set_panel(None, cx));
    }
    open(plugin, &output, place.get(), false, cx);
}

/// Closes a peek of `plugin` (its part was clicked: the click did what it
/// does).
pub fn end(plugin: &str, cx: &mut App) {
    left(cx);
    crate::state::shell(cx).update(cx, |s, cx| {
        if s.panel_peeks() && s.panel.as_deref() == Some(plugin) {
            s.set_panel(None, cx);
        }
    });
}
