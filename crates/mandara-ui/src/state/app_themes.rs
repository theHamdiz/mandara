//! Debounce theme exports without retaining configuration on animation frames;
//! nothing is exported while the App templates plugin is off.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use gpui::{App, AppContext as _, Global, Task};
use mandara_services::app_themes::worker::{Inputs, Worker};

/// The worker, and its last status as shown ([`Shown`]).
#[derive(Default)]
struct AppThemeWorker(Worker, RefCell<Option<Shown>>);
impl Global for AppThemeWorker {}

type Report = std::sync::Arc<mandara_services::app_themes::apply::Report>;

/// Whether the GTK 4 theme on disk is the light or the dark one, so a live
/// light/dark switch is announced to GTK and other clients only once their
/// stylesheets hold it. The mode is compared, not a count of exports: a
/// wallpaper's palette, or one from an edited settings file, is only asked
/// for after the switch.
#[derive(Default)]
pub struct PaletteExports {
    gate: Mutex<Gate>,
    /// Woken when something it may wait for is over.
    writer: OnceLock<async_channel::Sender<()>>,
}

#[derive(Default)]
struct Gate {
    on_disk: OnDisk,
    /// The newest export and whether it is dark, until it is over. It may
    /// have written its files long before that.
    writing: Option<(u64, bool)>,
    /// Exports so far.
    turns: u64,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum OnDisk {
    /// Nothing is written: App templates or its GTK 4 theme is off.
    #[default]
    Nothing,
    /// Not written yet since the shell started, or an export was dropped.
    Unknown,
    Mode {
        dark: bool,
    },
}

impl PaletteExports {
    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        if let Some(writer) = self.writer.get() {
            // Full: it is already woken.
            let _ = writer.try_send(());
        }
    }

    /// Whether the GTK 4 theme is exported at all.
    fn exporting(&self, on: bool) {
        let mut gate = self.gate();
        if on {
            if gate.on_disk == OnDisk::Nothing {
                gate.on_disk = OnDisk::Unknown;
            }
        } else if gate.on_disk != OnDisk::Nothing {
            gate.on_disk = OnDisk::Nothing;
            gate.writing = None;
            drop(gate);
            self.wake();
        }
    }

    /// An export of the light or `dark` palette is asked for, in place of
    /// any before it. Returns what [`Self::finished`] needs.
    fn started(&self, dark: bool) -> u64 {
        let mut gate = self.gate();
        gate.turns += 1;
        gate.writing = Some((gate.turns, dark));
        gate.turns
    }

    /// Export `turn` is over. One with a newer export after it says nothing:
    /// that one is still to come. One that `ran` and failed counts, as
    /// waiting longer would bring nothing (a `gtk.css` the shell may not
    /// write, say). After one that didn't run to its end, nobody knows.
    fn finished(&self, turn: u64, ran: bool) {
        let mut gate = self.gate();
        let Some((_, dark)) = gate.writing.take_if(|(newest, _)| *newest == turn) else { return };
        if gate.on_disk == OnDisk::Nothing {
            return;
        }
        if !ran {
            gate.on_disk = OnDisk::Unknown;
        } else {
            gate.on_disk = OnDisk::Mode { dark };
            drop(gate);
            self.wake();
        }
    }

    /// Whether the other mode's palette is on disk, or on its way there.
    fn behind(&self, dark: bool) -> bool {
        let gate = self.gate();
        gate.on_disk == OnDisk::Mode { dark: !dark } || (gate.on_disk != OnDisk::Nothing && gate.writing.is_some_and(|(_, writing)| writing != dark))
    }

    /// Whether the desktop can be told to turn light or `dark`.
    pub fn ready(&self, dark: bool) -> bool {
        let gate = self.gate();
        gate.on_disk == OnDisk::Nothing || (gate.writing.is_none() && gate.on_disk == OnDisk::Mode { dark })
    }

    /// `writer` tells the desktop, and is woken to look again.
    pub fn wakes(&self, writer: async_channel::Sender<()>) {
        let _ = self.writer.set(writer);
    }
}

