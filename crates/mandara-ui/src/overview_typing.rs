//! Type to search in the compositor's overview (issue #288).
//!
//! Niri and Umbriel report when their own overview opens and closes. With
//! Launcher → "Type in the overview" on, a one-pixel, fully click-through
//! Overlay surface takes the keyboard for as long as the overview is open
//! (and the launcher is not). The first printable key opens the launcher
//! with it already typed; the arrow keys keep moving the overview's
//! selection and Esc / Enter close the overview, as the compositor's own
//! handling would. Keys bound in the compositor never reach the surface,
//! so its shortcuts keep working.
//!
//! A launcher opened this way belongs to the overview: leaving the overview
//! closes it, and closing it (an app started, or Esc) closes the overview.
//! Nothing exists while the setting is off or no overview is open.

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::{AnyWindowHandle, App, AppContext as _, Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, Modifiers, Render, Styled, Window, div};
use mandara_compositor::OverviewStep;
use mandara_core::SurfaceRole;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::hub::hub;
use crate::state::{config, shell};

/// Side of the key catcher (never 0: a zero size trips GPUI's viewport).
const CATCHER_PX: f32 = 1.0;
/// Placed against the whole output, ignoring the bar's exclusive zone.
const IGNORE_ZONES: f32 = -1.0;
/// Overview steps waiting for the compositor: a few presses ahead of it,
/// so typed moves are kept but a held key's repeats can't pile up.
const STEP_QUEUE: usize = 8;

/// What one key pressed in the overview does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum KeyAction {
    /// Opens the launcher with this text typed.
    Search(String),
    /// Moves or closes the compositor's overview.
    Step(OverviewStep),
    Ignore,
}

/// `key` (GPUI's key name) and the text it types, as an overview key.
/// Shortcuts held with Ctrl, Alt or Super are left alone, and so is a
/// leading space: searching starts with something to search for.
fn key_action(key: &str, typed: Option<&str>, modifiers: &Modifiers) -> KeyAction {
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return KeyAction::Ignore;
    }
    match key {
        "escape" | "enter" => return KeyAction::Step(OverviewStep::Close),
        "left" => return KeyAction::Step(OverviewStep::Left),
        "right" => return KeyAction::Step(OverviewStep::Right),
        "up" => return KeyAction::Step(OverviewStep::Up),
        "down" => return KeyAction::Step(OverviewStep::Down),
        _ => {}
    }
    match typed {
        Some(text) if !text.trim().is_empty() && !text.chars().any(char::is_control) => KeyAction::Search(text.to_string()),
        _ => KeyAction::Ignore,
    }
}

/// The key catcher should exist: the setting (and the launcher) is on,
/// the overview is open and the launcher (which takes the keyboard itself) is not.
fn wants_catcher(enabled: bool, overview: bool, launcher: bool) -> bool {
    enabled && overview && !launcher
}

/// What a change in the overview or the launcher means for a launcher the
/// overview opened.
#[derive(Debug, PartialEq, Eq)]
enum Follow {
    Nothing,
    /// The overview closed under it: close the launcher.
    CloseLauncher,
    /// It closed (an app started, or Esc): close the overview too.
    CloseOverview,
}

/// Whether the overview opening that opened the launcher (`owner`) is still
/// the open one: a close and reopen in one batch ends it too.
fn owner_open(owner: Option<u64>, overview: bool, openings: u64) -> bool {
    overview && owner == Some(openings)
}

fn follow(from_overview: bool, overview: bool, launcher: bool) -> Follow {
    match (from_overview, overview, launcher) {
        (true, false, true) => Follow::CloseLauncher,
        (true, true, false) => Follow::CloseOverview,
        _ => Follow::Nothing,
    }
}

