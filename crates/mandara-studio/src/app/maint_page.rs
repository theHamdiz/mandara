//! Studio → Maintenance page: health checks with repairs, downloads,
//! storage, backups and factory reset (logic in [`crate::maintenance`]).
//!
//! The page belongs to the Maintenance plugin
//! (`mandara_ui::plugins::maintenance`). While it is off no check or
//! storage scan runs, and the page offers the plugin with "Back up now"
//! and "Factory reset" still below it, along with the result of the last
//! job. Its results are released the moment it goes off
//! (`plugin_release`), and a repair, download, removal or cache clean-up
//! still running finishes its current step, then stops: nothing after that
//! step runs and no check runs afterwards, but a step that finished still
//! sends its shell follow-ups, so other plugins match the files.
//! Backing up and factory reset aren't the plugin's (they work while it is
//! off), and neither is restoring a backup, so those always finish.

use mandara_ui::components::glass::Lit as _;
use mandara_ui::bidi::Bidi as _;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf, tr};
use mandara_services::models;
use mandara_theme::MandaraPalette;

use super::{StudioView, grouped};
use crate::maintenance::{self as m, CheckId, Health};
use crate::tokens::*;

/// Page state.
#[derive(Default)]
pub struct Maint {
    results: HashMap<CheckId, Health>,
    checking: bool,
    /// Running jobs by key (`check:Fonts`, `model:ocr-det`, `caches`, …)
    /// with their progress in per mille (`u32::MAX` = indeterminate).
    jobs: HashMap<String, Arc<AtomicU32>>,
    message: Option<(bool, String)>,
    reset_armed: Option<Instant>,
    cache_bytes: Option<u64>,
    backups: Vec<PathBuf>,
    generation: u64,
    icons: Option<Option<String>>,
    /// The stop flag of the plugin's jobs, set (and replaced by a fresh
    /// one) when Maintenance goes off. Each job holds its session's flag,
    /// so one started before a quick off and on still stops.
    session: Arc<AtomicBool>,
    /// The Qur'an's downloads as last read off the UI thread (`None`: not
    /// read yet), and the plugin's language and translation they were read
    /// for: a change of either reads them again.
    quran: Option<QuranDisk>,
    quran_for: Option<(mandara_i18n::Lang, String)>,
    quran_generation: u64,
}

/// What the Qur'an plugin has on disk, read in the background.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct QuranDisk {
    /// The text's and meanings' size, once the text is saved.
    installed: Option<u64>,
    /// The text is saved without the meaning the plugin wants.
    missing_meaning: bool,
}

impl QuranDisk {
    /// A few `stat`s and a directory listing: never on the UI thread.
    fn read(edition: Option<&str>) -> Self {
        use mandara_services::quran::store;
        Self { installed: store::installed_bytes(), missing_meaning: store::missing_meaning(edition) }
    }
}

/// The Qur'an row's state: what it shows as installed, and whether it
/// offers Resume (not while a Qur'an job runs: its one button shows the
/// progress).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QuranRow {
    installed: Option<u64>,
    done: bool,
    resume: bool,
}

fn quran_row(disk: Option<QuranDisk>, running: bool) -> QuranRow {
    let disk = disk.unwrap_or_default();
    let resume = disk.installed.is_some() && disk.missing_meaning;
    QuranRow { installed: disk.installed, done: disk.installed.is_some() && !resume, resume: resume && !running }
}

/// Whose a job is: stopped with the plugin, or kept running.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Runs {
    /// Checks, repairs, downloads and removals, cache clean-up.
    WithPlugin,
    /// Backing up and factory reset, offered while the plugin is off too,
    /// and restoring a backup: each one step that, once started, must
    /// finish with its shell follow-ups so the shell matches the files.
    Always,
}

/// What a running job is given: where to report progress (per mille,
/// `u32::MAX` = indeterminate) and the stop flag to check between steps.
struct Job {
    progress: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    /// Shell commands to send if it stops part-way: what a step it
    /// finished left on disk that the shell should read (no network work).
    on_stop: Vec<Vec<String>>,
}

impl Job {
    /// Reports `done` of `total`.
    fn report(&self, done: u64, total: u64) {
        self.progress.store(u32::try_from(done * PERMILLE / total.max(1)).unwrap_or(u32::MAX - 1), Ordering::Relaxed);
    }

    /// Ends the job before its next step once Maintenance is off.
    fn step(&self) -> Result<(), String> {
        if self.stop.load(Ordering::Acquire) { Err(models::STOPPED.into()) } else { Ok(()) }
    }
}

/// What a finished job leaves behind.
#[derive(Debug, PartialEq)]
struct Settled {
    /// Shown on the page, on or off: success, and the text.
    message: (bool, String),
    /// Shell commands to send now: also once the session ended, when the
    /// job finished its step (they tell other plugins what changed on
    /// disk, such as the Qur'an's removed files).
    followups: Vec<Vec<String>>,
    /// Whether to re-check afterwards (not once the session ended).
    recheck: bool,
}

/// Settles a job's `result`. When its session `ended` (Maintenance was
/// switched off while it ran) its message still shows (a stop says why)
/// and it starts no check; a step that finished still sends its shell
/// follow-ups, so the shell matches the files it changed, and a job
/// stopped part-way sends its `on_stop` ones.
fn settle(result: Result<(String, Vec<Vec<String>>), String>, ended: bool, on_stop: Vec<Vec<String>>) -> Settled {
    match result {
        Ok((msg, followups)) => Settled { message: (true, msg), followups, recheck: !ended },
        Err(e) if ended && e == models::STOPPED => Settled { message: (false, t("Maintenance was switched off, so the job stopped after its current step").into()), followups: on_stop, recheck: false },
        Err(e) => Settled { message: (false, e), followups: Vec::new(), recheck: !ended },
    }
}