#[derive(Default)]
struct PaletteExportsGlobal(Arc<PaletteExports>);
impl Global for PaletteExportsGlobal {}

/// The shared export gate; the desktop theme writer waits on it before it
/// announces a color-scheme change to running apps.
pub fn palette_exports(cx: &mut App) -> Arc<PaletteExports> {
    if cx.try_global::<PaletteExportsGlobal>().is_none() {
        cx.set_global(PaletteExportsGlobal::default());
    }
    cx.global::<PaletteExportsGlobal>().0.clone()
}

/// A status as the worker left it, the language it was shown in, and what
/// was shown: Studio redraws the App templates page often, and a held
/// error is translated once, not on every frame.
struct Shown {
    raw: Report,
    lang: mandara_i18n::Lang,
    shown: Report,
}

/// `raw` as shown in `lang`, from `cache` while neither changed.
fn shown(cache: &RefCell<Option<Shown>>, raw: Report, lang: mandara_i18n::Lang) -> Report {
    let mut cache = cache.borrow_mut();
    if let Some(last) = cache.as_ref()
        && std::sync::Arc::ptr_eq(&last.raw, &raw)
        && last.lang == lang
    {
        return last.shown.clone();
    }
    let shown = localized(raw.clone());
    *cache = Some(Shown { raw, lang, shown: shown.clone() });
    shown
}

/// A theme crossfade or slider drag writes once after it settles.
const SETTLE_MILLIS: u64 = 600;
const SETTLE: Duration = Duration::from_millis(SETTLE_MILLIS);
/// A switch between light and dark is one step, and the desktop is told
/// about it once it is written: only what comes with it is waited for.
const SWITCH_SETTLE: Duration = Duration::from_millis(100);

pub fn app_theme_targets(
    i: &mandara_config::IntegrationsConfig,
) -> (
    mandara_theme::templates::Targets,
    mandara_theme::templates::AppTargets,
) {
    mandara_services::app_themes::worker::targets(i)
}

fn inputs(palette: mandara_theme::MandaraPalette, cx: &App) -> Inputs {
    let store = super::config(cx);
    let cfg = store.read(cx).get();
    let engine = mandara_core::theme_entity(cx);
    let engine = engine.read(cx);
    let image = image(cfg, palette.is_dark).to_path_buf();
    Inputs {
        palette,
        source: engine.source().clone(),
        adjustments: *engine.adjustments(),
        integrations: cfg.integrations.clone(),
        font_family: cfg.typography.ui_font.clone(),
        image,
        refresh: false,
        undo_only: None,
        retire: Vec::new(),
    }
}

fn image(cfg: &mandara_config::ShellConfig, dark: bool) -> &std::path::Path {
    let variant = if dark {
        &cfg.wallpaper.variants.dark
    } else {
        &cfg.wallpaper.variants.light
    };
    variant
        .as_deref()
        .filter(|path| !path.as_os_str().is_empty())
        .or(cfg.wallpaper.path.as_deref())
        .unwrap_or_else(|| std::path::Path::new(""))
}

pub fn app_theme_status(cx: &App) -> std::sync::Arc<mandara_services::app_themes::apply::Report> {
    cx.try_global::<AppThemeWorker>()
        .map(|worker| shown(&worker.1, worker.0.status(), mandara_i18n::language()))
        .unwrap_or_default()
}

/// `report` with the worker's own messages (a switch-off, a template
/// switched back on) in the shell's language; untouched (no copy) when it
/// holds none.
fn localized(report: std::sync::Arc<mandara_services::app_themes::apply::Report>) -> std::sync::Arc<mandara_services::app_themes::apply::Report> {
    use mandara_services::app_themes::{apply::STILL_ON, worker::STOPPED};
    let ours = |error: &String| error == STOPPED || error == STILL_ON;
    if !report.errors.values().any(ours) {
        return report;
    }
    let mut report = (*report).clone();
    for error in report.errors.values_mut().filter(|error| ours(error)) {
        *error = mandara_i18n::t(if *error == STOPPED { STOPPED } else { STILL_ON }).into();
    }
    std::sync::Arc::new(report)
}

