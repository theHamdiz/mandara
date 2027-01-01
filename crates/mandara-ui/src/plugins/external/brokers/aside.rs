//! A plugin's panel makes way while the person picks something outside it:
//! a part of the screen it would cover, or a file in a dialog it would be in
//! front of. Afterwards it is back where it was, whatever they picked.
//!
//! Only the sidebar's closing unloads a plugin, so one that waits for an
//! answer is kept ([`waits`]) until it has it.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::time::Duration;

use gpui::App;

/// A panel, a card and the sidebar are gone from the screen after this.
const CLEAR: Duration = Duration::from_millis(300);
/// How many more times to wait for a card that still fades.
const STILL_THERE: usize = 4;

thread_local! {
    /// The plugin whose panel made way, and where it was. One at a time: the
    /// person can only pick one thing.
    static ASIDE: RefCell<Option<Aside>> = const { RefCell::new(None) };
}

/// Where plugin `plugin` was shown.
struct Aside {
    plugin: String,
    /// Its docked panel was open, and pinned.
    panel: Option<bool>,
    /// The monitor its floating card was on.
    floating: Option<String>,
    sidebar: bool,
    /// The displays of the panel and the sidebar, and whether the pointer
    /// alone held the sidebar open.
    places: (Option<String>, Option<String>, bool),
}

/// What is in the way of what the person picks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Over {
    /// Everything of the plugin's: the screen is captured.
    Screen,
    /// What closes at a click outside, or covers a window in the middle.
    Dialog,
}

/// [`CLEAR`] at the person's own animation speed (none: nothing moves).
fn cleared_after(speed: f32) -> Duration {
    if speed > 0.0 { CLEAR.div_f32(speed.clamp(0.25, 1.0)) } else { CLEAR }
}

/// Whether plugin `id` waits for the person to pick something.
pub(super) fn waits(id: &str) -> bool {
    ASIDE.with_borrow(|a| a.as_ref().is_some_and(|a| a.plugin == id))
}

/// Takes plugin `plugin`'s panel out of the way and runs `then` once it is
/// gone; that must end with [`come_back`]. An error when another plugin's
/// person is still picking.
pub(super) fn step_aside(plugin: &str, over: Over, cx: &mut App, then: impl FnOnce(&mut App) + 'static) -> Result<(), String> {
    if ASIDE.with_borrow(Option::is_some) {
        return Err("something else is being picked right now".into());
    }
    let mut aside = Aside { plugin: plugin.to_string(), panel: None, floating: None, sidebar: false, places: Default::default() };
    // Studio has its own window, and none of these.
    if crate::hub::try_hub(cx).is_some() {
        let shell = crate::state::shell(cx);
        let (panel, pinned, sidebar) = {
            let s = shell.read(cx);
            (s.panel.as_deref() == Some(plugin), s.panel_pinned, s.sidebar_visible())
        };
        aside.panel = panel.then_some(pinned);
        aside.places = shell.read(cx).places();
        let carded = || crate::state::config(cx).read(cx).get().plugin_places(plugin).iter().any(|slot| slot.lane == mandara_config::LayoutLane::Sidebar);
        // (A pinned one is part of the screen: windows stand beside it.)
        aside.sidebar = sidebar && !crate::state::config(cx).read(cx).get().sidebar.pinned() && carded();
        if over == Over::Screen {
            aside.floating = crate::floating::floating_on(plugin, cx);
        }
    }
    let clear = aside.panel.is_some() || aside.sidebar || aside.floating.is_some();
    let (panel, sidebar, floating) = (aside.panel.is_some(), aside.sidebar, aside.floating.is_some());
    // First: closing the sidebar asks whether it may be unloaded.
    ASIDE.set(Some(aside));
    if !clear {
        then(cx);
        return Ok(());
    }
    if panel || sidebar {
        crate::state::shell(cx).update(cx, |s, cx| {
            if panel {
                s.set_panel(None, cx);
            }
            if sidebar {
                s.set_sidebar(false, cx);
            }
        });
    }
    let plugin = plugin.to_string();
    let clear = {
        let motion = &crate::state::config(cx).read(cx).get().motion;
        cleared_after(motion.speed * mandara_config::motion::surface_speed(motion.surfaces.panels.min(motion.surfaces.sidebar)))
    };
    // The press that asked may still be inside the card's own window, which
    // can't be told to close from there.
    cx.defer(move |cx| {
        if floating {
            crate::floating::close(&plugin, cx);
        }
        cx.spawn(async move |cx| {
            cx.background_executor().timer(clear).await;
            // A slower motion setting, or a busy machine.
            for _ in 0..STILL_THERE {
                if !(floating && cx.update(|cx| crate::floating::shows(&plugin, cx))) {
                    break;
                }
                cx.background_executor().timer(CLEAR).await;
            }
            cx.update(then);
        })
        .detach();
    });
    Ok(())
}

