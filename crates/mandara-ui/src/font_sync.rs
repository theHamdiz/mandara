//! Watches typography settings and pushes Mandara's families to the
//! desktop when System font sync is on (`mandara_services::font_sync`),
//! while the Typography plugin is on. `fonts sync` (core) reconciles on
//! demand either way.
//!
//! Switching Typography off (or off and straight back on) stops automatic
//! sync at once: the queued automatic job is dropped, and one the worker
//! already holds is skipped, or stops before its next target group, so it
//! never writes its families over what the desktop has since. Requested
//! syncs (`fonts sync`) always run.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::Mutex;
use std::time::Duration;

use gpui::{App, Task};
use mandara_config::{FontSyncConfig, TypographyConfig};
use mandara_services::font_sync::{self, ApplyEnv, FontGsettingsCommand, Report};

/// Debounce while the user flips several toggles or picks fonts.
const SETTLE_MS: u64 = 400;
const SETTLE: Duration = Duration::from_millis(SETTLE_MS);

struct Job {
    cfg: mandara_config::ShellConfig,
    /// When set, the worker sends the reconcile result to this caller.
    /// Without one the job is automatic.
    reply: Option<SyncSender<Result<Report, font_sync::SyncError>>>,
    /// [`AUTOMATIC`] when an automatic job was queued; it applies only
    /// while that still holds.
    generation: u64,
}

impl Job {
    /// Whether this job may (still) write: a requested one always, an
    /// automatic one until automatic sync is stopped after it was queued.
    fn live(&self) -> bool {
        self.reply.is_some() || AUTOMATIC.load(Ordering::Acquire) == self.generation
    }
}

/// Ordered work for the single `mandara-font-sync` worker.
static QUEUE: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());
/// True while the worker owns the loop.
static WORKER: AtomicBool = AtomicBool::new(false);
/// Automatic sync's generation: [`stop_automatic`] moves it on, so every
/// automatic job queued before then is stale.
static AUTOMATIC: AtomicU64 = AtomicU64::new(0);
/// Deduplicates repeated identical silent warnings (e.g. root-owned `~/.config/fontconfig`).
static LAST_SILENT_ERROR: Mutex<Option<String>> = Mutex::new(None);

fn dedup_silent_error(last: &mut Option<String>, err: &str) -> bool {
    if last.as_deref() == Some(err) {
        return false;
    }
    *last = Some(err.to_string());
    true
}

fn should_log_silent_error(err: &str) -> bool {
    let Ok(mut last) = LAST_SILENT_ERROR.lock() else { return true };
    dedup_silent_error(&mut last, err)
}

fn clear_silent_error() {
    if let Ok(mut last) = LAST_SILENT_ERROR.lock() {
        *last = None;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Key {
    sync: FontSyncConfig,
    ui: String,
    display: String,
    arabic: String,
    mono: String,
    fallback: Vec<String>,
}

impl Key {
    fn from(t: &TypographyConfig) -> Self {
        Self { sync: t.sync.clone(), ui: t.ui_font.clone(), display: t.display_font.clone(), arabic: t.arabic_font.clone(), mono: t.mono_font.clone(), fallback: t.fallback_fonts.clone() }
    }

    /// Same as `*self == Key::from(t)`, without building the key.
    fn matches(&self, t: &TypographyConfig) -> bool {
        self.sync == t.sync && self.ui == t.ui_font && self.display == t.display_font && self.arabic == t.arabic_font && self.mono == t.mono_font && self.fallback == t.fallback_fonts
    }
}

/// Stops automatic sync: drops every queued automatic job (requested ones
/// keep their place) and makes the one the worker may hold stale, so it
/// writes nothing more.
fn stop_automatic() {
    AUTOMATIC.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut q) = QUEUE.lock() {
        drop_automatic(&mut q);
    }
}

fn drop_automatic(q: &mut VecDeque<Job>) {
    q.retain(|job| job.reply.is_some());
    if q.is_empty() {
        // Each job holds a whole config: give the room back.
        q.shrink_to_fit();
    }
}

fn enqueue(job: Job) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push_back(job);
    }
}

fn ensure_worker() -> Result<(), String> {
    if WORKER.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    match std::thread::Builder::new().name("mandara-font-sync".into()).spawn(worker_loop) {
        Ok(_) => Ok(()),
        Err(err) => {
            WORKER.store(false, Ordering::SeqCst);
            tracing::warn!(error = %err, "system font sync worker failed to start");
            Err(format!("system font sync worker failed to start: {err}"))
        }
    }
}

