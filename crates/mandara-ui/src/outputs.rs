//! Which GPUI display shows which output, and the output full-screen
//! overlays open on.
//!
//! GPUI and the xdg-output query ([`mandara_core::query_outputs`]) bind
//! outputs on separate Wayland connections, so their lists can come in
//! different orders (a compositor reload re-announces outputs). Pairing
//! them by position gave surfaces the other monitor's size; everything
//! pairs by output name here ([`mandara_core::pair_displays`]).

use gpui::{App, DisplayId};
use mandara_config::outputs::{DisplaysConfig, SurfaceKind, assignment};
use mandara_core::{DisplayKey, OutputGeometry};

/// Used when no output reports a size.
const FALLBACK_SIZE: (f32, f32) = (1920.0, 1080.0);

/// The measured outputs. [`crate::overlays::Outputs`] is measured off the UI
/// thread at startup and again on every display or scale change; asking the
/// compositor here would block the UI thread on a Wayland round trip each
/// time an overlay opens. Only the shell sets that global: Studio (and any
/// other process using these helpers) has none, so it asks the compositor
/// through [`mandara_core::query_outputs`], whose connection is kept between
/// calls.
pub fn geometries(cx: &App) -> Vec<OutputGeometry> {
    match cx.try_global::<crate::overlays::Outputs>() {
        Some(measured) => measured.0.clone(),
        None => mandara_core::query_outputs().unwrap_or_default(),
    }
}

/// Reads the measured outputs ([`geometries`]) without a copy: for what runs
/// every frame.
pub fn with_geometries<R>(cx: &App, read: impl FnOnce(&[OutputGeometry]) -> R) -> R {
    match cx.try_global::<crate::overlays::Outputs>() {
        Some(measured) => read(&measured.0),
        None => read(&geometries(cx)),
    }
}

fn keys(cx: &App) -> Vec<DisplayKey> {
    cx.displays().iter().map(|d| DisplayKey::of(d.as_ref())).collect()
}

/// Every display with its output's geometry (by name).
pub fn paired(cx: &App) -> Vec<(DisplayId, Option<OutputGeometry>)> {
    mandara_core::pair_displays(&keys(cx), &geometries(cx))
}

/// [`paired`] against a given output list (a fresh measurement).
fn paired_with(outputs: &[OutputGeometry], cx: &App) -> Vec<(DisplayId, Option<OutputGeometry>)> {
    mandara_core::pair_displays(&keys(cx), outputs)
}

/// The GPUI display showing output `name`.
pub fn display_for(name: &str, cx: &App) -> Option<DisplayId> {
    paired(cx).into_iter().find(|(_, g)| g.as_ref().is_some_and(|g| g.name == name)).map(|(id, _)| id)
}

/// What [`name_of`] worked out, for the displays measured as `of`.
#[derive(Default)]
struct Names {
    of: Vec<OutputGeometry>,
    found: Vec<(DisplayKey, gpui::SharedString)>,
}

thread_local! {
    static NAMES: std::cell::RefCell<Names> = std::cell::RefCell::default();
}

/// [`output_of`] for what runs every frame: pairing displays with outputs is
/// done once per display, until they are measured differently.
pub fn name_of(window: &gpui::Window, cx: &App) -> Option<gpui::SharedString> {
    // (Not by its number alone: another display can get that of one that went.)
    let key = DisplayKey::of(window.display(cx)?.as_ref());
    let known = NAMES.with_borrow_mut(|names| {
        with_geometries(cx, |now| {
            if names.of != now {
                (names.of, names.found) = (now.to_vec(), Vec::new());
            }
        });
        names.found.iter().find(|(display, _)| *display == key).map(|(_, name)| name.clone())
    });
    if known.is_some() {
        return known;
    }
    let name: gpui::SharedString = output_of(window, cx)?.into();
    // (A display that just came or went may be in one list only so far.)
    if cx.displays().len() == with_geometries(cx, <[_]>::len) {
        NAMES.with_borrow_mut(|names| names.found.push((key, name.clone())));
    }
    Some(name)
}

/// The output a window is on now, by name.
pub fn output_of(window: &gpui::Window, cx: &App) -> Option<String> {
    let id = window.display(cx)?.id();
    paired(cx).into_iter().find(|(d, _)| *d == id).and_then(|(_, g)| g).map(|g| g.name)
}

/// The compositor's focused monitor as of the last navigation or focus
/// change (see [`watch_focused_monitor`]).
#[derive(Default)]
struct ActiveMonitor {
    name: Option<String>,
    /// The newest refresh asked for; older answers are dropped.
    generation: u64,
}
impl gpui::Global for ActiveMonitor {}