/// The Qur'an plugin's own language (its `language` setting, else the
/// shell's) and chosen translation, as the plugin reads them.
fn quran_language(cfg: &mandara_config::ShellConfig) -> (mandara_i18n::Lang, &str) {
    use mandara_ui::plugins::plugin_lang;
    let lang = plugin_lang::resolved(plugin_lang::own_language(cfg.plugins.setting_str("quran", "language").unwrap_or(plugin_lang::FOLLOW)));
    (lang, cfg.plugins.setting_str("quran", "translation").unwrap_or(""))
}

/// The meaning edition the Qur'an plugin shows for `cfg`, which its
/// download fetches.
fn quran_edition(cfg: &mandara_config::ShellConfig) -> Option<String> {
    let (lang, chosen) = quran_language(cfg);
    mandara_services::quran::meaning_edition(lang.code(), chosen)
}

/// Downloads the Qur'an's text, then `edition`'s meaning. Stopped once the
/// text is saved, it is kept, and the shell is told to load what is saved
/// (`quran load`, which downloads nothing): a Qur'an plugin left removed
/// reads the text, and Studio offers to resume the meaning.
fn quran_download(job: &mut Job, edition: Option<&str>) -> Result<(String, Vec<Vec<String>>), String> {
    use mandara_services::quran::store;
    job.on_stop = vec![vec!["quran".into(), "load".into()]];
    store::ensure_until(edition, &job.stop, &|pr: store::Progress| job.report(pr.done, pr.total))?;
    Ok((t("The Qur'an is downloaded").into(), vec![vec!["quran".into(), "download".into()]]))
}

impl Maint {
    /// Entering the page (or a new icon theme): the checks run again, and
    /// the Qur'an's files are read again too, since the shell downloads and
    /// removes them on its own.
    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.results.clear();
        self.quran_for = None;
    }

    /// Whether the Qur'an's files need reading for the plugin's language
    /// and translation `now`: they changed, or a visit or a recheck asked
    /// for a fresh read. Compared without allocating.
    fn quran_stale(&mut self, now: (mandara_i18n::Lang, &str)) -> bool {
        let fresh = self.quran_for.as_ref().is_some_and(|(lang, chosen)| (*lang, chosen.as_str()) == now);
        if !fresh {
            self.quran_for = Some((now.0, now.1.to_string()));
        }
        !fresh
    }

    /// Lets go of the results, storage figures and backup list (with their
    /// storage); a check still running is made stale, and the plugin's jobs
    /// still running stop after their current step. The last job's message
    /// stays: the page shows it while the plugin is off.
    fn release(&mut self) {
        self.session.store(true, Ordering::Release);
        self.session = Arc::default();
        self.invalidate();
        self.results = HashMap::new();
        self.cache_bytes = None;
        self.backups = Vec::new();
        self.icons = None;
        self.quran = None;
        self.quran_for = None;
        self.quran_generation = self.quran_generation.wrapping_add(1);
    }

    /// Discard results from a check that started before the page was invalidated.
    fn finish(&mut self, generation: u64, results: HashMap<CheckId, Health>) -> bool {
        self.checking = false;
        if generation != self.generation { return false; }
        self.results = results;
        true
    }

    /// Offer bulk repair only when a failing check has an automatic repair path.
    fn can_repair(&self, compositor: bool, missing_models: bool) -> bool {
        missing_models
            || self
                .results
                .iter()
                .any(|(id, health)| can_auto_repair(*id, health, compositor))
    }
}

/// Whether a check row offers its action button. A broken `AppThemes` ledger
/// is left for manual recovery so `theme export` doesn't loop on a refused
/// ownership record; `Icons` still offers its "Themes" shortcut.
fn can_fix_row(id: CheckId, health: &Health, compositor: bool) -> bool {
    !health.is_ok()
        && !(id == CheckId::AppThemes && matches!(health, Health::Broken(_)))
        && (!matches!(
            id,
            CheckId::CompositorInclude
                | CheckId::CompositorDropIn
                | CheckId::CompositorConflicts
        ) || compositor)
}

/// Whether "Repair all" can run `id` automatically.
fn can_auto_repair(id: CheckId, health: &Health, compositor: bool) -> bool {
    id != CheckId::Icons && can_fix_row(id, health, compositor)
}

fn run_ipc(cx: &App, commands: Vec<Vec<String>>) {
    if let Some(ipc) = cx.try_global::<crate::perf::ShellIpc>().cloned() {
        std::thread::spawn(move || {
            for c in commands {
                if let Err(err) = (ipc.0)(c.clone()) {
                    tracing::warn!("maintenance: `{}` failed: {err}", c.join(" "));
                }
            }
        });
    }
}

/// Wait after a fix's follow-up commands before re-checking, so the shell
/// has acted on them.
const FOLLOWUP_SETTLE: Duration = Duration::from_millis(1200);
/// Repaint interval while a job reports progress.
const JOB_REPAINT: Duration = Duration::from_millis(200);
/// Job progress is reported in thousandths.
const PERMILLE: u64 = 1000;
const PERCENT: u64 = 100;
/// "Factory reset" needs a second click within this long.
const RESET_ARM_WINDOW: Duration = Duration::from_secs(5);
/// Most recent backups listed.
const BACKUPS_SHOWN: usize = 5;

/// Look of a maintenance pill button.
#[derive(Copy, Clone, PartialEq, Eq)]
enum ButtonKind {
    Primary,
    Tonal,
    Danger,
    /// A destructive action waiting for its confirming second click.
    DangerArmed,
}

fn human(bytes: u64) -> String {
    mandara_ui::widgets::system::format_bytes(bytes)
}

impl StudioView {
    /// Maintenance was switched off or removed: let go of the last checks,
    /// storage figures and backup list. A check still running finishes
    /// into a stale generation and is dropped; a repair, download, removal
    /// or cache clean-up finishes its current step, then stops. Nothing
    /// runs again while it is off.
    pub(super) fn release_maintenance(&mut self, _: &mut Context<Self>) {
        self.maint.release();
    }

