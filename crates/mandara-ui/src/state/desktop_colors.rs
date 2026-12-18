//! The shell's `$XDG_RUNTIME_DIR/desktop-colors.toml` (#397): the palette
//! for apps that draw their own controls, kept in step with `theme.desktop_colors`.
//!
//! Only the shell writes it (Studio, the greeter and the CLI never do). It is
//! written when the shell starts and whenever the settled palette changes (a
//! theme, light or dark, the wallpaper's colours, the tuning sliders): the
//! engine's target, never a crossfade frame, once the change has settled,
//! and never the stand-in shown while a wallpaper is still being read.
//! The bytes are compared before anything is written, and the writing
//! happens off the UI thread. A write or removal that fails (a full disk)
//! is tried again a few times, further apart each time, then left for the
//! next change. Switched off, or when the shell quits, the file is removed; a shell stopped by a signal leaves that to its
//! supervisor (`supervisor::tidy_after` in mandara-app).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui::{App, Global, Subscription, Task};
use mandara_theme::{MandaraPalette, ThemeEngine};
use mandara_theme::desktop_colors::{Outcome, Publisher, is_refusal};

/// A slider drag or a quick run of theme changes writes once, after this.
const SETTLE_MILLIS: u64 = 600;
const SETTLE: Duration = Duration::from_millis(SETTLE_MILLIS);

/// A failed write or removal is tried again after this…
const RETRY_FIRST: Duration = Duration::from_secs(1);
/// …doubling each time, this many times (about a minute in all); then the
/// request is dropped, and the next change of palette or switch asks again.
const RETRIES: u32 = 6;

/// What GPUI gives quit handlers in all.
const QUIT_BUDGET: Duration = Duration::from_millis(200);
/// On quit, a failed removal is tried once more after this, when the
/// budget still leaves as long again for the attempt; otherwise at once.
const QUIT_RETRY: Duration = Duration::from_millis(50);

/// Whether removal attempt `attempt` (from 0) on quit, which came to
/// `step` with `elapsed` of the quit budget spent, is tried again, and
/// after how long. Only a failure, and only once.
fn again_on_quit(step: Step, attempt: u32, elapsed: Duration) -> Option<Duration> {
    if step != Step::Failed || attempt > 0 {
        return None;
    }
    let left = QUIT_BUDGET.saturating_sub(elapsed);
    Some(if left >= QUIT_RETRY * 2 { QUIT_RETRY } else { Duration::ZERO })
}

/// What the file should hold: a palette, or (`None`) no file at all.
type Wanted = Option<MandaraPalette>;

/// How long to wait before retry number `attempt` (from 0), or `None` once
/// the retries are used up. Never zero, so a failing request cannot spin.
fn retry_delay(attempt: u32) -> Option<Duration> {
    (attempt < RETRIES).then(|| RETRY_FIRST.saturating_mul(1 << attempt))
}

/// What one attempt came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The file holds what was asked: written, already in place, removed,
    /// or there was none to remove.
    Done,
    /// `XDG_RUNTIME_DIR` is unset or not a folder: nothing can be written
    /// in this session, so there is nothing to try again either.
    NoRuntimeDir,
    /// A newer request has taken over.
    Superseded,
    /// Mandara refused to touch the path (a link, another desktop's file):
    /// trying again would change nothing, so it is not.
    Refused,
    /// The write or removal failed: try again.
    Failed,
}

/// What follows an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Next {
    /// Nothing more to do for this request; it stays recorded as asked.
    Stop,
    /// Try again after this.
    Retry(Duration),
    /// Retries used up: forget the request ([`give_up`]).
    GiveUp,
}

/// What follows attempt number `attempt` (from 0) when it came to `step`.
fn next(step: Step, attempt: u32) -> Next {
    match step {
        Step::Failed => retry_delay(attempt).map_or(Next::GiveUp, Next::Retry),
        Step::Done | Step::NoRuntimeDir | Step::Superseded | Step::Refused => Next::Stop,
    }
}

fn step_of(outcome: &Option<std::io::Result<Outcome>>) -> Step {
    match outcome {
        None => Step::Superseded,
        Some(Ok(Outcome::NoRuntimeDir)) => Step::NoRuntimeDir,
        Some(Ok(_)) => Step::Done,
        Some(Err(error)) if is_refusal(error) => Step::Refused,
        Some(Err(_)) => Step::Failed,
    }
}

/// Retries used up for `generation`: unless a newer request came since,
/// forget it, so the next change asks for it again instead of taking it
/// as done.
fn give_up(last: &mut Option<Arc<Wanted>>, current: u64, generation: u64) {
    if current == generation {
        *last = None;
    }
}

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