impl ActiveMonitor {
    /// Takes the compositor's answer to the refresh `generation`. No name
    /// leaves what is known: the compositor may just have named the monitor
    /// itself.
    fn answered(&mut self, generation: u64, name: Option<String>) {
        if self.generation == generation && name.is_some() {
            self.name = name;
        }
    }
}

/// Keeps the focused monitor current. What the compositor says of its own
/// accord counts at once; it is also asked, off the UI thread, whenever
/// navigation or focus changes, so [`focused_monitor`] never has to block on
/// its IPC socket.
pub fn watch_focused_monitor(hub: &gpui::Entity<crate::hub::Hub>, cx: &mut App) {
    use crate::hub::Domains;
    cx.set_global(ActiveMonitor::default());
    let mut last = None;
    let mut heard = (None, None);
    cx.observe(hub, move |hub, cx| {
        let token = hub.read(cx).revision(Domains::NAVIGATION.union(Domains::FOCUS));
        if last == Some(token) {
            return;
        }
        last = Some(token);
        if let Some(name) = newly_focused(&mut heard, hub.read(cx)) {
            cx.global_mut::<ActiveMonitor>().name = Some(name);
        }
        let Some(backend) = hub.read(cx).compositor.clone() else { return };
        let generation = {
            let state = cx.global_mut::<ActiveMonitor>();
            state.generation = state.generation.wrapping_add(1);
            state.generation
        };
        cx.spawn(async move |cx| {
            let name = cx.background_executor().spawn(async move { backend.get_monitors().ok().and_then(|list| list.into_iter().find(|m| m.active).map(|m| m.name)) }).await;
            cx.update(|cx| {
                cx.global_mut::<ActiveMonitor>().answered(generation, name);
            });
        })
        .detach();
    })
    .detach();
}

/// The monitor that got the focus since `heard`, the focused window's and
/// the focused monitor as they were: the window's, else the compositor's
/// word. A window that only lost the focus (to a panel) says nothing.
fn newly_focused(heard: &mut (Option<String>, Option<String>), hub: &crate::hub::Hub) -> Option<String> {
    let now = (hub.focused.as_ref().map(|c| c.monitor.clone()).filter(|m| !m.is_empty()), hub.focused_monitor.clone());
    let before = std::mem::replace(heard, now.clone());
    now.0.filter(|m| before.0.as_ref() != Some(m)).or_else(|| now.1.filter(|m| before.1.as_ref() != Some(m)))
}

/// The monitor you're on: the compositor's focused monitor (an empty
/// workspace has no focused window), else the focused window's.
pub fn focused_monitor(cx: &App) -> Option<String> {
    let hub = cx.try_global::<crate::hub::GlobalHub>()?.0.read(cx);
    cx.try_global::<ActiveMonitor>().and_then(|a| a.name.clone()).or_else(|| hub.focused.as_ref().map(|c| c.monitor.clone()).filter(|m| !m.is_empty()))
}

/// The output a surface of `kind` opens on: the monitor you're on when
/// `kind` may show there, else the main display, else the first output it
/// may show on. A choice that allows no connected output allows them all.
pub fn pick_output<'a>(outputs: &'a [OutputGeometry], focused: Option<&str>, displays: &DisplaysConfig, kind: SurfaceKind) -> Option<&'a OutputGeometry> {
    pick_first(outputs, [focused], displays, kind)
}

/// [`pick_output`] with several outputs wanted, the best first: one that
/// `kind` may not show on gives way to the next.
fn pick_first<'a, const N: usize>(outputs: &'a [OutputGeometry], wanted: [Option<&str>; N], displays: &DisplaysConfig, kind: SurfaceKind) -> Option<&'a OutputGeometry> {
    let allowed: Vec<&OutputGeometry> = outputs.iter().filter(|o| assignment(displays, kind, &o.name)).collect();
    let allowed = if allowed.is_empty() { outputs.iter().collect() } else { allowed };
    let named = |name: Option<&str>| name.and_then(|n| allowed.iter().copied().find(|o| o.name.eq_ignore_ascii_case(n.trim())));
    wanted.into_iter().find_map(named).or_else(|| named(displays.primary.as_deref())).or_else(|| allowed.first().copied())
}

/// Which display a transient surface (toasts, OSD) of `kind` opens on.
/// `None` lets the compositor pick (the focused output) when every output
/// may show it; `focused` is asked only otherwise.
pub fn transient_display(kind: SurfaceKind, focused: impl FnOnce(&App) -> Option<String>, cx: &App) -> Option<DisplayId> {
    let outputs = &cx.try_global::<crate::overlays::Outputs>()?.0;
    let displays = &crate::state::config(cx).read(cx).get().displays;
    if outputs.iter().all(|o| assignment(displays, kind, &o.name)) {
        return None;
    }
    let name = pick_output(outputs, focused(cx).as_deref(), displays, kind)?.name.clone();
    display_for(&name, cx)
}