    /// Re-runs every check (and refreshes storage + backups).
    pub(super) fn maint_refresh(&mut self, cx: &mut Context<Self>) {
        // "Run checks" and the recheck after a job read the Qur'an's files
        // again too (on the next frame, off the UI thread).
        self.maint.quran_for = None;
        if self.maint.checking || !maintenance_on(cx) {
            return;
        }
        self.maint.checking = true;
        let generation = self.maint.generation;
        let fonts = cx.text_system().all_font_names();
        let icons = mandara_ui::state::config(cx).read(cx).get().appearance.icon_theme.clone();
        let task = cx.background_executor().spawn(async move {
            let results: HashMap<CheckId, Health> = CheckId::ALL.iter().map(|id| (*id, if *id == CheckId::Icons { m::icon_theme(icons.as_deref()) } else { m::check(*id, &fonts) })).collect();
            (results, m::cache_size(), m::backups())
        });
        cx.spawn(async move |this, cx| {
            let (results, cache, backups) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.maint.finish(generation, results) {
                    this.maint.cache_bytes = Some(cache);
                    this.maint.backups = backups;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Reads the Qur'an's downloads in the background for the plugin's
    /// current edition; an answer for an earlier visit or edition is
    /// dropped.
    fn maint_quran_disk(&mut self, cx: &mut Context<Self>) {
        self.maint.quran_generation = self.maint.quran_generation.wrapping_add(1);
        let generation = self.maint.quran_generation;
        let edition = quran_edition(mandara_ui::state::config(cx).read(cx).get());
        let task = cx.background_executor().spawn(async move { QuranDisk::read(edition.as_deref()) });
        cx.spawn(async move |this, cx| {
            let disk = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.maint.quran_generation == generation {
                    this.maint.quran = Some(disk);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Runs `work` in the background under `key`, showing progress, then
    /// the message and any shell follow-ups; re-checks afterwards. A job
    /// that [`Runs::WithPlugin`] starts only while Maintenance is on and,
    /// once it goes off, finishes its current step and stops (see
    /// [`settle`]).
    fn maint_job(&mut self, key: String, runs: Runs, cx: &mut Context<Self>, work: impl FnOnce(&mut Job) -> Result<(String, Vec<Vec<String>>), String> + Send + 'static) {
        if self.maint.jobs.contains_key(&key) || (runs == Runs::WithPlugin && !maintenance_on(cx)) {
            return;
        }
        let progress = Arc::new(AtomicU32::new(u32::MAX));
        self.maint.jobs.insert(key.clone(), progress.clone());
        let stop = match runs {
            Runs::WithPlugin => self.maint.session.clone(),
            Runs::Always => Arc::default(),
        };
        let mut job = Job { progress, stop: stop.clone(), on_stop: Vec::new() };
        let task = cx.background_executor().spawn(async move {
            let result = job.step().and_then(|()| work(&mut job));
            (result, job.on_stop)
        });
        // Repaint while it runs so progress moves.
        cx.spawn({
            let key = key.clone();
            async move |this, cx| loop {
                cx.background_executor().timer(JOB_REPAINT).await;
                let running = this.update(cx, |this, cx| {
                    cx.notify();
                    this.maint.jobs.contains_key(&key)
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let (result, on_stop) = task.await;
            let Ok(settled) = this.update(cx, |this, cx| {
                this.maint.jobs.remove(&key);
                if key == "quran" && maintenance_on(cx) {
                    this.maint_quran_disk(cx);
                }
                let settled = settle(result, stop.load(Ordering::Acquire), on_stop);
                this.maint.message = Some(settled.message.clone());
                run_ipc(cx, settled.followups.clone());
                cx.notify();
                settled
            }) else {
                return;
            };
            if !settled.recheck {
                return;
            }
            // Give the shell a moment to act on follow-ups before re-checking.
            if !settled.followups.is_empty() {
                cx.background_executor().timer(FOLLOWUP_SETTLE).await;
            }
            // Switched off (and maybe back on) while the shell settled.
            if stop.load(Ordering::Acquire) {
                return;
            }
            let _ = this.update(cx, |this, cx| this.maint_refresh(cx));
        })
        .detach();
        cx.notify();
    }

    /// Run one repair in the background and refresh its diagnostic afterward.
    fn maint_fix(&mut self, id: CheckId, cx: &mut Context<Self>) {
        if id == CheckId::Icons {
            self.show(crate::registry::Section::Themes, cx);
            return;
        }
        let fonts = cx.text_system().all_font_names();
        self.maint_job(format!("check:{id:?}"), Runs::WithPlugin, cx, move |job| m::fix(id, &fonts, &job.stop, &|done, total| job.report(done, total)));
    }

    /// Repair eligible checks; icon-theme choices remain an explicit Themes action.
    fn maint_repair_all(&mut self, cx: &mut Context<Self>) {
        let compositor = mandara_compositor::detected().is_some();
        let broken: Vec<CheckId> = CheckId::ALL
            .iter()
            .copied()
            .filter(|id| {
                self.maint
                    .results
                    .get(id)
                    .is_some_and(|h| can_auto_repair(*id, h, compositor))
            })
            .collect();
        for id in broken {
            self.maint_fix(id, cx);
        }
        let missing_models: Vec<&'static models::Model> = {
            let screenshot_enabled = screenshot_on(cx);
            let cfg = mandara_ui::state::config(cx).read(cx).get();
            required_models(cfg, screenshot_enabled).filter(|m| !m.installed()).collect()
        };
        for model in missing_models {
            self.maint_model(model.id, true, cx);
        }
    }

    fn maint_model(&mut self, id: &'static str, download: bool, cx: &mut Context<Self>) {
        self.maint_job(format!("model:{id}"), Runs::WithPlugin, cx, move |job| {
            let model = models::find(id).ok_or(t("unknown model"))?;
            if download {
                model.download_until(&job.stop, &|done, total| job.report(done, total))?;
                Ok((tf("{model} installed", &[("model", &tr(model.title))]), Vec::new()))
            } else {
                model.remove()?;
                Ok((tf("{model} removed", &[("model", &tr(model.title))]), Vec::new()))
            }
        });
    }

    /// Downloads or removes the Qur'an plugin's text and meaning here, then
    /// lets the shell load (or forget) them.
    fn maint_quran(&mut self, download: bool, cx: &mut Context<Self>) {
        use mandara_services::quran::store;
        self.maint_job("quran".into(), Runs::WithPlugin, cx, move |job| {
            if download {
                let cfg = mandara_config::ConfigStore::open_default().map(|s| s.snapshot()).unwrap_or_default();
                quran_download(job, quran_edition(&cfg).as_deref())
            } else {
                let freed = store::remove()?;
                Ok((tf("The Qur'an's downloads are removed ({size})", &[("size", &human(freed))]), vec![vec!["quran".into(), "remove".into()]]))
            }
        });
    }

    /// Refresh diagnostics after relevant settings change and show actions per check.
    pub(super) fn maintenance(&mut self, p: &MandaraPalette, window: &mut gpui::Window, cx: &mut Context<Self>) -> AnyElement {
        let on = maintenance_on(cx);
        if on {
            let icons = mandara_ui::state::config(cx).read(cx).get().appearance.icon_theme.clone();
            if self.maint.icons.as_ref() != Some(&icons) {
                self.maint.invalidate();
                self.maint.icons = Some(icons);
            }
            if self.maint.results.is_empty() && !self.maint.checking {
                self.maint_refresh(cx);
            }
            // The Qur'an's files: read on each visit and recheck, and again
            // when the plugin's language or translation changes.
            let stale = {
                let cfg = mandara_ui::state::config(cx).read(cx).get();
                self.maint.quran_stale(quran_language(cfg))
            };
            if stale {
                self.maint_quran_disk(cx);
            }
        }
        let stack = self.stack_rows;
        let mono = mandara_ui::fonts::fonts(cx).mono.clone();
        let jobs = self.maint.jobs.clone();
        // A pill button; shows progress while its job runs.
        let button = |id: String, label: String, job: Option<&String>, kind: ButtonKind| {
            let running = job.and_then(|k| jobs.get(k)).map(|a| a.load(Ordering::Relaxed));
            let (bg, fg) = match kind {
                ButtonKind::Primary => (p.primary, p.on_primary),
                ButtonKind::Danger => (p.urgent_coral.with_alpha(ALPHA_14), p.urgent_coral),
                ButtonKind::DangerArmed => (p.urgent_coral, p.on_primary),
                ButtonKind::Tonal => (p.on_surface.with_alpha(ALPHA_8), p.on_surface),
            };
            let text = match running {
                Some(u32::MAX) => t("Working…").to_string(),
                Some(pm) => format!("{}%", pm / (PERMILLE / PERCENT) as u32),
                None => label,
            };
            div()
                .id(SharedString::from(id))
                .h(px(DIM_30_PX))
                .px(px(SPACE_12_PX))
                .rounded_full()
                .row()
                .items_center()
                .flex_none()
                .bg(bg.hsla())
                .text_color(fg.hsla())
                .text_size(px(TEXT_12_5_PX))
                .font_weight(FontWeight::MEDIUM)
                .when(running.is_none(), |el| el.cursor_pointer().hover(|s| s.opacity(ALPHA_85)))
                .lit_button(DIM_30_PX)
                .when(running.is_some(), |el| el.opacity(ALPHA_75))
                .child(text)
        };
        let health = |h: Option<&Health>| {
            let (label, color) = match h {
                Some(Health::Ok(_)) => (t("OK"), p.success_emerald),
                Some(Health::Warn(_)) => (t("Attention"), p.warning_amber),
                Some(Health::Broken(_)) => (t("Broken"), p.urgent_coral),
                None => (t("Checking"), p.on_surface_variant),
            };
            grouped::status(label, color, p)
        };
        let presence = |installed: bool| if installed { grouped::status(t("Installed"), p.success_emerald, p) } else { grouped::status(t("Not installed"), p.on_surface.with_alpha(ALPHA_30), p) };

        // Backing up and factory reset never wait for the plugin.
        let backup_row = |armed: bool, cx: &mut Context<Self>| -> AnyElement {
            grouped::row(Some("download"), t("Backups & factory reset"))
                .caption(t("Backups copy ~/.config/mandara. Factory reset backs up first, then restores every default."))
                .wrap()
                .trailing(button("maint-backup".into(), t("Back up now").into(), Some(&"backup".to_string()), ButtonKind::Tonal).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.maint_job("backup".into(), Runs::Always, cx, |_| m::backup_now("manual").map(|p| (tf("Backed up to {folder}", &[("folder", &p.display())]), Vec::new())));
                })))
                .trailing(button("maint-reset".into(), if armed { t("Click again to reset").into() } else { t("Factory reset").into() }, Some(&"reset".to_string()), if armed { ButtonKind::DangerArmed } else { ButtonKind::Danger }).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if this.maint.reset_armed.is_some_and(|t| t.elapsed() < RESET_ARM_WINDOW) {
                        this.maint.reset_armed = None;
                        this.maint_job("reset".into(), Runs::Always, cx, |_| m::factory_reset().map(|(b, f)| (tf("Defaults restored — your old setup is in {folder}", &[("folder", &b.display())]), f)));
                    } else {
                        this.maint.reset_armed = Some(Instant::now());
                        cx.notify();
                    }
                })))
                .render(stack, mono.clone(), p)
        };
        let armed = self.maint.reset_armed.is_some_and(|t| t.elapsed() < RESET_ARM_WINDOW);
        // The last job's result (a backup's folder, a reset's or a stopped
        // job's outcome, any error), whether the plugin is on or off.
        let message = self.maint.message.as_ref().map(|(ok, msg)| super::form::note(msg, !ok, p));
        if !on {
            let gate = self.plugin_gate(mandara_ui::plugins::maintenance::ID, &MAINTENANCE_GATE, p, window, cx);
            let backups = grouped::section(grouped::header(t("Storage & backups"), None, Vec::new(), p), grouped::group(vec![backup_row(armed, cx)], true, p));
            return div().row().flex_col().gap(px(GROUP_SECTION_GAP_PX)).child(gate).children(message).child(backups).into_any_element();
        }

        // ── Overview ──────────────────────────────────────────────────────
        let missing_models = {
            let screenshot_enabled = screenshot_on(cx);
            let cfg = mandara_ui::state::config(cx).read(cx).get();
            required_models(cfg, screenshot_enabled).filter(|m| !m.installed()).count()
        };
        let compositor = mandara_compositor::detected().is_some();
        let issues = self.maint.results.values().filter(|h| !h.is_ok()).count() + missing_models;
        let can_repair = self.maint.can_repair(compositor, missing_models > 0);
        let all_good = !self.maint.results.is_empty() && issues == 0;
        let tone = if all_good { p.success_emerald } else { p.warning_amber };
        let summary = if self.maint.checking && self.maint.results.is_empty() {
            t("Checking your installation…").to_string()
        } else if all_good {
            t("Everything looks healthy").to_string()
        } else if issues == 1 {
            t("1 thing to look at").to_string()
        } else {
            tf("{n} things to look at", &[("n", &issues)])
        };
        let hero = grouped::group(
            vec![div()
                .w_full()
                .p(px(if stack { SPACE_16_PX } else { SPACE_20_PX }))
                .row()
                .flex_wrap()
                .items_center()
                .gap(px(SPACE_16_PX))
                .child(crate::app::grouped::mark_large(if all_good { "check" } else { "refresh" }, tone))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(DIM_200_PX))
                        .row()
                        .flex_col()
                        .gap(px(SPACE_3_PX))
                        .child(div().text_size(px(TEXT_17_PX)).font_weight(FontWeight::SEMIBOLD).child(summary))
                        .child(div().text_size(px(TEXT_12_5_PX)).text_color(p.on_surface_variant.hsla()).child(mandara_ui::bidi::paragraph(t("Config, compositor integration, app themes, fonts, plugin folders and downloadable models.")))),
                )
                .child(button("maint-check".into(), if self.maint.checking { t("Checking…").into() } else { t("Run checks").into() }, None, ButtonKind::Tonal).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.maint_refresh(cx))))
                .when(can_repair && !self.maint.results.is_empty(), |el| el.child(button("maint-repair".into(), t("Repair all").into(), None, ButtonKind::Primary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.maint_repair_all(cx)))))
                .into_any_element()],
            false,
            p,
        );

