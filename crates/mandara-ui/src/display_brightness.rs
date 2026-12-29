//! The brightness of one external monitor, for the slider on that monitor.
//!
//! The sidebar's slider changes the display the sidebar is open on. The
//! laptop's own screen keeps the shared level ([`crate::osd`]), which the
//! brightness keys change too; an external monitor has a level of its own
//! here, read and written over DDC/CI. Monitors that can't be reached, and
//! people who move every screen together, keep the shared slider.

use std::collections::HashMap;

use gpui::{App, Global};
use mandara_services::{backlight, ddc, outputs};

use crate::state::config;

const PERCENT: f32 = 100.0;

/// What is known of one monitor.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Monitor {
    /// What its slider shows; `None` until the monitor first answers.
    level: Option<f32>,
    /// The last level it was read at or took: what a refused write falls
    /// back to.
    confirmed: Option<f32>,
    /// Counts reads and writes: only the newest one's answer counts.
    asked: u64,
    /// It answered none so far, or stopped answering.
    silent: bool,
}

impl Monitor {
    fn ask(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    /// The read or write `asked` ended with the monitor at `level`, or with
    /// no answer. Whether that changes the slider.
    fn answered(&mut self, asked: u64, level: Option<f32>) -> bool {
        let before = *self;
        if level.is_some() {
            self.confirmed = level;
        }
        if asked == self.asked {
            self.level = level.or(self.confirmed);
            self.silent = self.level.is_none();
        }
        (self.level, self.silent) != (before.level, before.silent)
    }
}

/// By output name, for the monitors looked at since the shell started.
#[derive(Default)]
struct Monitors(HashMap<String, Monitor>);
impl Global for Monitors {}

/// What the slider on a monitor of its own shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Own {
    /// The monitor was asked and hasn't answered yet.
    Asking,
    Level(f32),
}

/// What decides whether a display has a slider of its own.
struct Setup {
    ddc: bool,
    all_together: bool,
    displays: usize,
    backlight: bool,
    software_dimming: bool,
}

impl Setup {
    /// Software dimming covers every screen at once. Without a backlight the
    /// monitors are what it continues from, so there the shared slider stays
    /// the one that dims.
    fn separate(&self, output: &str) -> bool {
        self.ddc && !self.all_together && self.displays > 1 && !ddc::is_panel(output) && (self.backlight || !self.software_dimming)
    }
}

/// Whether `output` can have a slider of its own.
fn separate(output: &str, cx: &App) -> bool {
    let displays = &config(cx).read(cx).get().displays;
    Setup {
        ddc: displays.brightness.ddc,
        all_together: displays.brightness.sync_all,
        displays: cx.displays().len(),
        backlight: backlight::primary().is_some(),
        software_dimming: displays.soft_brightness.enabled,
    }
    .separate(output)
}

/// What the slider on `output` shows when it changes that monitor alone;
/// `None` for the shared slider.
pub fn own(output: &str, cx: &App) -> Option<Own> {
    let monitor = cx.try_global::<Monitors>()?.0.get(output).filter(|monitor| !monitor.silent)?;
    separate(output, cx).then(|| monitor.level.map_or(Own::Asking, Own::Level))
}

/// A slider on `output` is about to show: asks the monitor for its level,
/// which its own buttons may have changed.
pub fn look(output: &str, cx: &mut App) {
    if !separate(output, cx) {
        return;
    }
    let asked = cx.default_global::<Monitors>().0.entry(output.to_string()).or_default().ask();
    let output = output.to_string();
    cx.spawn(async move |cx| {
        let name = output.clone();
        let found = outputs::jobs::run(move || Ok((ddc::access() == ddc::Access::Ready).then(|| ddc::monitor(&name)).flatten())).await;
        cx.update(|cx| match found {
            Ok(found) => answered(&output, asked, found.map(|m| m.percent() as f32 / PERCENT), cx),
            // The display queue is busy: the monitor wasn't asked at all.
            Err(err) => {
                tracing::debug!("brightness of {output}: {err}");
                answered(&output, asked, None, cx);
            }
        });
    })
    .detach();
}