fn format_silent_notice(notice: Option<&font_sync::FontconfigNotice>, in_home: bool) -> Option<(std::path::PathBuf, &'static str)> {
    match notice {
        Some(font_sync::FontconfigNotice { access: font_sync::FontconfigAccess::OwnedByRoot { path }, need }) => {
            let msg = match (need, in_home) {
                (font_sync::FontconfigNeed::Apply, true) => "open Studio -> Typography to apply fontconfig with permission",
                (font_sync::FontconfigNeed::Restore, true) => "open Studio -> Typography to remove Mandara's fontconfig drop-in with permission",
                (font_sync::FontconfigNeed::Apply, false) => "config directory is outside your home folder, so Studio cannot elevate; adjust permissions there and sync again",
                (font_sync::FontconfigNeed::Restore, false) => "config directory is outside your home folder, so Studio cannot elevate; adjust permissions there and sync again to finish restoring",
            };
            Some((path.clone(), msg))
        }
        _ => None,
    }
}

fn worker_loop() {
    loop {
        // Take the batch in its own scope: the guard must be gone before the
        // empty-queue branch locks the queue again (the mutex isn't reentrant).
        let batch = match QUEUE.lock() {
            Ok(mut q) if !q.is_empty() => Some(std::mem::take(&mut *q)),
            _ => None,
        };
        let Some(jobs) = batch else {
            WORKER.store(false, Ordering::SeqCst);
            // A submit may have raced after we saw an empty queue.
            if QUEUE.lock().ok().is_some_and(|q| !q.is_empty()) && !WORKER.swap(true, Ordering::SeqCst) {
                continue;
            }
            break;
        };
        for job in coalesce(jobs) {
            run(job, ApplyEnv::current, &FontGsettingsCommand);
        }
    }
}

/// Runs one job against the desktop `env` names. A stale automatic job
/// is skipped before `env` is even worked out; a live one is asked to stop
/// before each target group, and says nothing if it went stale meanwhile.
fn run(job: Job, env: impl FnOnce() -> ApplyEnv, gsettings: &dyn font_sync::FontGsettings) {
    if !job.live() {
        return;
    }
    let env = env();
    let result = font_sync::reconcile_checked_until(&job.cfg, &env, gsettings, &|| !job.live());
    if !job.live() {
        // Stopped part-way, or done just as Typography went off: what it
        // wrote stays, and its outcome is no one's to report.
        tracing::debug!("automatic font sync stopped: Typography was switched off");
        return;
    }
    match job.reply {
        Some(tx) => {
            if result.is_ok() {
                clear_silent_error();
            }
            let _ = tx.send(result);
        }
        None => match result {
            Ok(_) => clear_silent_error(),
            Err(err) => {
                if should_log_silent_error(&err.message) {
                    let notice = err.host_fontconfig_failed.then(|| font_sync::fontconfig_action_needed(&job.cfg, &env)).flatten();
                    let in_home = font_sync::config_dir_in_home(&env);
                    match format_silent_notice(notice.as_ref(), in_home) {
                        Some((path, hint)) => {
                            tracing::warn!(
                                error = %err.message,
                                root_path = %path.display(),
                                "system font sync: {} is owned by root; {hint}",
                                path.display(),
                            );
                        }
                        None => tracing::warn!(error = %err.message, "system font sync"),
                    }
                }
            }
        },
    }
}

/// Fire-and-forget jobs without a reply collapse to the latest config;
/// jobs that need a reply keep their order so callers see their own result.
fn coalesce(jobs: VecDeque<Job>) -> Vec<Job> {
    let mut out = Vec::with_capacity(jobs.len());
    let mut pending_silent: Option<Job> = None;
    for job in jobs {
        if job.reply.is_some() {
            if let Some(silent) = pending_silent.take() {
                out.push(silent);
            }
            out.push(job);
        } else {
            pending_silent = Some(job);
        }
    }
    if let Some(silent) = pending_silent {
        out.push(silent);
    }
    out
}