        // ── Checks ────────────────────────────────────────────────────────
        let mut checks = Vec::with_capacity(CheckId::ALL.len());
        for id in CheckId::ALL {
            let h = self.maint.results.get(&id).cloned();
            let key = format!("check:{id:?}");
            let fixable = h.as_ref().is_some_and(|h| can_fix_row(id, h, compositor));
            let row = grouped::row(Some(id.icon()), tr(id.title())).caption(h.as_ref().map(|h| h.detail().to_string()).unwrap_or_default()).wrap().trailing(health(h.as_ref()));
            let row = if fixable { row.trailing(button(format!("fix-{id:?}"), tr(id.fix_label()), Some(&key), ButtonKind::Tonal).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.maint_fix(id, cx)))) } else { row };
            checks.push(row.render(stack, mono.clone(), p));
        }
        let checks = grouped::section(grouped::header(t("Health checks"), Some(t("Each repair is safe: your compositor config only ever gets one include line, with a backup.").into()), Vec::new(), p), grouped::group(checks, true, p));

        // ── Downloads ─────────────────────────────────────────────────────
        let mut downloads = Vec::new();
        for model in models::MODELS.iter().filter(|model| !mandara_services::command_agent::models::ALL.iter().any(|agent| agent.id == model.id)) {
            let installed = model.installed();
            let key = format!("model:{}", model.id);
            let id = model.id;
            let action = if installed {
                button(format!("rm-{id}"), t("Remove").into(), Some(&key), ButtonKind::Tonal).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.maint_model(id, false, cx)))
            } else {
                button(format!("dl-{id}"), t("Download").into(), Some(&key), ButtonKind::Primary).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.maint_model(id, true, cx)))
            };
            downloads.push(grouped::row(Some(model.icon), tr(model.title)).caption(format!("{} · {}", tr(model.purpose), human(model.download_size()))).trailing(presence(installed)).trailing(action).render(stack, mono.clone(), p));
        }

        // The Hadith plugin's library (downloaded by the shell, which hears
        // about a removal through its status command).
        let (collections, bytes) = mandara_services::hadith::store::summary();
        let installed = collections > 0;
        let key = "hadith-library".to_string();
        let caption = if installed {
            format!("{} · {}", tf("{n} collections from hadith-api (public domain)", &[("n", &collections)]), human(bytes))
        } else {
            t("Collections the Hadith plugin downloads from hadith-api (public domain)").to_string()
        };
        let action = if installed {
            button("rm-hadith".into(), t("Remove").into(), Some(&key), ButtonKind::Tonal).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.maint_job("hadith-library".into(), Runs::WithPlugin, cx, |_| {
                    let freed = mandara_services::hadith::store::remove_all()?;
                    Ok((tf("Hadith library removed · {size} freed", &[("size", &human(freed))]), vec![vec!["hadith".into(), "status".into()]]))
                });
            }))
        } else {
            button("dl-hadith".into(), t("Download").into(), Some(&key), ButtonKind::Primary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.maint_job("hadith-library".into(), Runs::WithPlugin, cx, |_| Ok((t("Downloading in the Hadith panel").to_string(), vec![vec!["hadith".into(), "download".into()]])));
            }))
        };
        downloads.push(grouped::row(Some("hadith"), t("Hadith library")).caption(caption).trailing(presence(installed)).trailing(action).render(stack, mono.clone(), p));
        // The Qur'an plugin's text and meaning (downloaded, never bundled).
        {
            use mandara_services::quran::store;
            let key = "quran".to_string();
            // The text saved without its meaning (a download stopped
            // part-way): offered to resume, and to remove.
            let QuranRow { installed, done, resume } = quran_row(self.maint.quran, self.maint.jobs.contains_key(&key));
            let size = installed.unwrap_or(store::META_BYTES + store::TEXT_BYTES + store::MEANING_BYTES);
            let mut row = grouped::row(Some("book"), t("Qur'an")).caption(format!("{} · {}", t("The Tanzil text and its meaning, for the Qur'an plugin (api.alquran.cloud)"), human(size))).trailing(presence(done));
            if resume {
                row = row.trailing(button("resume-quran".into(), t("Resume").into(), Some(&key), ButtonKind::Primary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.maint_quran(true, cx))));
            }
            let action = if installed.is_some() {
                button("rm-quran".into(), t("Remove").into(), Some(&key), ButtonKind::Tonal).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.maint_quran(false, cx)))
            } else {
                button("dl-quran".into(), t("Download").into(), Some(&key), ButtonKind::Primary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.maint_quran(true, cx)))
            };
            downloads.push(row.trailing(action).render(stack, mono.clone(), p));
        }
        let downloads = grouped::section(grouped::header(t("Downloads"), Some(t("Models for copying text from screenshots and for the wallpaper depth effect's model mode. From Hugging Face, all Apache-2.0; the depth model downloads only when you pick that mode.").into()), Vec::new(), p), grouped::group(downloads, true, p));

        // ── Storage, backups & reset ──────────────────────────────────────
        let mut storage = vec![
            grouped::row(Some("disk"), t("Caches"))
                .caption(t("Thumbnails and Wallhaven previews; they rebuild on demand."))
                .trailing(div().font_features(mandara_ui::fonts::tabular_nums()).text_size(px(TEXT_12_5_PX)).text_color(p.on_surface_variant.hsla()).child(self.maint.cache_bytes.map(human).unwrap_or_else(|| "…".into())))
                .trailing(button("maint-cache".into(), t("Clear").into(), Some(&"caches".to_string()), ButtonKind::Tonal).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.maint_job("caches".into(), Runs::WithPlugin, cx, |_| m::clear_caches().map(|freed| (tf("Freed {size}", &[("size", &human(freed))]), Vec::new())));
                })))
                .render(stack, mono.clone(), p),
            backup_row(armed, cx),
        ];
        for (i, b) in self.maint.backups.iter().take(BACKUPS_SHOWN).enumerate() {
            let name = b.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let path = b.clone();
            storage.push(
                grouped::row(Some("clock"), name)
                    .trailing(button(format!("restore-{i}"), t("Restore").into(), Some(&format!("restore:{i}")), ButtonKind::Tonal).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let path = path.clone();
                        this.maint_job(format!("restore:{i}"), Runs::Always, cx, move |_| m::restore(&path).map(|f| (t("Backup restored").to_string(), f)));
                    })))
                    .render(false, mono.clone(), p),
            );
        }
        let storage = grouped::section(grouped::header(t("Storage & backups"), None, Vec::new(), p), grouped::group(storage, true, p));

        div().row().flex_col().gap(px(GROUP_SECTION_GAP_PX)).child(div().row().flex_col().gap(px(BENTO_GAP_PX)).child(hero).children(message)).child(checks).child(downloads).child(storage).into_any_element()
    }
}