pub fn export_app_themes_report(
    palette: mandara_theme::MandaraPalette,
    cx: &mut App,
) -> Task<std::sync::Arc<mandara_services::app_themes::apply::Report>> {
    submit(palette, true, cx)
}

/// Exports every app theme again, with the setup commands of templates
/// that haven't changed: asked for by hand (`theme export`, Studio's Apply).
pub fn refresh_app_themes(cx: &mut App) -> Task<std::sync::Arc<mandara_services::app_themes::apply::Report>> {
    let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
    let inputs = Inputs { refresh: true, ..inputs(palette, cx) };
    submit_inputs(inputs, true, cx)
}

/// Undoes app template `template` (`source:app`), which was just switched
/// off: `theme apps disable`. While App templates is on, every app theme
/// is exported as it is undone; with it off when this is submitted (or
/// switched off before the export undid it), the template is undone alone
/// and no app theme is written.
pub fn export_app_themes_disabling(
    template: String,
    cx: &mut App,
) -> Task<std::sync::Arc<mandara_services::app_themes::apply::Report>> {
    let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
    let inputs = Inputs { retire: vec![template], ..inputs(palette, cx) };
    submit_inputs(inputs, true, cx)
}

/// The undos a shell that stopped before finishing them still owes, with
/// App templates off: every applied template that is switched off is
/// undone ([`EVERY_SWITCHED_OFF`]), nothing else is written. With the
/// plugin on, its next export does the same.
///
/// [`EVERY_SWITCHED_OFF`]: mandara_services::app_themes::apply::EVERY_SWITCHED_OFF
///
/// Nothing ever applied (no undo records, checked off the UI thread) owes
/// nothing, and no worker starts for it; one started for these undos goes
/// once they are done, if App templates is still off and nothing else
/// waits.
fn reconcile_app_themes(cx: &mut App) {
    use mandara_services::app_themes::{apply, paths::Locations};
    let applied = cx.background_spawn(async { Locations::current().is_ok_and(|locations| apply::may_have_applied(&locations)) });
    cx.spawn(async move |cx| {
        if !applied.await {
            return;
        }
        let off = |cx: &App| !crate::plugins::app_templates::on_in(&super::config(cx).read(cx).get().plugins, cx);
        let reply = cx.update(|cx| {
            // Back on meanwhile: its export does the undos.
            off(cx).then(|| {
                let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
                let undo = vec![apply::EVERY_SWITCHED_OFF.to_string()];
                let inputs = Inputs { undo_only: Some(undo), ..inputs(palette, cx) };
                submit_inputs(inputs, true, cx)
            })
        });
        let Some(reply) = reply else { return };
        reply.await;
        cx.update(|cx| {
            if off(cx) && cx.try_global::<AppThemeWorker>().is_some_and(|worker| worker.0.idle()) {
                cx.remove_global::<AppThemeWorker>();
            }
        });
    })
    .detach();
}

/// Whether App templates, off, owes the undos [`reconcile_app_themes`]
/// does: as the shell starts (a `theme apps disable` the last one didn't
/// finish), and when setup commands are allowed again (an undo left
/// waiting for them). `hooks_then`: whether they were allowed when last
/// seen off, `None` when it was on.
fn owes_undos(startup: bool, hooks_then: Option<bool>, hooks: bool) -> bool {
    startup || (hooks && hooks_then == Some(false))
}

/// App templates was switched off: the app-theme exports queued or under
/// way stop writing ([`Worker::stop_exports`]); `theme apps disable` undos
/// carry on, and what the stopped ones were to undo is undone by the
/// integrations as they are now.
pub fn stop_app_theme_exports(cx: &App) {
    if let Some(worker) = cx.try_global::<AppThemeWorker>() {
        worker.0.stop_exports(&super::config(cx).read(cx).get().integrations);
    }
}

/// Whether App templates is on, and how often it has been switched off
/// (`plugins.switch_offs`, kept by the config store).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plugin {
    on: bool,
    offs: u64,
}

