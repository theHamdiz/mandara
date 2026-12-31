//! Bar visualizer: live mirrored spectrum bars on the bar.
//!
//! Capture starts only while the chip is drawn and stops when the bar
//! hides it. Silence draws a resting baseline — no fake motion. The bars
//! move on their own while sound plays; the chip itself is drawn only when
//! it starts, ends, or the bar comes back.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, App, Bounds, Hsla, IntoElement, ParentElement, Pixels, Styled, Task, Window, canvas, div, point, px, size};
use mandara_core::ToGpui;
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_theme::{Color, MandaraPalette};

use super::model_view;
use super::panel_fx::{SpectrumTap, spectrum_bars};
use super::visualizer::bar_look;
use crate::slider_visualizer::External;

pub const ID: &str = "bar-visualizer";

/// Chip width and height, logical px.
const WIDTH: f32 = 72.0;
const HEIGHT: f32 = 16.0;
/// Gap between bars.
const GAP: f32 = 2.0;
/// How many spectrum bands the chip shows (every other of the live set).
const SHOWN: usize = 12;
/// How often the bars move, and how often a silent chip listens for sound.
const TICK: Duration = Duration::from_millis(33);

fn sample(bands: &[f32]) -> [f32; SHOWN] {
    let mut out = [0.0; SHOWN];
    if bands.is_empty() {
        return out;
    }
    for (i, slot) in out.iter_mut().enumerate() {
        let start = i * bands.len() / SHOWN;
        let end = ((i + 1) * bands.len() / SHOWN)
            .max(start + 1)
            .min(bands.len());
        *slot = bands[start..end].iter().copied().fold(0.0, f32::max);
    }
    out
}

/// Paints the bars for the levels in `shown`, vertically centred.
fn paint_bars(_: &External, shown: &[f32; SHOWN], inks: &[Color; SHOWN], bounds: Bounds<Pixels>, window: &mut Window) {
    let w = (WIDTH - GAP * (SHOWN - 1) as f32) / SHOWN as f32;
    for (i, (v, ink)) in shown.iter().zip(inks).enumerate() {
        let (h, alpha) = bar_look(*v, HEIGHT);
        let ink: Hsla = ink.with_alpha(alpha).hsla();
        let at = point(bounds.left() + px(i as f32 * (w + GAP)), bounds.top() + px((HEIGHT - h) / 2.0));
        window.paint_quad(gpui::fill(Bounds::new(at, size(px(w), px(h))), ink).corner_radii(px(w.min(h) / 2.0)));
    }
}

/// The bars while sound plays: they repaint themselves until it ends, which
/// draws the chip again.
fn live_bars(tap: &Rc<RefCell<SpectrumTap>>, now: [f32; SHOWN], p: &MandaraPalette) -> AnyElement {
    let tap = tap.clone();
    let (from, to) = (p.primary, p.tertiary);
    let inks: [Color; SHOWN] = std::array::from_fn(|i| from.mix(to, i as f32 / (SHOWN - 1) as f32));
    // The first frame is the one being drawn.
    let drawn = Cell::new(Some(now));
    let paint = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let shown = drawn.take().or_else(|| SpectrumTap::bands(&tap, true, cx).map(|b| sample(&b)));
        paint_bars(&External::PLACED_IN_BAR, &shown.unwrap_or([0.0; SHOWN]), &inks, bounds, window);
        shown.is_some()
    };
    canvas(|_, _, _| {}, move |bounds, _, window, cx| window.paint_live(bounds, TICK, Rc::new(paint), cx)).w(px(WIDTH)).h(px(HEIGHT)).into_any_element()
}

/// Waits for sound without drawing anything, then draws `view` again.
fn listen(tap: Rc<RefCell<SpectrumTap>>, view: gpui::EntityId, cx: &mut App) -> Task<()> {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            let heard = cx.update(|cx| {
                let heard = SpectrumTap::bands(&tap, true, cx).is_some();
                if heard {
                    cx.notify(view);
                }
                heard
            });
            if heard {
                return;
            }
        }
    })
}

/// Draws `chip` again when the session locks, its screens go dark, or either
/// ends: nothing listens meanwhile.
fn follow_session(chip: &gpui::AnyView, cx: &mut App) {
    if let Some(idle) = crate::powerctl::idle::manager(cx) {
        let mut held = crate::backdrop::session_held(cx);
        super::follow_with(chip, &idle, move |_, cx| {
            let now = crate::backdrop::session_held(cx);
            std::mem::replace(&mut held, now) != now
        }, cx);
    }
    let locks = crate::lock::subscribe();
    let chip = chip.downgrade();
    cx.spawn(async move |cx| {
        while locks.recv().await.is_ok() {
            let Some(chip) = chip.upgrade() else { return };
            cx.update(|cx| cx.notify(chip.entity_id()));
        }
    })
    .detach();
}

/// The chip's hold on the sound.
#[derive(Default)]
struct Listener {
    tap: Rc<RefCell<SpectrumTap>>,
    /// Runs only while the chip is on screen and silent.
    waiting: RefCell<Option<Task<()>>>,
}

fn view(
    listener: &Listener,
    p: &MandaraPalette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    // Hidden bar chips stay mounted and shifted off-screen, so the view
    // still renders. Drop capture until the bar comes back, which draws the
    // chip again, as the end of a lock or of dark screens does
    // ([`follow_session`]).
    let view = window.current_view();
    let away = crate::bar::autohide::chip_away(view) || crate::backdrop::session_held(cx);
    let bands = SpectrumTap::bands(&listener.tap, !away, cx);
    let waits = !away && bands.is_none();
    let waiting = waits.then(|| listen(listener.tap.clone(), view, cx));
    *listener.waiting.borrow_mut() = waiting;
    let bars = match bands {
        Some(bands) => live_bars(&listener.tap, sample(&bands), p),
        None => spectrum_bars(&External::PLACED_IN_BAR, &[0.0; SHOWN], p.primary, p.tertiary, p, HEIGHT, GAP).into_any_element(),
    };
    div()
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .child(bars)
        .into_any_element()
}

pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(
            ID,
            tk("Bar visualizer"),
            tk("Live audio spectrum on the bar"),
            Some(Zone::Right),
        )
        .opt_in(),
        |window, cx, _| {
            let listener = Listener::default();
            let bar = model_view(
                None,
                move |palette, window, cx| view(&listener, palette, window, cx),
                window,
                cx,
            );
            follow_session(&bar, cx);
            PluginInstance {
                bar: Some(bar),
                ..PluginInstance::empty()
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_picks_spread_bands() {
        let mut bands = [0.0; mandara_services::spectrum::BANDS];
        bands[0] = 1.0;
        bands[mandara_services::spectrum::BANDS - 1] = 0.75;
        let s = sample(&bands);
        assert_eq!(s[0], 1.0);
        assert_eq!(s[SHOWN - 1], 0.75);
    }
}