/// Whether the Maintenance plugin is on (its registry's word).
fn maintenance_on(cx: &App) -> bool {
    let plugins = &mandara_ui::state::config(cx).read(cx).get().plugins;
    cx.try_global::<mandara_plugins::PluginRegistry>().map_or_else(|| mandara_ui::plugins::maintenance::on(plugins), |r| r.is_enabled(mandara_ui::plugins::maintenance::ID, plugins))
}

/// Whether the Screenshot plugin is on (its registry's word).
fn screenshot_on(cx: &App) -> bool {
    let plugins = &mandara_ui::state::config(cx).read(cx).get().plugins;
    cx.try_global::<mandara_plugins::PluginRegistry>().map_or_else(|| mandara_ui::plugins::screenshot::on(plugins), |r| r.is_enabled(mandara_ui::plugins::screenshot::ID, plugins))
}

/// Models Maintenance expects for `cfg` (counted in the overview and
/// fetched by "Repair all"). OCR models follow the Screenshot plugin's
/// `ocr_language` choice (and aren't required while Screenshot is off);
/// any other non-on-demand model stays required.
fn required_models(
    cfg: &mandara_config::ShellConfig,
    screenshot_enabled: bool,
) -> impl Iterator<Item = &'static models::Model> {
    use mandara_services::ocr;
    let script = screenshot_enabled.then(|| {
        let lang = cfg
            .plugins
            .setting_str(mandara_ui::plugins::screenshot::ID, "ocr_language")
            .unwrap_or("auto");
        ocr::Script::parse(lang)
    });
    models::MODELS.iter().filter(move |m| {
        if ocr::is_model(m.id) {
            script.is_some_and(|s| s.needs_model(m.id))
        } else {
            !m.on_demand
        }
    })
}