/// Queues an automatic apply or restore of system fonts from `cfg` (single
/// worker). It is dropped, or stops before its next target group, once
/// Typography is switched off.
pub fn reconcile_now(cfg: &mandara_config::ShellConfig) {
    enqueue(Job { cfg: cfg.clone(), reply: None, generation: AUTOMATIC.load(Ordering::Acquire) });
    let _ = ensure_worker();
}

/// Same worker queue as [`reconcile_now`], but waits for this job's result.
pub fn reconcile_wait(cfg: mandara_config::ShellConfig) -> Result<Report, String> {
    reconcile_wait_checked(cfg).map_err(|e| e.message)
}

/// Same as [`reconcile_wait`], surfacing whether the host Fontconfig drop-in failed.
pub fn reconcile_wait_checked(cfg: mandara_config::ShellConfig) -> Result<Report, font_sync::SyncError> {
    let (tx, rx) = mpsc::sync_channel(1);
    enqueue(Job { cfg, reply: Some(tx), generation: 0 });
    ensure_worker().map_err(|message| font_sync::SyncError { message, host_fontconfig_failed: false })?;
    rx.recv().unwrap_or_else(|_| Err(font_sync::SyncError { message: "system font sync worker stopped".into(), host_fontconfig_failed: false }))
}

/// Whether Typography is on, and how often it has been switched off
/// (`plugins.switch_offs`, kept by the config store).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plugin {
    on: bool,
    offs: u64,
}

impl Plugin {
    fn of(plugins: &mandara_config::PluginsConfig, cx: &App) -> Self {
        Self { on: crate::plugins::typography::on_in(plugins, cx), offs: plugins.switch_offs(crate::plugins::typography::ID) }
    }

    /// Whether Typography was switched off between `self` and `now`: on
    /// then and off now, or its count moved (off and straight back on
    /// before this observer ran, from the terminal or a profile).
    fn switched_off(self, now: Self) -> bool {
        (self.on && !now.on) || self.offs != now.offs
    }
}