/// Sets `output` to `level` (`0..=1`), no darker than the floor in Studio →
/// Displays. The slider sends its next value once the monitor has answered.
pub fn set(output: &str, level: f32, cx: &mut App) -> crate::slider_model::Write {
    let floor = config(cx).read(cx).get().displays.brightness.floor_percent();
    let percent = ddc::floored_percent(f64::from(level * PERCENT), floor);
    let monitor = cx.default_global::<Monitors>().0.entry(output.to_string()).or_default();
    let asked = monitor.ask();
    monitor.level = Some(percent as f32 / PERCENT);
    let output = output.to_string();
    let (tx, rx) = async_channel::bounded(1);
    cx.spawn(async move |cx| {
        let name = output.clone();
        let taken = outputs::jobs::run(move || ddc::set_percent(&name, percent, floor)).await;
        if let Err(err) = &taken {
            tracing::warn!("brightness of {output}: {err}");
        }
        cx.update(|cx| answered(&output, asked, taken.as_ref().ok().map(|percent| *percent as f32 / PERCENT), cx));
        let _ = tx.send(taken.map(|percent| percent.to_string())).await;
    })
    .detach();
    Some(rx)
}

/// Every monitor in `set` (output name → percent) took a level meant for all
/// of them, such as a brightness key's.
pub fn all_set(set: &serde_json::Map<String, serde_json::Value>, cx: &mut App) {
    if !cx.has_global::<Monitors>() {
        return;
    }
    let monitors = &mut cx.global_mut::<Monitors>().0;
    for (output, percent) in set {
        if let (Some(monitor), Some(percent)) = (monitors.get_mut(output), percent.as_f64()) {
            let asked = monitor.ask();
            monitor.answered(asked, Some(percent as f32 / PERCENT));
        }
    }
}

fn answered(output: &str, asked: u64, level: Option<f32>, cx: &mut App) {
    let changed = cx.default_global::<Monitors>().0.get_mut(output).is_some_and(|monitor| monitor.answered(asked, level));
    if changed {
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laptop() -> Setup {
        Setup { ddc: true, all_together: false, displays: 2, backlight: true, software_dimming: false }
    }

    #[test]
    fn only_an_external_monitor_beside_another_display_has_its_own_slider() {
        assert!(laptop().separate("HDMI-A-1"));
        assert!(!laptop().separate("eDP-1"), "the laptop's own screen");
        assert!(!Setup { displays: 1, ..laptop() }.separate("HDMI-A-1"));
        assert!(!Setup { all_together: true, ..laptop() }.separate("HDMI-A-1"));
        assert!(!Setup { ddc: false, ..laptop() }.separate("HDMI-A-1"));
        assert!(Setup { software_dimming: true, ..laptop() }.separate("HDMI-A-1"));
        assert!(!Setup { software_dimming: true, backlight: false, ..laptop() }.separate("HDMI-A-1"));
    }

    #[test]
    fn a_monitor_shows_what_it_last_took() {
        let mut m = Monitor::default();
        let read = m.ask();
        assert!(m.answered(read, Some(0.8)));
        let (first, second) = (m.ask(), m.ask());
        m.level = Some(0.4);
        assert!(!m.answered(first, Some(0.6)), "a newer write is on its way");
        assert_eq!(m.level, Some(0.4));
        assert!(m.answered(second, None), "refused: back to what it took");
        assert_eq!((m.level, m.silent), (Some(0.6), false));
    }

    #[test]
    fn a_monitor_that_never_answers_is_silent_until_it_does() {
        let mut m = Monitor::default();
        let read = m.ask();
        assert!(m.answered(read, None) && m.silent);
        let read = m.ask();
        assert!(m.answered(read, Some(0.5)) && !m.silent);
    }
}