/// Where a full-screen overlay (window switcher, prompts) opens:
/// [`pick_output`] for [`SurfaceKind::Overlays`] over the current
/// measurement ([`geometries`]), with that output's display and logical size. The
/// display is passed explicitly, so the size always matches the output the
/// compositor puts the surface on.
pub fn overlay_target(cx: &App) -> (Option<DisplayId>, (f32, f32)) {
    let (display, size, _) = overlay_target_with_output(cx);
    (display, size)
}

/// The overlay target with its connector name retained for surface settings.
pub fn overlay_target_with_output(cx: &App) -> (Option<DisplayId>, (f32, f32), Option<String>) {
    let outputs = geometries(cx);
    let geo = overlay_output(&outputs, cx);
    target_on(geo, &outputs, cx)
}

/// [`overlay_target_with_output`] for what a click opens: the launcher, the
/// session menu and the wallpaper picker.
pub fn clicked_target_with_output(cx: &App) -> (Option<DisplayId>, (f32, f32), Option<String>) {
    let outputs = geometries(cx);
    let geo = clicked_output(&outputs, cx);
    target_on(geo, &outputs, cx)
}

fn target_on(geo: Option<&OutputGeometry>, outputs: &[OutputGeometry], cx: &App) -> (Option<DisplayId>, (f32, f32), Option<String>) {
    let Some(geo) = geo else { return (None, FALLBACK_SIZE, None) };
    let display = paired_with(outputs, cx).into_iter().find(|(_, g)| g.as_ref().is_some_and(|g| g.name == geo.name)).map(|(id, _)| id);
    (display, logical_size(geo), Some(geo.name.clone()))
}

/// An output's logical size (xdg-output: already divided by its scale), the
/// size a full-screen overlay on it takes.
pub fn logical_size(geo: &OutputGeometry) -> (f32, f32) {
    (geo.width as f32, geo.height as f32)
}

/// The output among `outputs` that full-screen overlays open on: the
/// monitor you're on.
pub fn overlay_output<'a>(outputs: &'a [OutputGeometry], cx: &App) -> Option<&'a OutputGeometry> {
    pick_output(outputs, focused_monitor(cx).as_deref(), &crate::state::config(cx).read(cx).get().displays, SurfaceKind::Overlays)
}