/// Runs `wanted` on a blocking thread and logs what happened (a failure
/// loudly only on the first attempt).
async fn carry_out(writer: Arc<Mutex<Writer>>, generation: u64, wanted: Arc<Wanted>, attempt: u32) -> Step {
    let outcome = mandara_services::runtime::unblock(move || locked(&writer).apply(generation, &wanted)).await;
    let step = step_of(&outcome);
    match outcome {
        Some(Ok(outcome)) => tracing::debug!("desktop colors: {outcome:?}"),
        Some(Err(error)) if attempt == 0 => tracing::warn!("desktop colors: {error}"),
        Some(Err(error)) => tracing::debug!("desktop colors, attempt {}: {error}", attempt + 1),
        None => {}
    }
    step
}

/// Carries out `wanted` once it has settled, and again while it fails.
async fn settle_and_carry_out(writer: Arc<Mutex<Writer>>, generation: u64, wanted: Arc<Wanted>, cx: &mut gpui::AsyncApp) {
    cx.background_executor().timer(SETTLE).await;
    let mut attempt = 0;
    loop {
        let step = carry_out(writer.clone(), generation, wanted.clone(), attempt).await;
        match next(step, attempt) {
            Next::Stop => return,
            Next::Retry(delay) => {
                if attempt == 0 {
                    tracing::info!("desktop colors: trying again in {} s", delay.as_secs());
                }
                attempt += 1;
                cx.background_executor().timer(delay).await;
            }
            Next::GiveUp => {
                tracing::warn!("desktop colors: still failing after {RETRIES} retries; the next change tries again");
                cx.update(|cx| {
                    if cx.has_global::<DesktopColors>() {
                        let state = cx.global_mut::<DesktopColors>();
                        give_up(&mut state.last, state.generation, generation);
                    }
                });
                return;
            }
        }
    }
}

struct DesktopColors {
    writer: Arc<Mutex<Writer>>,
    /// The last request, under way or done; `None` before the first, and
    /// once a failing request has used up its retries.
    last: Option<Arc<Wanted>>,
    generation: u64,
    /// The request waiting to settle, or to be tried again; replacing it
    /// cancels the older one.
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
    let task = cx.spawn(async move |cx| settle_and_carry_out(writer, generation, wanted, cx).await);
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
        let executor = cx.background_executor().clone();
        async move {
            let Some(writer) = writer else { return };
            let started = std::time::Instant::now();
            let mut attempt = 0;
            loop {
                let step = carry_out(writer.clone(), u64::MAX, Arc::new(None), attempt).await;
                let Some(delay) = again_on_quit(step, attempt, started.elapsed()) else {
                    if step == Step::Failed {
                        tracing::warn!("desktop colors: the file could not be removed on quit; it stays until the supervisor tidies up or you log out");
                    }
                    return;
                };
                if !delay.is_zero() {
                    executor.timer(delay).await;
                }
                attempt += 1;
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
        assert_eq!(std::fs::read_to_string(&target).unwrap(), left, "resolved: the same colours, written afresh");
        assert_eq!(last, Some(Some(theme)));

        // A wallpaper that cannot be read: its fallback is written.
        let empty = tempfile::tempdir().unwrap();
        let mut writer = Writer { applied: 0, publisher: Publisher::new(Some(empty.path().into())) };
        let (mut last, mut generation) = (None, 0);
        let missing = ThemeSource::Wallpaper { path: "/definitely/not/here.png".into(), variant: SchemeVariant::Vibrant, seed: 0 };
        let mut engine = ThemeEngine::provisional(missing.clone(), false, PaletteAdjustments::default());
        step(&mut writer, &mut last, &mut generation, &engine);
        assert!(!empty.path().join(FILE_NAME).exists(), "nothing yet");
        let ticket = engine.begin_resolve(&missing, false);
        engine.keep_fallback(ticket);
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

    #[test]
    fn retries_wait_longer_each_time_and_run_out() {
        let delays: Vec<Duration> = (0..).map_while(retry_delay).collect();
        assert_eq!(delays.len(), RETRIES as usize);
        assert!(delays.iter().all(|d| *d >= RETRY_FIRST), "never zero: a failure cannot spin");
        assert!(delays.windows(2).all(|w| w[1] == w[0] * 2));
        assert!(delays.iter().sum::<Duration>() <= Duration::from_secs(64), "about a minute in all");
        assert_eq!(retry_delay(RETRIES), None);
    }

    #[test]
    fn only_a_failure_is_tried_again_and_no_runtime_folder_is_not_done() {
        let error = || Some(Err(std::io::Error::other("no space left on device")));
        assert_eq!(step_of(&error()), Step::Failed);
        for done in [Outcome::Written, Outcome::Unchanged, Outcome::Removed, Outcome::Absent, Outcome::Kept] {
            assert_eq!(step_of(&Some(Ok(done))), Step::Done, "{done:?}");
        }
        assert_eq!(step_of(&Some(Ok(Outcome::NoRuntimeDir))), Step::NoRuntimeDir);
        assert_eq!(step_of(&None), Step::Superseded);
    }

    #[test]
    fn a_failed_write_or_removal_succeeds_when_tried_again() {
        // A runtime folder that cannot be looked at for now (a loop of links
        // here: no runner privilege reaches through it) fails, and is tried
        // again; it is not taken for a missing folder.
        let root = tempfile::tempdir().unwrap();
        let (dir, real) = (root.path().join("runtime"), root.path().join("real"));
        let unreachable = |dir: &std::path::Path| std::os::unix::fs::symlink(dir, dir).unwrap();
        let reachable = |dir: &std::path::Path| std::fs::remove_file(dir).unwrap();
        let mut writer = Writer { applied: 0, publisher: Publisher::new(Some(dir.clone())) };
        unreachable(&dir);
        let wanted = Some(palette(true));
        assert_eq!(step_of(&writer.apply(1, &wanted)), Step::Failed);
        reachable(&dir);
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(step_of(&writer.apply(1, &wanted)), Step::Done, "the same request, tried again");
        let target = dir.join(FILE_NAME);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), mandara_theme::desktop_colors::render(&palette(true)));
        // Switched off while the file cannot be reached.
        std::fs::rename(&dir, &real).unwrap();
        unreachable(&dir);
        assert_eq!(step_of(&writer.apply(2, &None)), Step::Failed);
        assert!(real.join(FILE_NAME).exists());
        reachable(&dir);
        std::fs::rename(&real, &dir).unwrap();
        assert_eq!(step_of(&writer.apply(2, &None)), Step::Done);
        assert!(!target.exists());
    }

