//! The shell's `$XDG_RUNTIME_DIR/desktop-colors.toml` (#397): the palette
//! for apps that draw their own controls, kept in step with `theme.desktop_colors`.
//!
//! Only the shell writes it (Studio, the greeter and the CLI never do). It is
//! written when the shell starts and whenever the settled palette changes (a
//! theme, light or dark, the wallpaper's colours, the tuning sliders): the
//! engine's target, never a crossfade frame, once the change has settled,
//! and never the stand-in shown while a wallpaper is still being read.
//! The bytes are compared before anything is written, and the writing
//! happens off the UI thread. Switched off, or when the shell quits, the
//! file is removed; a shell stopped by a signal leaves that to its
//! supervisor (`supervisor::tidy_after` in mandara-app).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui::{App, Global, Subscription, Task};
use mandara_theme::{MandaraPalette, ThemeEngine};
use mandara_theme::desktop_colors::{Outcome, Publisher};

/// A slider drag or a quick run of theme changes writes once, after this.
const SETTLE_MILLIS: u64 = 600;
const SETTLE: Duration = Duration::from_millis(SETTLE_MILLIS);

/// What the file should hold: a palette, or (`None`) no file at all.
type Wanted = Option<MandaraPalette>;

/// The engine's target once it is the theme's own palette; `None` while a
/// wallpaper is still being read and the engine shows a stand-in.
fn settled(engine: &ThemeEngine) -> Option<&MandaraPalette> {
    engine.is_resolved().then(|| engine.target())
}

/// The next request, if the shell's state asks for something other than
/// `last`. Compares the borrowed palette first, so the theme's crossfade
/// frames (which keep the same target) cost no allocation. While the theme
/// is unresolved (`target` is `None`) nothing is asked: a stand-in palette
/// never replaces the file an earlier run left.
fn request(last: Option<&Wanted>, enabled: bool, target: Option<&MandaraPalette>) -> Option<Wanted> {
    match (last, enabled, target) {
        (_, true, None) => None,
        (Some(Some(written)), true, Some(target)) if written == target => None,
        (Some(None), false, _) => None,
        (_, true, Some(target)) => Some(Some(target.clone())),
        (_, false, _) => Some(None),
    }
}

/// The publisher, behind a lock shared with the blocking jobs, and the
/// newest request it has carried out: a job that lost a race to a newer one
/// does nothing.
struct Writer {
    applied: u64,
    publisher: Publisher,
}

impl Writer {
    fn apply(&mut self, generation: u64, wanted: &Wanted) -> Option<std::io::Result<Outcome>> {
        if generation < self.applied {
            return None;
        }
        self.applied = generation;
        Some(match wanted {
            Some(palette) => self.publisher.publish(palette),
            None => self.publisher.withdraw(),
        })
    }
}

fn locked(writer: &Mutex<Writer>) -> std::sync::MutexGuard<'_, Writer> {
    writer.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `wanted` on a blocking thread and logs what happened.
async fn carry_out(writer: Arc<Mutex<Writer>>, generation: u64, wanted: Arc<Wanted>) {
    let outcome = mandara_services::runtime::unblock(move || locked(&writer).apply(generation, &wanted)).await;
    match outcome {
        Some(Ok(outcome)) => tracing::debug!("desktop colors: {outcome:?}"),
        Some(Err(error)) => tracing::warn!("desktop colors: {error}"),
        None => {}
    }
}

struct DesktopColors {
    writer: Arc<Mutex<Writer>>,
    /// The last request; `None` before the first.
    last: Option<Arc<Wanted>>,
    generation: u64,
    /// The request waiting to settle; replacing it cancels the older one.
    pending: Option<Task<()>>,
    _subscriptions: [Subscription; 3],
}

impl Global for DesktopColors {}

fn on_change(cx: &mut App) {
    let enabled = super::config(cx).read(cx).get().theme.desktop_colors;
    let engine = mandara_core::theme_entity(cx);
    let Some(state) = cx.try_global::<DesktopColors>() else { return };
    let Some(wanted) = request(state.last.as_deref(), enabled, settled(engine.read(cx))) else { return };
    let wanted = Arc::new(wanted);
    let state = cx.global_mut::<DesktopColors>();
    state.generation += 1;
    state.last = Some(wanted.clone());
    let (writer, generation) = (state.writer.clone(), state.generation);
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(SETTLE).await;
        carry_out(writer, generation, wanted).await;
    });
    cx.global_mut::<DesktopColors>().pending = Some(task);
}