/// The person picked something, or nothing: the panel is back, unless they
/// opened another one meanwhile.
pub(super) fn come_back(cx: &mut App) {
    let Some(aside) = ASIDE.take() else { return };
    let enabled = {
        let cfg = crate::state::config(cx).read(cx).snapshot();
        cx.global::<mandara_plugins::PluginRegistry>().is_enabled(&aside.plugin, &cfg.plugins)
    };
    if !enabled {
        return;
    }
    if aside.panel.is_some() || aside.sidebar {
        crate::state::shell(cx).update(cx, |s, cx| {
            if s.panel.is_none()
                && let Some(pinned) = aside.panel
            {
                if pinned {
                    s.pin_panel(&aside.plugin, cx);
                } else {
                    s.set_panel(Some(aside.plugin.clone()), cx);
                }
                s.panel_back_on(aside.places.0.as_deref(), cx);
            }
            if aside.sidebar && !s.sidebar_visible() {
                s.sidebar_back_on(aside.places.1.as_deref(), aside.places.2, cx);
            }
        });
    }
    if let Some(output) = aside.floating
        && let Err(e) = crate::floating::float(&aside.plugin, Some(&output), None, cx)
    {
        tracing::warn!("`{}`'s floating panel doesn't come back: {e}", aside.plugin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(cx: &App) -> Option<String> {
        crate::state::shell(cx).read(cx).panel.clone()
    }

    #[test]
    fn a_panel_makes_way_and_comes_back() {
        crate::test_app::run(&[
            |cx| {
                let mut registry = mandara_plugins::PluginRegistry::default();
                crate::plugins::register_builtin(&mut registry);
                cx.set_global(registry);
                crate::test_app::switch("weather", true, cx);
            },
            |cx| {
                crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some("weather".into()), cx));
                assert_eq!(panel(cx).as_deref(), Some("weather"));
                step_aside("weather", Over::Dialog, cx, |_| {}).unwrap();
                assert!(panel(cx).is_none() && waits("weather") && !waits("media"));
                assert!(step_aside("media", Over::Dialog, cx, |_| {}).is_err(), "one at a time");
            },
            |cx| {
                come_back(cx);
                assert_eq!(panel(cx).as_deref(), Some("weather"));
                assert!(!waits("weather"));
                // The sidebar, which only the pointer held open.
                crate::state::shell(cx).update(cx, |s, cx| {
                    (s.sidebar_open, s.sidebar_hover) = (false, true);
                    let (_, output, hover) = s.places();
                    s.set_sidebar(false, cx);
                    s.sidebar_back_on(output.as_deref(), hover, cx);
                    assert!(s.sidebar_visible() && !s.sidebar_open);
                    s.set_sidebar(false, cx);
                });
                // Not over what the person opened meanwhile.
                step_aside("weather", Over::Dialog, cx, |_| {}).unwrap();
                crate::state::shell(cx).update(cx, |s, cx| s.set_panel(Some("media".into()), cx));
                come_back(cx);
                assert_eq!(panel(cx).as_deref(), Some("media"));
            },
        ]);
    }
}