const MAINTENANCE_GATE: super::plugin_gate::Gate = super::plugin_gate::Gate {
    will: &[
        mandara_i18n::tk("Checks your installation when you open this page, and repairs what it can safely"),
        mandara_i18n::tk("Downloads optional models and data, and clears caches you no longer need"),
    ],
    wont: &[mandara_i18n::tk("Run a check while it's off, or keep you from backing up or resetting")],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_previous_visit_cannot_restore_a_stale_health_warning() {
        let mut state = Maint { checking: true, results: HashMap::from([(CheckId::Icons, Health::Warn("old theme".into()))]), ..Default::default() };
        let old = state.generation;
        state.invalidate();
        assert!(state.results.is_empty());
        assert!(!state.finish(old, HashMap::from([(CheckId::Icons, Health::Warn("old theme".into()))])));
        assert!(!state.checking && state.results.is_empty());
        assert!(state.finish(state.generation, HashMap::from([(CheckId::Icons, Health::Ok("new theme".into()))])));
        assert!(state.results[&CheckId::Icons].is_ok());
    }

    /// The download and Resume follow the Qur'an plugin's own language, not
    /// Studio's.
    #[test]
    fn the_quran_edition_follows_the_plugins_own_language() {
        let mut cfg = mandara_config::ShellConfig::default();
        let quran = |toml: &str| toml::from_str::<toml::Table>(toml).unwrap();
        cfg.plugins.settings.insert("quran".into(), quran("language = \"fr\""));
        let fr = quran_edition(&cfg).unwrap();
        assert!(fr.starts_with("fr."), "{fr}");
        assert_eq!(quran_language(&cfg).0, mandara_i18n::Lang::from_code("fr").unwrap());
        // Its chosen translation in that language is kept.
        cfg.plugins.settings.insert("quran".into(), quran("language = \"fr\"\ntranslation = \"fr.other\""));
        assert_eq!(quran_edition(&cfg).as_deref(), Some("fr.other"));
    }

    /// Resume only for a text saved without its meaning, and never beside
    /// a running Qur'an job, whose one button shows the progress.
    #[test]
    fn the_quran_row_offers_resume_once_and_not_while_it_runs() {
        let stopped = Some(QuranDisk { installed: Some(4096), missing_meaning: true });
        assert_eq!(quran_row(stopped, false), QuranRow { installed: Some(4096), done: false, resume: true });
        assert!(!quran_row(stopped, true).resume, "a running download shows its progress once");
        let whole = Some(QuranDisk { installed: Some(8192), missing_meaning: false });
        assert_eq!(quran_row(whole, false), QuranRow { installed: Some(8192), done: true, resume: false });
        assert_eq!(quran_row(None, false), QuranRow { installed: None, done: false, resume: false }, "not read yet");
    }

    /// The shell downloads or removes the Qur'an on its own (its panel,
    /// `mandara msg quran …`) or finishes a language's meaning later:
    /// entering the page reads the files again, and so does "Run checks".
    #[test]
    fn entering_the_page_reads_the_quran_files_again() {
        let mut state = Maint::default();
        let now = (mandara_i18n::Lang::En, "en.sahih");
        assert!(state.quran_stale(now), "the first visit reads");
        assert!(!state.quran_stale(now), "a redraw doesn't");
        assert!(state.quran_stale((mandara_i18n::Lang::Fr, "")), "a new language does");
        let now = (mandara_i18n::Lang::Fr, "");
        assert!(!state.quran_stale(now));
        state.invalidate();
        assert!(state.quran_stale(now), "coming back to the page reads again");
    }

    #[test]
    fn switching_maintenance_off_lets_go_of_everything_it_found() {
        let mut state = Maint { checking: true, results: HashMap::from([(CheckId::Fonts, Health::Warn("missing".into()))]), cache_bytes: Some(4096), backups: vec!["/backups/a".into()], icons: Some(None), quran: Some(QuranDisk::default()), quran_for: Some((mandara_i18n::Lang::En, "en.sahih".into())), ..Default::default() };
        let running = state.generation;
        let reading = state.quran_generation;
        state.release();
        assert!(state.quran.is_none() && state.quran_for.is_none() && state.quran_generation != reading, "the Qur'an's files are read again on the next visit");
        assert!(state.results.is_empty() && state.results.capacity() == 0);
        assert!(state.cache_bytes.is_none() && state.backups.capacity() == 0 && state.icons.is_none());
        // The check that was running lands in a stale generation.
        assert!(!state.finish(running, HashMap::from([(CheckId::Fonts, Health::Warn("missing".into()))])));
        assert!(state.results.is_empty() && !state.checking);
    }

    /// A repair, download or removal running when Maintenance goes off
    /// stops at its next step, even if the plugin is straight back on; jobs
    /// started afterwards run.
    #[test]
    fn switching_maintenance_off_stops_its_running_jobs_after_their_step() {
        let mut state = Maint::default();
        let job = |state: &Maint| Job { progress: Arc::default(), stop: state.session.clone(), on_stop: Vec::new() };
        let running = job(&state);
        assert_eq!(running.step(), Ok(()));
        state.release();
        assert_eq!(running.step(), Err(models::STOPPED.to_string()), "the next step doesn't start");
        // Back on: a new job has a session of its own.
        let next = job(&state);
        assert_eq!(next.step(), Ok(()));
        assert_eq!(running.step(), Err(models::STOPPED.to_string()), "the old one stays stopped");
        // A backup or factory reset never holds the plugin's flag.
        let always = Job { progress: Arc::default(), stop: Arc::default(), on_stop: Vec::new() };
        state.release();
        assert_eq!(always.step(), Ok(()));
        assert!(next.stop.load(Ordering::Acquire));
    }

    /// Once its session ended a job still says what happened and starts no
    /// check; a step it finished still tells the shell what changed.
    #[test]
    fn a_job_finishing_after_the_switch_off_still_syncs_the_shell() {
        let followups = || vec![vec!["quran".to_string(), "remove".to_string()]];
        let live = settle(Ok(("removed".into(), followups())), false, Vec::new());
        assert_eq!(live, Settled { message: (true, "removed".into()), followups: followups(), recheck: true });
        // The removal step finished as Maintenance went off: its files are
        // gone, so the Qur'an plugin must hear of it; nothing re-checks.
        let ended = settle(Ok(("removed".into(), followups())), true, Vec::new());
        assert_eq!(ended, Settled { message: (true, "removed".into()), followups: followups(), recheck: false });
        // Stopped between steps: say why.
        let stopped = settle(Err(models::STOPPED.into()), true, Vec::new());
        assert!(!stopped.message.0 && stopped.message.1 != models::STOPPED && stopped.followups.is_empty() && !stopped.recheck);
        // A real failure keeps its own words either way.
        assert_eq!(settle(Err("disk full".into()), true, Vec::new()).message, (false, "disk full".into()));
        assert!(settle(Err("disk full".into()), false, Vec::new()).recheck);
    }

    /// A Qur'an download stopped part-way tells the shell to load what is
    /// saved, and only then: `quran load` starts no network work, unlike
    /// `quran download`.
    #[test]
    fn a_stopped_quran_download_has_the_shell_load_what_is_saved() {
        let load = vec![vec!["quran".to_string(), "load".to_string()]];
        let mut job = Job { progress: Arc::default(), stop: Arc::new(AtomicBool::new(true)), on_stop: Vec::new() };
        assert_eq!(quran_download(&mut job, Some("en.sahih")), Err(models::STOPPED.to_string()));
        assert_eq!(job.on_stop, load);
        let stopped = settle(Err(models::STOPPED.into()), true, job.on_stop);
        assert_eq!(stopped.followups, load);
        assert!(!stopped.message.0 && !stopped.recheck);
        // Finished or failed, the stop's follow-ups aren't sent.
        assert!(settle(Ok(("done".into(), Vec::new())), true, load.clone()).followups.is_empty());
        assert!(settle(Err("disk full".into()), true, load.clone()).followups.is_empty());
        assert!(settle(Err("disk full".into()), false, load).followups.is_empty());
    }

    /// Backing up while Maintenance is off reports where to (or why not):
    /// the off page shows the message, and switching off never clears it.
    #[test]
    fn a_backup_result_outlives_the_switch_off() {
        let mut state = Maint { message: Some((false, "/backups: permission denied".into())), ..Default::default() };
        state.release();
        assert_eq!(state.message, Some((false, "/backups: permission denied".into())));
        let backup = settle(Ok(("Backed up to /b".into(), Vec::new())), false, Vec::new());
        assert_eq!(backup.message, (true, "Backed up to /b".into()));
    }

    #[test]
    fn repair_all_only_appears_when_it_can_do_work() {
        let mut state = Maint { results: HashMap::from([(CheckId::Icons, Health::Warn("missing".into()))]), ..Default::default() };
        assert!(can_fix_row(CheckId::Icons, &Health::Warn("missing".into()), true));
        assert!(!state.can_repair(true, false));
        assert!(state.can_repair(true, true));
        state.results.insert(CheckId::Fonts, Health::Warn("missing".into()));
        assert!(state.can_repair(true, false));
        state.results.remove(&CheckId::Fonts);
        state.results.insert(CheckId::CompositorConflicts, Health::Warn("unavailable".into()));
        assert!(!state.can_repair(false, false));
        assert!(state.can_repair(true, false));
        state.results.remove(&CheckId::CompositorConflicts);
        // A broken app-theme ownership ledger is surfaced honestly without
        // offering a doomed Re-export or Repair all loop.
        let broken_ledger = Health::Broken("app-themes.toml: parse error".into());
        assert!(!can_fix_row(CheckId::AppThemes, &broken_ledger, true));
        state.results.insert(CheckId::AppThemes, broken_ledger);
        assert!(!state.can_repair(true, false));
        let unexported = Health::Warn("Not exported yet".into());
        assert!(can_fix_row(CheckId::AppThemes, &unexported, true));
        assert!(can_fix_row(CheckId::AppThemes, &unexported, false));
        state.results.insert(CheckId::AppThemes, unexported);
        assert!(state.can_repair(true, false));
        assert!(state.can_repair(false, false));
    }

    #[test]
    fn required_models_follow_screenshot_plugin_and_ocr_language() {
        let ids = |cfg: &mandara_config::ShellConfig, screenshot_enabled: bool| -> Vec<&'static str> {
            required_models(cfg, screenshot_enabled).map(|m| m.id).collect()
        };
        let with_table = |raw: &str| {
            let mut cfg = mandara_config::ShellConfig::default();
            cfg.plugins.settings.insert(
                mandara_ui::plugins::screenshot::ID.into(),
                toml::from_str::<toml::Table>(raw).unwrap(),
            );
            cfg
        };
        let with_lang = |lang: &str| with_table(&format!("ocr_language = {lang:?}"));
        let non_ocr: Vec<&'static str> = models::MODELS
            .iter()
            .filter(|m| !m.on_demand && !mandara_services::ocr::is_model(m.id))
            .map(|m| m.id)
            .collect();

        // Default (`auto`) requires detection + both Latin and Arabic recognizers.
        let default_cfg = mandara_config::ShellConfig::default();
        assert_eq!(ids(&default_cfg, true), [non_ocr.as_slice(), &["ocr-det", "ocr-latin", "ocr-arabic"]].concat());

        // Single-script settings drop only the unused recognizer symmetrically.
        assert_eq!(ids(&with_lang("latin"), true), [non_ocr.as_slice(), &["ocr-det", "ocr-latin"]].concat());
        assert_eq!(ids(&with_lang("en"), true), [non_ocr.as_slice(), &["ocr-det", "ocr-latin"]].concat());
        assert_eq!(ids(&with_lang("arabic"), true), [non_ocr.as_slice(), &["ocr-det", "ocr-arabic"]].concat());
        assert_eq!(ids(&with_lang("ar"), true), [non_ocr.as_slice(), &["ocr-det", "ocr-arabic"]].concat());

        // Unknown or non-string values match `Script::parse` and fall back to `auto`.
        assert_eq!(ids(&with_lang("unknown"), true), [non_ocr.as_slice(), &["ocr-det", "ocr-latin", "ocr-arabic"]].concat());
        assert_eq!(ids(&with_table("ocr_language = 123"), true), [non_ocr.as_slice(), &["ocr-det", "ocr-latin", "ocr-arabic"]].concat());

        // With the Screenshot plugin off, no OCR models are required.
        for cfg in [&default_cfg, &with_lang("latin"), &with_lang("arabic")] {
            let off = ids(cfg, false);
            assert_eq!(off, non_ocr);
            assert!(!off.iter().any(|id| mandara_services::ocr::is_model(id)));
        }
    }
}
