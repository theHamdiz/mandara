//! Bar visualizer: live mirrored spectrum bars on the bar.
//!
//! Capture starts only while the chip is drawn and stops when the bar
//! hides it. Silence draws a resting baseline — no fake motion.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, Window, div, px};
use mandara_i18n::tk;
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_theme::MandaraPalette;

use super::fn_view;
use super::panel_fx::{SpectrumTap, spectrum_bars};
use crate::slider_visualizer::External;

pub const ID: &str = "bar-visualizer";

/// Chip width and height, logical px.
const WIDTH: f32 = 72.0;
const HEIGHT: f32 = 16.0;
/// Gap between bars.
const GAP: f32 = 2.0;
/// How many spectrum bands the chip shows (every other of the live set).
const SHOWN: usize = 12;
/// Redraw while placed so the spectrum keeps moving.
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

fn view(
    tap: &Rc<RefCell<SpectrumTap>>,
    p: &MandaraPalette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    // Hidden bar chips stay mounted and shifted off-screen, so the view
    // still renders. Drop capture and the tick until the bar comes back.
    let away = crate::bar::autohide::chip_away(window.current_view());
    if !away {
        // A 33 ms tick redraws the chip. A display-rate frame request
        // would repaint the whole bar on every refresh while audio plays.
        super::panel_fx::redraw_in(TICK, window, cx);
    }
    let bands = SpectrumTap::bands(tap, !away, cx);
    let shown = bands.as_ref().map(|b| sample(b)).unwrap_or([0.0; SHOWN]);
    div()
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .child(spectrum_bars(&External::PLACED_IN_BAR, &shown, p.primary, p.tertiary, p, HEIGHT, GAP))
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
            let tap = Rc::new(RefCell::new(SpectrumTap::default()));
            let bar = fn_view(
                None,
                move |palette, window, cx| view(&tap, palette, window, cx),
                window,
                cx,
            );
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