#[derive(Default)]
struct OverviewTyping {
    catcher: Option<AnyWindowHandle>,
    /// The overview opening (`Hub::overview_openings`) whose typing opened
    /// the launcher, while that launcher belongs to it.
    launcher_opening: Option<u64>,
    /// The queue of overview steps, sent one at a time in key order (a
    /// Close must never overtake the move before it). Closed and dropped
    /// once the overview has closed: steps still in it are thrown away, so
    /// none can reach an overview opened later (the compositor's overview
    /// requests don't say which overview they mean).
    steps: Option<async_channel::Sender<OverviewStep>>,
    /// Set when `steps` is given up: its worker sends nothing more.
    stale: Option<Arc<AtomicBool>>,
    /// The overview opening (`Hub::overview_openings`) `steps` belongs to.
    opening: u64,
    /// A Close waiting for room in a full queue: steps until it is queued
    /// are dropped, so none can take the slot ahead of it (they would act
    /// on an overview that is closing anyway).
    close_pending: bool,
    /// Counts step queues, so a Close left over from an earlier overview
    /// cannot clear a newer one's `close_pending`.
    queue: u64,
}
impl gpui::Global for OverviewTyping {}

/// Follows the overview, the launcher and the setting. Call after
/// [`crate::hub::init_hub`] and [`crate::overlays::init_overlays`].
pub fn init(cx: &mut App) {
    cx.set_global(OverviewTyping::default());
    cx.observe(&hub(cx), |_, cx| sync(cx)).detach();
    cx.observe(&shell(cx), |_, cx| sync(cx)).detach();
    cx.observe(&config(cx), |_, cx| sync(cx)).detach();
}

fn sync(cx: &mut App) {
    let (overview, openings) = { let hub = hub(cx).read(cx); (hub.overview_open, hub.overview_openings) };
    // Steps from an overview that has closed are thrown away before
    // anything new is queued, also when it reopened within one batch.
    if queue_is_stale(overview, cx.global::<OverviewTyping>().opening, openings) {
        let t = cx.global_mut::<OverviewTyping>();
        if let Some(stale) = t.stale.take() {
            stale.store(true, Ordering::Relaxed);
        }
        // A Close waiting for room gives up too.
        if let Some(tx) = t.steps.take() {
            tx.close();
        }
        t.close_pending = false;
    }
    let launcher = shell(cx).read(cx).launcher_open;
    let enabled = {
        let cfg = config(cx).read(cx).snapshot();
        cfg.launcher.enabled && cfg.launcher.look.type_in_overview
    };
    let owner = cx.global::<OverviewTyping>().launcher_opening;
    // The launcher follows only the opening it was typed in: one that ended
    // takes it along, even when another opened in the same batch.
    let own_overview = owner_open(owner, overview, openings);
    match follow(owner.is_some(), own_overview, launcher) {
        Follow::Nothing => {}
        Follow::CloseLauncher => {
            cx.global_mut::<OverviewTyping>().launcher_opening = None;
            cx.defer(|cx| shell(cx).update(cx, |s, cx| s.set_launcher(false, cx)));
        }
        Follow::CloseOverview => {
            cx.global_mut::<OverviewTyping>().launcher_opening = None;
            step(OverviewStep::Close, cx);
        }
    }
    if !launcher && !own_overview {
        cx.global_mut::<OverviewTyping>().launcher_opening = None;
    }
    let open = cx.global::<OverviewTyping>().catcher.is_some_and(|h| h.update(cx, |_, _, _| ()).is_ok());
    match (wants_catcher(enabled, overview, launcher), open) {
        (true, false) => {
            let catcher = open_catcher(cx);
            cx.global_mut::<OverviewTyping>().catcher = catcher;
        }
        (false, _) => {
            if let Some(h) = cx.global_mut::<OverviewTyping>().catcher.take() {
                let _ = h.update(cx, |_, window, _| window.remove_window());
            }
        }
        (true, true) => {}
    }
}

