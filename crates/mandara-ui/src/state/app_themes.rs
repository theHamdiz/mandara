//! Debounce theme exports without retaining configuration on animation frames;
//! nothing is exported while the App templates plugin is off.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Global, Task};
use mandara_services::app_themes::worker::{Inputs, Worker};

struct AppThemeWorker(Worker);
impl Global for AppThemeWorker {}

/// A theme crossfade or slider drag writes once after it settles.
const SETTLE_MILLIS: u64 = 600;
const SETTLE: Duration = Duration::from_millis(SETTLE_MILLIS);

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
        .map(|worker| localized(worker.0.status()))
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

/// App templates was switched off: the app-theme exports queued or under
/// way stop writing ([`Worker::stop_exports`]); `theme apps disable` undos
/// carry on.
pub fn stop_app_theme_exports(cx: &App) {
    if let Some(worker) = cx.try_global::<AppThemeWorker>() {
        worker.0.stop_exports();
    }
}

/// Whether App templates is on, and how often it has been switched off
/// (`plugins.switch_offs`, kept by the config store).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plugin {
    on: bool,
    offs: u32,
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
        cx.set_global(AppThemeWorker(Default::default()));
    }
    let reply = cx
        .global::<AppThemeWorker>()
        .0
        .submit(inputs, force);
    cx.spawn(async move |cx| {
        let report = reply.recv().await.unwrap_or_else(|_| {
            std::sync::Arc::new(mandara_services::app_themes::apply::Report {
                errors: [(
                    "export".into(),
                    "a newer app-theme request replaced this one".into(),
                )]
                .into(),
                ..Default::default()
            })
        });
        cx.update(|cx| cx.refresh_windows());
        localized(report)
    })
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
    let mut seen = Plugin::of(&super::config(cx).read(cx).get().plugins, cx);
    let on_change = Rc::new(RefCell::new(move |cx: &mut App| {
        let store = super::config(cx);
        let cfg = store.read(cx).get();
        let now = Plugin::of(&cfg.plugins, cx);
        if std::mem::replace(&mut seen, now).switched_off(now) {
            // Stop what was queued or under way before the switch-off,
            // even when App templates is already back on: a fresh export
            // below then starts from the current palette.
            last = None;
            *pending.borrow_mut() = None;
            stop_app_theme_exports(cx);
        }
        if !now.on {
            // App templates is off: write nothing more (the files already
            // written stay), and export afresh once it is back on.
            last = None;
            *pending.borrow_mut() = None;
            return;
        }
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
        *pending.borrow_mut() = Some(cx.spawn(async move |cx| {
            cx.background_executor().timer(SETTLE).await;
            let task = cx.update(|cx| {
                // Never export for an App templates the observer hasn't
                // seen go off yet.
                let plugins = &super::config(cx).read(cx).get().plugins;
                crate::plugins::app_templates::on_in(plugins, cx).then(|| {
                    export_app_themes(mandara_core::theme_entity(cx).read(cx).target().clone(), cx)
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
}