impl Plugin {
    fn of(plugins: &mandara_config::PluginsConfig, cx: &App) -> Self {
        Self {
            on: crate::plugins::app_templates::on_in(plugins, cx),
            offs: plugins.switch_offs(crate::plugins::app_templates::ID),
        }
    }

    /// Whether App templates was switched off between `self` and `now`: on
    /// then and off now, or its count moved (off and straight back on
    /// before the observer ran, from the terminal or a profile).
    fn switched_off(self, now: Self) -> bool {
        (self.on && !now.on) || self.offs != now.offs
    }
}

fn submit(
    palette: mandara_theme::MandaraPalette,
    force: bool,
    cx: &mut App,
) -> Task<std::sync::Arc<mandara_services::app_themes::apply::Report>> {
    let inputs = inputs(palette, cx);
    submit_inputs(inputs, force, cx)
}

fn submit_inputs(
    inputs: Inputs,
    force: bool,
    cx: &mut App,
) -> Task<std::sync::Arc<mandara_services::app_themes::apply::Report>> {
    // Decided as it is submitted, not when a command was admitted: work a
    // command deferred never exports once App templates is off.
    let on = crate::plugins::app_templates::on_in(&super::config(cx).read(cx).get().plugins, cx);
    let Some(inputs) = inputs.admitted(on) else {
        return Task::ready(localized(std::sync::Arc::new(mandara_services::app_themes::apply::Report {
            errors: [("export".into(), mandara_services::app_themes::worker::STOPPED.into())].into(),
            ..Default::default()
        })));
    };
    if cx.try_global::<AppThemeWorker>().is_none() {
        cx.set_global(AppThemeWorker::default());
    }
    let worker = &cx.global::<AppThemeWorker>().0;
    // An undo reads the settings as they are when it starts: these at
    // least, or newer ones the observer passes on.
    worker.settings(&super::config(cx).read(cx).get().integrations.app_themes);
    // An undo alone, or an export without the GTK 4 theme, writes no palette.
    let dark = (inputs.undo_only.is_none() && inputs.integrations.gtk4).then_some(inputs.palette.is_dark);
    let reply = worker.submit(inputs, force);
    let exports = palette_exports(cx);
    let turn = dark.map(|dark| exports.started(dark));
    follow(reply, exports, turn, cx)
}

/// The report of an export under way. The export goes on when its caller no
/// longer waits (a closed Studio page), so its `turn` ends without it.
fn follow(
    reply: async_channel::Receiver<Report>,
    exports: Arc<PaletteExports>,
    turn: Option<u64>,
    cx: &mut App,
) -> Task<Report> {
    let replaced = || {
        Arc::new(mandara_services::app_themes::apply::Report {
            errors: [("export".into(), "a newer app-theme request replaced this one".into())].into(),
            ..Default::default()
        })
    };
    let (caller, answer) = async_channel::bounded(1);
    cx.spawn(async move |cx| {
        let report = reply.recv().await.unwrap_or_else(|_| replaced());
        if let Some(turn) = turn {
            exports.finished(turn, !mandara_services::app_themes::worker::dropped(&report));
        }
        cx.update(|cx| cx.refresh_windows());
        let _ = caller.try_send(report);
    })
    .detach();
    cx.spawn(async move |_| localized(answer.recv().await.unwrap_or_else(|_| replaced())))
}

pub fn export_app_themes(
    palette: mandara_theme::MandaraPalette,
    cx: &mut App,
) -> Task<Vec<std::path::PathBuf>> {
    let report = submit(palette, false, cx);
    cx.spawn(async move |_| report.await.files.clone())
}