/// Queues `step` for the compositor. One worker sends the steps in order,
/// each an IPC round trip off the UI thread, waiting for one to finish
/// before the next.
fn step(step: OverviewStep, cx: &mut App) {
    if cx.global::<OverviewTyping>().close_pending {
        return;
    }
    if let Some(tx) = cx.global::<OverviewTyping>().steps.clone() {
        match tx.try_send(step) {
            Ok(()) => return,
            // A held arrow key outrunning the compositor drops the extra
            // repeats rather than queueing moves the user has let go of;
            // a Close always waits its turn.
            Err(async_channel::TrySendError::Full(step)) => {
                if step == OverviewStep::Close {
                    // Steps after it wait until it has its place in the
                    // queue, so they stay behind it.
                    let queue = cx.global::<OverviewTyping>().queue;
                    cx.global_mut::<OverviewTyping>().close_pending = true;
                    cx.spawn(async move |cx| {
                        let _ = tx.send(step).await;
                        cx.update(|cx| {
                            let t = cx.global_mut::<OverviewTyping>();
                            if t.queue == queue {
                                t.close_pending = false;
                            }
                        });
                    })
                    .detach();
                }
                return;
            }
            Err(async_channel::TrySendError::Closed(_)) => {}
        }
    }
    // A key handled after the overview reported closing starts no queue:
    // its step would act on whatever overview opens next.
    let (open, opening, backend) = { let hub = hub(cx).read(cx); (hub.overview_open, hub.overview_openings, hub.compositor.clone()) };
    let Some(backend) = backend.filter(|_| open) else { return };
    let (tx, rx) = async_channel::bounded(STEP_QUEUE);
    let _ = tx.try_send(step);
    let stale = Arc::new(AtomicBool::new(false));
    let t = cx.global_mut::<OverviewTyping>();
    t.steps = Some(tx);
    t.stale = Some(stale.clone());
    t.opening = opening;
    t.queue += 1;
    cx.background_spawn(async move {
        while let Ok(step) = rx.recv().await {
            if stale.load(Ordering::Relaxed) {
                break;
            }
            let (backend, stale) = (backend.clone(), stale.clone());
            // Checked again on the blocking thread, right before the step
            // goes out: the overview can close while it waits for one.
            if let Some(Err(err)) = mandara_services::runtime::unblock(move || dispatch(step, &stale, |step| backend.overview(step))).await {
                tracing::debug!("overview {step:?}: {err:#}");
            }
        }
    })
    .detach();
}

/// Sends `step` unless its queue has been given up (`None` then).
fn dispatch<R>(step: OverviewStep, stale: &AtomicBool, send: impl FnOnce(OverviewStep) -> R) -> Option<R> {
    (!stale.load(Ordering::Relaxed)).then(|| send(step))
}

/// Whether the step queue made during overview opening `queue` must be
/// given up: the overview has closed, or closed and opened again since.
fn queue_is_stale(open: bool, queue: u64, openings: u64) -> bool {
    !open || queue != openings
}

fn pressed(action: KeyAction, cx: &mut App) {
    match action {
        KeyAction::Search(text) => {
            // Set first: the launcher's opening notifies at once.
            let opening = hub(cx).read(cx).overview_openings;
            cx.global_mut::<OverviewTyping>().launcher_opening = Some(opening);
            if !crate::overlays::open_launcher_with(text, cx) {
                cx.global_mut::<OverviewTyping>().launcher_opening = None;
            }
        }
        KeyAction::Step(s) => step(s, cx),
        KeyAction::Ignore => {}
    }
}

struct CatcherView {
    focus: FocusHandle,
    /// The empty input region was set.
    masked: bool,
}

impl Render for CatcherView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.masked {
            // Never takes a click: the overview stays clickable.
            window.set_input_region(Some(&[]));
            self.masked = true;
        }
        div().size_full().track_focus(&self.focus).on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
            cx.stop_propagation();
            let action = key_action(&e.keystroke.key, e.keystroke.key_char.as_deref(), &e.keystroke.modifiers);
            cx.defer(move |cx| pressed(action, cx));
        }))
    }
}