/// The output among `outputs` that the launcher, the session menu and the
/// wallpaper picker open on: the one clicked to open them, else the
/// monitor you're on. Nothing else asks for this one: a prompt or the
/// window switcher may come up while one of them is open.
pub fn clicked_output<'a>(outputs: &'a [OutputGeometry], cx: &App) -> Option<&'a OutputGeometry> {
    let clicked = cx.try_global::<crate::state::GlobalShell>().and_then(|shell| shell.0.read(cx).overlay_clicked_on().map(str::to_owned));
    let focused = focused_monitor(cx);
    pick_first(outputs, [clicked.as_deref(), focused.as_deref()], &crate::state::config(cx).read(cx).get().displays, SurfaceKind::Overlays)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::outputs::ScreenChoice;

    fn out(name: &str) -> OutputGeometry {
        OutputGeometry { name: name.into(), x: 0, y: 0, width: 2560, height: 1440, mode: None }
    }

    fn names(o: Option<&OutputGeometry>) -> Option<&str> {
        o.map(|o| o.name.as_str())
    }

    #[test]
    fn a_failed_question_keeps_the_known_display() {
        let mut state = ActiveMonitor { name: Some("DP-2".into()), generation: 2 };
        state.answered(2, None);
        assert_eq!(state.name.as_deref(), Some("DP-2"));
        state.answered(1, Some("DP-1".into()));
        assert_eq!(state.name.as_deref(), Some("DP-2"), "an older answer");
        state.answered(2, Some("DP-1".into()));
        assert_eq!(state.name.as_deref(), Some("DP-1"));
    }

    #[test]
    fn the_display_you_are_on_needs_no_focused_window() {
        crate::test_app::run(&[|cx| {
            let hub = crate::hub::hub(cx);
            hub.update(cx, |hub, _| hub.focused = Some(mandara_compositor::ClientInfo { monitor: "eDP-1".into(), ..Default::default() }));
            assert_eq!(focused_monitor(cx).as_deref(), Some("eDP-1"), "until the compositor answers");
            // A panel opened on the other display took the window's focus.
            cx.set_global(ActiveMonitor { name: Some("HDMI-A-1".into()), generation: 1 });
            hub.update(cx, |hub, _| hub.focused = None);
            assert_eq!(focused_monitor(cx).as_deref(), Some("HDMI-A-1"));
            assert_eq!(crate::recorder::focused_output(cx), "HDMI-A-1");
        }]);
    }

    /// A click on a screen that may not show it falls back to the monitor
    /// you're on, not to the main one.
    #[test]
    fn what_the_compositor_says_counts_at_once() {
        let window = |m: &str| Some(mandara_compositor::ClientInfo { monitor: m.into(), ..Default::default() });
        let (mut heard, mut hub) = ((None, None), crate::hub::Hub::default());
        hub.focused = window("DP-1");
        hub.focused_monitor = Some("DP-1".into());
        assert_eq!(newly_focused(&mut heard, &hub).as_deref(), Some("DP-1"));
        hub.focused = None;
        assert_eq!(newly_focused(&mut heard, &hub), None, "a panel took the focus");
        hub.focused_monitor = Some("DP-2".into());
        assert_eq!(newly_focused(&mut heard, &hub).as_deref(), Some("DP-2"), "an empty display");
        hub.focused = window("DP-1");
        assert_eq!(newly_focused(&mut heard, &hub).as_deref(), Some("DP-1"), "its monitor is heard a moment later");
        hub.focused_monitor = Some("DP-1".into());
        assert_eq!(newly_focused(&mut heard, &hub).as_deref(), Some("DP-1"));
        assert_eq!(newly_focused(&mut heard, &hub), None);
    }

    #[test]
    fn a_clicked_screen_comes_first_when_it_is_allowed() {
        let outputs = [out("DP-1"), out("DP-2"), out("DP-3")];
        let mut displays = DisplaysConfig { primary: Some("DP-1".into()), ..Default::default() };
        let picked = |displays: &DisplaysConfig, clicked| names(pick_first(&outputs, [clicked, Some("DP-3")], displays, SurfaceKind::Overlays)).map(str::to_owned);
        assert_eq!(picked(&displays, Some("DP-2")).as_deref(), Some("DP-2"));
        assert_eq!(picked(&displays, None).as_deref(), Some("DP-3"));
        displays.surfaces.overlays = Some(mandara_config::outputs::ScreenSet { show_on: ScreenChoice::Selected, outputs: vec!["DP-1".into(), "DP-3".into()] });
        assert_eq!(picked(&displays, Some("DP-2")).as_deref(), Some("DP-3"));
        assert_eq!(picked(&displays, Some("gone")).as_deref(), Some("DP-3"));
    }

    #[test]
    fn overlays_open_on_the_monitor_you_are_on() {
        let outputs = [out("DP-1"), out("DP-2")];
        let cfg = DisplaysConfig::default();
        assert_eq!(names(pick_output(&outputs, Some("DP-2"), &cfg, SurfaceKind::Overlays)), Some("DP-2"));
        assert_eq!(names(pick_output(&outputs, Some("DP-1"), &cfg, SurfaceKind::Overlays)), Some("DP-1"));
        assert_eq!(names(pick_output(&outputs, None, &cfg, SurfaceKind::Overlays)), Some("DP-1"), "focus unknown: the first output");
        let main = DisplaysConfig { primary: Some("DP-2".into()), ..Default::default() };
        assert_eq!(names(pick_output(&outputs, None, &main, SurfaceKind::Overlays)), Some("DP-2"), "focus unknown: the main display");
    }

    #[test]
    fn overlays_stay_on_the_displays_they_are_given() {
        // Issue #18: the main display is DP-2 and on-screen displays show
        // only there; the launcher and switcher follow even with DP-1 focused.
        let outputs = [out("DP-1"), out("DP-2")];
        let mut cfg = DisplaysConfig { primary: Some("DP-2".into()), ..Default::default() };
        cfg.surfaces.osd.show_on = ScreenChoice::Primary;
        assert_eq!(names(pick_output(&outputs, Some("DP-1"), &cfg, SurfaceKind::Overlays)), Some("DP-2"));
        assert_eq!(names(pick_output(&outputs, Some("DP-1"), &cfg, SurfaceKind::Osd)), Some("DP-2"));
        cfg.surfaces.get_mut(SurfaceKind::Overlays).show_on = ScreenChoice::All;
        assert_eq!(names(pick_output(&outputs, Some("DP-1"), &cfg, SurfaceKind::Overlays)), Some("DP-1"), "overlays set on their own");
        cfg.surfaces.osd = mandara_config::outputs::ScreenSet { show_on: ScreenChoice::Selected, outputs: vec!["HDMI-A-1".into()] };
        assert_eq!(names(pick_output(&outputs, Some("DP-1"), &cfg, SurfaceKind::Osd)), Some("DP-1"), "a disconnected choice allows every output");
    }
}