pub fn init_app_theme_sync(cx: &mut App) {
    let mut last: Option<Inputs> = None;
    let pending: Rc<RefCell<Option<Task<()>>>> = Rc::default();
    let exports = palette_exports(cx);
    let mut seen = Plugin::of(&super::config(cx).read(cx).get().plugins, cx);
    let mut startup = true;
    let mut hooks_then: Option<bool> = None;
    let on_change = Rc::new(RefCell::new(move |cx: &mut App| {
        let store = super::config(cx);
        let cfg = store.read(cx).get();
        let now = Plugin::of(&cfg.plugins, cx);
        let startup = std::mem::replace(&mut startup, false);
        if let Some(worker) = cx.try_global::<AppThemeWorker>() {
            worker.0.settings(&cfg.integrations.app_themes);
        }
        if std::mem::replace(&mut seen, now).switched_off(now) {
            // Stop what was queued or under way before the switch-off,
            // even when App templates is already back on: a fresh export
            // below then starts from the current palette.
            last = None;
            *pending.borrow_mut() = None;
            stop_app_theme_exports(cx);
        }
        exports.exporting(now.on && cfg.integrations.gtk4);
        if !now.on {
            // App templates is off: write nothing more (the files already
            // written stay), and export afresh once it is back on. Only
            // the undos of templates switched off are still owed.
            last = None;
            *pending.borrow_mut() = None;
            let hooks = cfg.integrations.app_themes.run_hooks;
            if owes_undos(startup, hooks_then.replace(hooks), hooks) {
                reconcile_app_themes(cx);
            }
            return;
        }
        hooks_then = None;
        let engine = mandara_core::theme_entity(cx);
        let engine = engine.read(cx);
        if last.as_ref().is_some_and(|last| {
            last.palette == *engine.target()
                && last.source == *engine.source()
                && last.adjustments == *engine.adjustments()
                && last.integrations == cfg.integrations
                && last.font_family == cfg.typography.ui_font
                && last.image == image(cfg, engine.is_dark())
        }) {
            return;
        }
        last = Some(inputs(engine.target().clone(), cx));
        let settle = if exports.behind(engine.target().is_dark) { SWITCH_SETTLE } else { SETTLE };
        *pending.borrow_mut() = Some(cx.spawn(async move |cx| {
            cx.background_executor().timer(settle).await;
            let task = cx.update(|cx| {
                // Never export for an App templates the observer hasn't
                // seen go off yet.
                let plugins = &super::config(cx).read(cx).get().plugins;
                crate::plugins::app_templates::on_in(plugins, cx).then(|| {
                    let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
                    export_app_themes(palette, cx)
                })
            });
            let Some(task) = task else {
                return;
            };
            let files = task.await;
            cx.update(|cx| crate::powerctl::hooks::templates_rendered(&files, cx));
        }));
    }));
    (on_change.borrow_mut())(cx);
    let on_theme = on_change.clone();
    cx.observe(&mandara_core::theme_entity(cx), move |_, cx| {
        (on_theme.borrow_mut())(cx)
    })
    .detach();
    cx.observe(&super::config(cx), move |_, cx| {
        (on_change.borrow_mut())(cx)
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::Plugin;

    /// A Studio page that closes stops waiting for its export, not the export.
    #[test]
    fn an_export_nobody_waits_for_still_counts() {
        type Job = (async_channel::Sender<super::Report>, std::sync::Arc<super::PaletteExports>);
        thread_local!(static JOB: std::cell::RefCell<Option<Job>> = const { std::cell::RefCell::new(None) });
        crate::test_app::run(&[
            |cx| {
                let exports = std::sync::Arc::<super::PaletteExports>::default();
                exports.exporting(true);
                let (worker, reply) = async_channel::bounded(1);
                let turn = exports.started(true);
                drop(super::follow(reply, exports.clone(), Some(turn), cx));
                assert!(!exports.ready(true));
                JOB.with(|job| *job.borrow_mut() = Some((worker, exports)));
            },
            |_| JOB.with(|job| assert!(job.borrow().as_ref().unwrap().0.try_send(super::Report::default()).is_ok())),
            |_| JOB.with(|job| assert!(job.borrow_mut().take().unwrap().1.ready(true))),
        ]);
    }

    /// A status holding a switch-off is translated once per status and
    /// language, not on every Studio frame.
    #[test]
    fn a_held_status_is_translated_once() {
        use mandara_services::app_themes::{apply::Report, worker::STOPPED};
        let cache = std::cell::RefCell::default();
        let raw = std::sync::Arc::new(Report { errors: [("export".into(), STOPPED.into())].into(), ..Default::default() });
        let first = super::shown(&cache, raw.clone(), mandara_i18n::Lang::En);
        assert!(!std::sync::Arc::ptr_eq(&first, &raw), "translated");
        assert!(std::sync::Arc::ptr_eq(&first, &super::shown(&cache, raw.clone(), mandara_i18n::Lang::En)), "the same frame after frame");
        assert!(!std::sync::Arc::ptr_eq(&first, &super::shown(&cache, raw.clone(), mandara_i18n::Lang::Fr)), "a new language translates again");
        let next = std::sync::Arc::new((*raw).clone());
        assert!(!std::sync::Arc::ptr_eq(&first, &super::shown(&cache, next, mandara_i18n::Lang::Fr)), "a new status too");
        let clean = std::sync::Arc::new(Report::default());
        assert!(std::sync::Arc::ptr_eq(&clean, &super::shown(&cache, clean.clone(), mandara_i18n::Lang::Fr)), "nothing to translate: no copy");
    }

    /// Off, the undos a stopped shell or disallowed setup commands left
    /// are done as the shell starts and when commands are allowed again,
    /// not on every change while off, nor at a switch-off.
    #[test]
    fn undos_are_owed_at_startup_and_when_commands_come_back() {
        use super::owes_undos;
        assert!(owes_undos(true, None, false) && owes_undos(true, None, true));
        assert!(!owes_undos(false, None, true), "a switch-off undoes what it stopped, nothing more");
        assert!(!owes_undos(false, Some(true), true) && !owes_undos(false, Some(false), false));
        assert!(owes_undos(false, Some(false), true), "commands allowed again");
        assert!(!owes_undos(false, Some(true), false), "commands switched off");
    }

    #[test]
    fn a_switch_off_is_seen_even_when_it_is_back_on() {
        let on = Plugin { on: true, offs: 0 };
        assert!(!on.switched_off(on));
        assert!(on.switched_off(Plugin { on: false, offs: 1 }));
        // Off and straight back on before the observer ran.
        assert!(on.switched_off(Plugin { on: true, offs: 1 }));
        // Staying off, or coming back on, is no new switch-off.
        let off = Plugin { on: false, offs: 1 };
        assert!(!off.switched_off(off));
        assert!(!off.switched_off(Plugin { on: true, offs: 1 }));
    }

    /// The desktop is told about a mode once its palette is on disk, or
    /// when none is written.
    #[test]
    fn a_mode_is_announced_once_its_palette_is_written() {
        let exports = super::PaletteExports::default();
        let (wake, woken) = async_channel::bounded(1);
        exports.wakes(wake);
        assert!(exports.ready(true) && exports.ready(false), "nothing is exported");
        let export = |dark| exports.finished(exports.started(dark), true);
        export(true);
        assert!(exports.ready(false), "still not");

        exports.exporting(true);
        assert!(!exports.ready(true) && !exports.ready(false) && !exports.behind(true), "not written yet");
        export(false);
        assert!(exports.ready(false) && !exports.ready(true) && exports.behind(true));
        assert!(woken.try_recv().is_ok());

        // Its files may be there already, before it is over.
        let dark = exports.started(true);
        assert!(!exports.ready(false) && !exports.ready(true) && exports.behind(false));
        assert!(exports.behind(true), "a change that follows the switch is as urgent, until dark is written");
        // Back to light at once: the replaced export's end says nothing.
        let light = exports.started(false);
        exports.finished(dark, true);
        assert!(!exports.ready(false) && !exports.ready(true) && woken.try_recv().is_err());
        exports.finished(light, true);
        assert!(exports.ready(false) && !exports.ready(true) && woken.try_recv().is_ok());

        // Dropped halfway: neither palette is known to be there.
        exports.finished(exports.started(true), false);
        assert!(!exports.ready(true) && !exports.ready(false) && woken.try_recv().is_err());

        export(true);
        assert!(exports.ready(true) && !exports.ready(false) && woken.try_recv().is_ok());
        exports.started(false);
        exports.exporting(false);
        assert!(exports.ready(false) && woken.try_recv().is_ok(), "switched off: nobody waits any longer");
    }
}