fn open_catcher(cx: &mut App) -> Option<AnyWindowHandle> {
    let (display, _, _) = crate::outputs::overlay_target_with_output(cx);
    let options = crate::plugins::dock::layer_options(
        SurfaceRole::Launcher,
        Layer::Overlay,
        Anchor::TOP | Anchor::LEFT,
        (CATCHER_PX, CATCHER_PX),
        Some(IGNORE_ZONES),
        KeyboardInteractivity::Exclusive,
        display,
    );
    let opened = cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            CatcherView { focus, masked: false }
        })
    });
    match opened {
        Ok(h) => Some(h.into()),
        Err(err) => {
            tracing::warn!("type in the overview: no key catcher: {err:#}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_keys_search_and_navigation_keys_drive_the_overview() {
        let none = Modifiers::default();
        assert_eq!(key_action("f", Some("f"), &none), KeyAction::Search("f".into()));
        assert_eq!(key_action("h", Some("h"), &none), KeyAction::Search("h".into()));
        assert_eq!(key_action("ä", Some("ä"), &none), KeyAction::Search("ä".into()));
        assert_eq!(key_action("escape", None, &none), KeyAction::Step(OverviewStep::Close));
        assert_eq!(key_action("enter", None, &none), KeyAction::Step(OverviewStep::Close));
        assert_eq!(key_action("left", None, &none), KeyAction::Step(OverviewStep::Left));
        assert_eq!(key_action("down", None, &none), KeyAction::Step(OverviewStep::Down));
        assert_eq!(key_action("space", Some(" "), &none), KeyAction::Ignore);
        assert_eq!(key_action("tab", Some("\t"), &none), KeyAction::Ignore);
        assert_eq!(key_action("shift", None, &none), KeyAction::Ignore);
        let ctrl = Modifiers { control: true, ..Default::default() };
        assert_eq!(key_action("f", Some("f"), &ctrl), KeyAction::Ignore);
        assert_eq!(key_action("escape", None, &ctrl), KeyAction::Ignore);
        let shift = Modifiers { shift: true, ..Default::default() };
        assert_eq!(key_action("f", Some("F"), &shift), KeyAction::Search("F".into()));
    }

    #[test]
    fn the_catcher_exists_only_while_the_overview_waits_for_typing() {
        assert!(wants_catcher(true, true, false));
        assert!(!wants_catcher(false, true, false), "the setting is off");
        assert!(!wants_catcher(true, false, false), "no overview");
        assert!(!wants_catcher(true, true, true), "the launcher has the keyboard");
    }

    #[test]
    fn steps_never_outlive_their_overview() {
        assert!(!queue_is_stale(true, 3, 3), "the same overview: steps keep their order");
        assert!(queue_is_stale(false, 3, 3), "closed");
        assert!(queue_is_stale(true, 3, 4), "closed and reopened before the shell looked");
    }

    #[test]
    fn a_step_waiting_for_its_thread_is_dropped_once_its_overview_closes() {
        let stale = AtomicBool::new(false);
        let mut sent = Vec::new();
        dispatch(OverviewStep::Left, &stale, |step| sent.push(step));
        // The overview closes while the Close waits for a blocking thread.
        stale.store(true, Ordering::Relaxed);
        assert_eq!(dispatch(OverviewStep::Close, &stale, |step| sent.push(step)), None);
        assert_eq!(sent, [OverviewStep::Left]);
    }

    #[test]
    fn a_launcher_opened_from_the_overview_leaves_with_it() {
        assert_eq!(follow(true, false, true), Follow::CloseLauncher);
        assert_eq!(follow(true, true, false), Follow::CloseOverview);
        assert_eq!(follow(true, true, true), Follow::Nothing);
        assert_eq!(follow(false, false, true), Follow::Nothing, "a launcher opened another way stays");
        assert_eq!(follow(false, true, false), Follow::Nothing);
    }

    #[test]
    fn a_launcher_leaves_with_the_overview_opening_it_was_typed_in() {
        assert!(owner_open(Some(3), true, 3));
        assert!(!owner_open(Some(3), true, 4), "closed and reopened in one batch");
        assert!(!owner_open(Some(3), false, 3));
        assert!(!owner_open(None, true, 3));
        // Opening 3 ended under its launcher while opening 4 is up: the
        // launcher closes, and closing it leaves opening 4 alone.
        assert_eq!(follow(true, owner_open(Some(3), true, 4), true), Follow::CloseLauncher);
        assert_eq!(follow(false, true, false), Follow::Nothing);
    }
}