/// Observe the config store and reconcile after typography / sync changes settle.
pub fn init_font_sync(cx: &mut App) {
    let last: Rc<RefCell<Option<Key>>> = Rc::default();
    let pending: Rc<RefCell<Option<Task<()>>>> = Rc::default();
    let seen = Cell::new(Plugin::of(&crate::state::config(cx).read(cx).get().plugins, cx));
    let on_change = Rc::new(RefCell::new({
        let last = Rc::clone(&last);
        let pending = Rc::clone(&pending);
        move |cx: &mut App| {
            let config = crate::state::config(cx).read(cx).get();
            let now = Plugin::of(&config.plugins, cx);
            if seen.replace(now).switched_off(now) {
                // Stop what was queued or running before the switch-off,
                // even when Typography is already back on: a fresh sync
                // below then starts from the current settings.
                *pending.borrow_mut() = None;
                *last.borrow_mut() = None;
                stop_automatic();
            }
            if !now.on {
                // Typography is off: push nothing more (what sync already
                // wrote stays), and sync again once it is back on.
                *last.borrow_mut() = None;
                *pending.borrow_mut() = None;
                return;
            }
            if last.borrow().as_ref().is_some_and(|key| key.matches(&config.typography)) {
                return;
            }
            *last.borrow_mut() = Some(Key::from(&config.typography));
            let pending_slot = Rc::clone(&pending);
            *pending.borrow_mut() = Some(cx.spawn(async move |cx| {
                cx.background_executor().timer(SETTLE).await;
                cx.update(|cx| {
                    let config = crate::state::config(cx).read(cx).get();
                    // Never queue for a Typography the observer hasn't
                    // seen go off yet.
                    if crate::plugins::typography::on_in(&config.plugins, cx) {
                        reconcile_now(config);
                    }
                });
                *pending_slot.borrow_mut() = None;
            }));
        }
    }));
    (on_change.borrow_mut())(cx);
    cx.observe(&crate::state::config(cx), move |_, cx| {
        (on_change.borrow_mut())(cx);
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_matches_what_it_was_built_from() {
        let mut t = TypographyConfig::default();
        let key = Key::from(&t);
        assert!(key.matches(&t));
        t.sync.gtk = !t.sync.gtk;
        assert!(!key.matches(&t));
        t = TypographyConfig::default();
        t.mono_font = "Cairo".into();
        assert!(!key.matches(&t));
        t = TypographyConfig::default();
        t.scale = 1.2;
        assert!(key.matches(&t), "size and weight aren't synced");
    }

    #[test]
    fn typography_counts_as_switched_off_even_when_back_on() {
        let on = Plugin { on: true, offs: 0 };
        let off = Plugin { on: false, offs: 1 };
        assert!(on.switched_off(off));
        assert!(!off.switched_off(off), "staying off stops nothing more");
        assert!(!off.switched_off(Plugin { on: true, offs: 1 }), "switching on stops nothing");
        // Off and straight back on before the observer ran: on at both
        // reads, yet the count moved.
        assert!(on.switched_off(Plugin { on: true, offs: 1 }));
        assert!(!on.switched_off(on));
    }

    /// gsettings in memory (every key starts as "Old 10"); the first write
    /// switches Typography off.
    #[derive(Default)]
    struct StopOnSet {
        values: RefCell<std::collections::BTreeMap<String, String>>,
        stopped: Cell<bool>,
    }

    impl font_sync::FontGsettings for StopOnSet {
        fn get(&self, key: &str) -> Result<font_sync::GsettingsRead, String> {
            Ok(font_sync::GsettingsRead::Value(self.values.borrow().get(key).map_or_else(|| "Old 10".into(), Clone::clone)))
        }
        fn set(&self, key: &str, value: &str) -> bool {
            self.values.borrow_mut().insert(key.into(), value.into());
            if !self.stopped.replace(true) {
                stop_automatic();
            }
            true
        }
    }

    /// One test owns the process-wide generation and queue: run in
    /// parallel, two would stop each other's jobs.
    #[test]
    fn switching_typography_off_stops_automatic_jobs_but_not_requested_ones() {
        let cfg = |root: &std::path::Path| {
            let mut cfg = mandara_config::ShellConfig::default();
            cfg.typography.sync.enabled = true;
            (cfg, ApplyEnv::under(root))
        };
        let automatic = |cfg: &mandara_config::ShellConfig| Job { cfg: cfg.clone(), reply: None, generation: AUTOMATIC.load(Ordering::Acquire) };

        // Queued, not yet taken: dropped, while a requested job keeps its place.
        let (tx, _rx) = mpsc::sync_channel(1);
        let mut queue = VecDeque::from([automatic(&mandara_config::ShellConfig::default()), Job { cfg: mandara_config::ShellConfig::default(), reply: Some(tx), generation: 0 }]);
        drop_automatic(&mut queue);
        assert_eq!(queue.len(), 1);
        assert!(queue[0].reply.is_some());

        // Taken by the worker before the switch-off, run after it: skipped
        // before the desktop is even looked up.
        let root = tempfile::tempdir().unwrap();
        let (sync_cfg, env) = cfg(root.path());
        let stale = automatic(&sync_cfg);
        stop_automatic();
        assert!(!stale.live());
        run(stale, || panic!("a stale job must not touch the desktop"), &StopOnSet::default());

        // A fresh automatic job runs.
        let job = automatic(&sync_cfg);
        assert!(job.live());
        run(job, || env.clone(), &StopOnSet::default());
        assert!(env.config.join("fontconfig/conf.d").read_dir().unwrap().next().is_some(), "fontconfig written");

        // Switched off while it runs: the GTK group it is writing finishes,
        // then Qt is never started.
        let root = tempfile::tempdir().unwrap();
        let (mut sync_cfg, env) = cfg(root.path());
        sync_cfg.typography.sync.fontconfig = false;
        sync_cfg.typography.sync.browsers = false;
        sync_cfg.typography.sync.gtk = true;
        sync_cfg.typography.sync.qt = true;
        let qt = env.config.join("qt6ct/qt6ct.conf");
        std::fs::create_dir_all(qt.parent().unwrap()).unwrap();
        std::fs::write(&qt, "[Fonts]\ngeneral=Old,10,-1,5,50,0,0,0,0,0\n").unwrap();
        let gs = StopOnSet::default();
        run(automatic(&sync_cfg), || env.clone(), &gs);
        assert!(std::fs::read_to_string(env.config.join("gtk-4.0/settings.ini")).unwrap().contains("gtk-font-name"), "the GTK group finished");
        assert_eq!(std::fs::read_to_string(&qt).unwrap(), "[Fonts]\ngeneral=Old,10,-1,5,50,0,0,0,0,0\n", "Qt was never started");
        assert!(!env.config.join("kdeglobals").exists(), "nor KDE");

        // A requested sync (`fonts sync`) still runs after a switch-off,
        // and its caller hears back.
        stop_automatic();
        let (tx, rx) = mpsc::sync_channel(1);
        run(Job { cfg: sync_cfg.clone(), reply: Some(tx), generation: 0 }, || env.clone(), &StopOnSet::default());
        assert!(rx.recv().unwrap().is_ok());
        assert!(std::fs::read_to_string(&qt).unwrap().contains("Inter"), "requested syncs write every group");
    }

    #[test]
    fn key_tracks_sync_and_families() {
        let mut t = TypographyConfig::default();
        let a = Key::from(&t);
        t.sync.enabled = true;
        assert_ne!(a, Key::from(&t));
        let b = Key::from(&t);
        t.ui_font = "Cairo".into();
        assert_ne!(b, Key::from(&t));
        let c = Key::from(&t);
        t.arabic_font = "Cairo".into();
        assert_ne!(c, Key::from(&t));
    }

    #[test]
    fn coalesce_keeps_latest_silent_and_ordered_replies() {
        let cfg = mandara_config::ShellConfig::default();
        let (tx, _rx) = mpsc::sync_channel(1);
        let jobs = VecDeque::from([
            Job { cfg: cfg.clone(), reply: None, generation: 0 },
            Job { cfg: cfg.clone(), reply: None, generation: 0 },
            Job { cfg: cfg.clone(), reply: Some(tx), generation: 0 },
            Job { cfg: cfg.clone(), reply: None, generation: 0 },
        ]);
        let out = coalesce(jobs);
        assert_eq!(out.len(), 3);
        assert!(out[0].reply.is_none());
        assert!(out[1].reply.is_some());
        assert!(out[2].reply.is_none());
    }

    #[test]
    fn silent_error_dedup_suppresses_repeats_and_resets_after_clear() {
        let mut last = None;
        assert!(dedup_silent_error(&mut last, "permission denied"));
        assert!(!dedup_silent_error(&mut last, "permission denied"));
        assert!(dedup_silent_error(&mut last, "different error"));
        last = None;
        assert!(dedup_silent_error(&mut last, "permission denied"));
    }

    #[test]
    fn silent_elevation_hint_respects_job_config_and_action_kind() {
        use std::os::unix::fs::PermissionsExt as _;

        let p = std::path::PathBuf::from("/tmp/fc");
        assert!(format_silent_notice(None, true).is_none());
        let apply_notice = font_sync::FontconfigNotice { access: font_sync::FontconfigAccess::OwnedByRoot { path: p.clone() }, need: font_sync::FontconfigNeed::Apply };
        let apply_hint = format_silent_notice(Some(&apply_notice), true).unwrap();
        assert!(apply_hint.1.contains("open Studio") && apply_hint.1.contains("apply"));
        let outside_apply_hint = format_silent_notice(Some(&apply_notice), false).unwrap();
        assert!(!outside_apply_hint.1.contains("open Studio") && outside_apply_hint.1.contains("outside your home"));

        let restore_notice = font_sync::FontconfigNotice { access: font_sync::FontconfigAccess::OwnedByRoot { path: p }, need: font_sync::FontconfigNeed::Restore };
        let restore_hint = format_silent_notice(Some(&restore_notice), true).unwrap();
        assert!(restore_hint.1.contains("open Studio") && restore_hint.1.contains("remove"));
        let outside_restore_hint = format_silent_notice(Some(&restore_notice), false).unwrap();
        assert!(!outside_restore_hint.1.contains("open Studio") && outside_restore_hint.1.contains("outside your home"));

        // GTK-only failure keeps `fontconfig_action_needed == None` even when `conf.d` is read-only.
        let root = tempfile::tempdir().unwrap();
        let env = ApplyEnv::under(root.path());
        let conf_d = env.config.join("fontconfig/conf.d");
        std::fs::create_dir_all(&conf_d).unwrap();
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o555)).unwrap();
        let mut cfg = mandara_config::ShellConfig::default();
        cfg.typography.sync.enabled = true;
        cfg.typography.sync.fontconfig = false;
        cfg.typography.sync.browsers = false;
        cfg.typography.sync.gtk = true;
        assert!(font_sync::fontconfig_action_needed(&cfg, &env).is_none());
        std::fs::set_permissions(&conf_d, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}