/// Starts keeping the file in step (the shell only).
pub fn init_desktop_colors(cx: &mut App) {
    let theme = cx.observe(&mandara_core::theme_entity(cx), |_, cx| on_change(cx));
    let config = cx.observe(&super::config(cx), |_, cx| on_change(cx));
    let quit = cx.on_app_quit(|cx| {
        // Nothing still settling is written after this, and a write already
        // running finishes before the file goes.
        let writer = cx.try_global::<DesktopColors>().map(|state| state.writer.clone());
        if cx.has_global::<DesktopColors>() {
            cx.global_mut::<DesktopColors>().pending = None;
        }
        async move {
            if let Some(writer) = writer {
                carry_out(writer, u64::MAX, Arc::new(None)).await;
            }
        }
    });
    cx.set_global(DesktopColors {
        writer: Arc::new(Mutex::new(Writer { applied: 0, publisher: Publisher::from_env() })),
        last: None,
        generation: 0,
        pending: None,
        _subscriptions: [theme, config, quit],
    });
    on_change(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_theme::desktop_colors::FILE_NAME;

    fn palette(dark: bool) -> MandaraPalette {
        mandara_theme::engine::default_palette(dark)
    }

    #[test]
    fn only_a_changed_palette_or_switch_makes_a_request() {
        let dark = palette(true);
        let first = request(None, true, Some(&dark)).unwrap();
        assert_eq!(first, Some(dark.clone()));
        assert_eq!(request(Some(&first), true, Some(&dark)), None, "the same settled palette");
        assert_eq!(request(Some(&first), true, Some(&palette(false))), Some(Some(palette(false))));
        let off = request(Some(&first), false, Some(&dark)).unwrap();
        assert_eq!(off, None, "switched off: the file goes");
        assert_eq!(request(Some(&off), false, Some(&palette(false))), None, "off: palette changes write nothing");
        assert_eq!(request(Some(&off), true, Some(&dark)), Some(Some(dark.clone())), "on again");
        // Off from the start removes a file an earlier run left.
        assert_eq!(request(None, false, Some(&dark)), Some(None));
    }

    #[test]
    fn a_stale_request_never_overwrites_a_newer_one() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(FILE_NAME);
        let mut writer = Writer { applied: 0, publisher: Publisher::new(Some(dir.path().into())) };
        assert_eq!(writer.apply(2, &Some(palette(false))).unwrap().unwrap(), Outcome::Written);
        assert!(writer.apply(1, &Some(palette(true))).is_none(), "the older request lost");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), mandara_theme::desktop_colors::render(&palette(false)));
        assert_eq!(writer.apply(3, &Some(palette(false))).unwrap().unwrap(), Outcome::Unchanged);
    }

    #[test]
    fn switching_off_and_quitting_remove_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(FILE_NAME);
        let mut writer = Writer { applied: 0, publisher: Publisher::new(Some(dir.path().into())) };
        writer.apply(1, &Some(palette(true))).unwrap().unwrap();
        assert!(target.is_file());
        assert_eq!(writer.apply(2, &None).unwrap().unwrap(), Outcome::Removed);
        assert!(!target.exists());
        writer.apply(3, &Some(palette(true))).unwrap().unwrap();
        // Quitting outranks anything still on its way.
        assert_eq!(writer.apply(u64::MAX, &None).unwrap().unwrap(), Outcome::Removed);
        assert!(writer.apply(4, &Some(palette(true))).is_none());
        assert!(!target.exists());
    }

    /// Drives `engine` through the same steps as the shell: a request from
    /// its settled palette, carried out at once.
    fn step(writer: &mut Writer, last: &mut Option<Wanted>, generation: &mut u64, engine: &ThemeEngine) {
        if let Some(wanted) = request(last.as_ref(), true, settled(engine)) {
            *generation += 1;
            writer.apply(*generation, &wanted).unwrap().unwrap();
            *last = Some(wanted);
        }
    }

    #[test]
    fn nothing_is_written_until_the_theme_resolves() {
        use mandara_theme::{PaletteAdjustments, SchemeVariant, ThemeSource};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(FILE_NAME);
        // A file the last run left (its shell was killed) holds the real colours.
        let source = ThemeSource::Preset { preset: "montaza-twilight".into() };
        let real = source.resolve(true).unwrap();
        let theme = ThemeEngine::from_resolved(source.clone(), true, PaletteAdjustments::default(), real.clone()).target().clone();
        let left = mandara_theme::desktop_colors::render(&theme);
        std::fs::write(&target, &left).unwrap();

        let mut writer = Writer { applied: 0, publisher: Publisher::new(Some(dir.path().into())) };
        let (mut last, mut generation) = (None, 0);
        let mut engine = ThemeEngine::provisional(source.clone(), true, PaletteAdjustments::default());
        step(&mut writer, &mut last, &mut generation, &engine);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), left, "the stand-in is never written");
        engine.apply_resolved(source, true, real.clone(), std::time::Instant::now());
        step(&mut writer, &mut last, &mut generation, &engine);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), left, "resolved: the same colours, kept in place");
        assert_eq!(last, Some(Some(theme)));

        // A wallpaper that cannot be read: its fallback is written.
        let empty = tempfile::tempdir().unwrap();
        let mut writer = Writer { applied: 0, publisher: Publisher::new(Some(empty.path().into())) };
        let (mut last, mut generation) = (None, 0);
        let missing = ThemeSource::Wallpaper { path: "/definitely/not/here.png".into(), variant: SchemeVariant::Vibrant, seed: 0 };
        let mut engine = ThemeEngine::provisional(missing, false, PaletteAdjustments::default());
        step(&mut writer, &mut last, &mut generation, &engine);
        assert!(!empty.path().join(FILE_NAME).exists(), "nothing yet");
        engine.keep_fallback();
        step(&mut writer, &mut last, &mut generation, &engine);
        assert_eq!(
            std::fs::read_to_string(empty.path().join(FILE_NAME)).unwrap(),
            mandara_theme::desktop_colors::render(&palette(false)),
            "the fallback is the theme now"
        );
    }

    #[test]
    fn switching_off_still_removes_the_file_while_the_theme_resolves() {
        let last = Some(Some(palette(true)));
        assert_eq!(request(last.as_ref(), false, None), Some(None));
        assert_eq!(request(None, true, None), None);
    }
}