    #[test]
    fn a_failed_removal_on_quit_is_tried_once_more_within_the_budget() {
        let ms = Duration::from_millis;
        assert_eq!(again_on_quit(Step::Failed, 0, ms(1)), Some(QUIT_RETRY), "early: after a pause");
        assert_eq!(again_on_quit(Step::Failed, 0, ms(100)), Some(QUIT_RETRY), "the pause still leaves 50 ms");
        // A late failure: the second attempt starts at once rather than
        // waiting past the budget.
        assert_eq!(again_on_quit(Step::Failed, 0, ms(101)), Some(Duration::ZERO));
        assert_eq!(again_on_quit(Step::Failed, 0, ms(190)), Some(Duration::ZERO));
        assert_eq!(again_on_quit(Step::Failed, 0, ms(400)), Some(Duration::ZERO), "past it: one last try");
        assert_eq!(again_on_quit(Step::Failed, 1, ms(1)), None, "only once");
        for step in [Step::Done, Step::NoRuntimeDir, Step::Superseded, Step::Refused] {
            assert_eq!(again_on_quit(step, 0, ms(1)), None, "{step:?}");
        }
    }

    #[test]
    fn a_request_that_ran_out_of_retries_is_asked_again_on_the_next_change() {
        let wanted = Arc::new(Some(palette(true)));
        let mut last = Some(wanted.clone());
        give_up(&mut last, 2, 1);
        assert_eq!(last.as_deref(), Some(&*wanted), "a newer request came since: kept");
        give_up(&mut last, 1, 1);
        assert_eq!(last, None);
        assert_eq!(request(last.as_deref(), true, Some(&palette(true))), Some(Some(palette(true))), "asked again");
        // The same holds for switching off.
        assert_eq!(request(None, false, Some(&palette(true))), Some(None));
    }

    #[test]
    fn a_refusal_takes_one_attempt_and_keeps_the_request() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(FILE_NAME);
        let mut writer = Writer { applied: 0, publisher: Publisher::new(Some(dir.path().into())) };
        // Switched off over another desktop's file.
        std::fs::write(&target, "version = 1\nname = \"Another desktop\"\n").unwrap();
        let off = writer.apply(1, &None);
        assert_eq!(step_of(&off), Step::Refused);
        assert_eq!(next(Step::Refused, 0), Next::Stop, "no retry, and no give-up that would ask again");
        assert!(target.exists());
        // A link at the target.
        std::fs::remove_file(&target).unwrap();
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), &target).unwrap();
        assert_eq!(step_of(&writer.apply(2, &Some(palette(true)))), Step::Refused);
        // A system error stays a failure, even an InvalidInput one.
        let invalid = Some(Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad argument")));
        assert_eq!(step_of(&invalid), Step::Failed);
    }

    #[test]
    fn only_a_failure_is_retried_and_only_until_the_retries_run_out() {
        assert_eq!(next(Step::Failed, 0), Next::Retry(RETRY_FIRST));
        assert_eq!(next(Step::Failed, RETRIES - 1), retry_delay(RETRIES - 1).map(Next::Retry).unwrap());
        assert_eq!(next(Step::Failed, RETRIES), Next::GiveUp);
        for step in [Step::Done, Step::NoRuntimeDir, Step::Superseded, Step::Refused] {
            assert_eq!(next(step, 0), Next::Stop, "{step:?}");
        }
    }
}
