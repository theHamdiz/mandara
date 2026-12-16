//! Watches typography settings and pushes Mandara's families to the
//! desktop when System font sync is on (`mandara_services::font_sync`),
//! while the Typography plugin is on. `fonts sync` (core) reconciles on
//! demand either way.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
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
    reply: Option<SyncSender<Result<Report, font_sync::SyncError>>>,
}

/// Ordered work for the single `mandara-font-sync` worker.
static QUEUE: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());
/// True while the worker owns the loop.
static WORKER: AtomicBool = AtomicBool::new(false);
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
}

impl Key {
    fn from(t: &TypographyConfig) -> Self {
        Self { sync: t.sync.clone(), ui: t.ui_font.clone(), display: t.display_font.clone(), arabic: t.arabic_font.clone(), mono: t.mono_font.clone() }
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
            let env = ApplyEnv::current();
            let result = font_sync::reconcile_checked(&job.cfg, &env, &FontGsettingsCommand);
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

/// Applies or restores system fonts from the current config (single worker).
pub fn reconcile_now(cfg: &mandara_config::ShellConfig) {
    enqueue(Job { cfg: cfg.clone(), reply: None });
    let _ = ensure_worker();
}

/// Same worker queue as [`reconcile_now`], but waits for this job's result.
pub fn reconcile_wait(cfg: mandara_config::ShellConfig) -> Result<Report, String> {
    reconcile_wait_checked(cfg).map_err(|e| e.message)
}

/// Same as [`reconcile_wait`], surfacing whether the host Fontconfig drop-in failed.
pub fn reconcile_wait_checked(cfg: mandara_config::ShellConfig) -> Result<Report, font_sync::SyncError> {
    let (tx, rx) = mpsc::sync_channel(1);
    enqueue(Job { cfg, reply: Some(tx) });
    ensure_worker().map_err(|message| font_sync::SyncError { message, host_fontconfig_failed: false })?;
    rx.recv().unwrap_or_else(|_| Err(font_sync::SyncError { message: "system font sync worker stopped".into(), host_fontconfig_failed: false }))
}

/// Observe the config store and reconcile after typography / sync changes settle.
pub fn init_font_sync(cx: &mut App) {
    let last: Rc<RefCell<Option<Key>>> = Rc::default();
    let pending: Rc<RefCell<Option<Task<()>>>> = Rc::default();
    let on_change = Rc::new(RefCell::new({
        let last = Rc::clone(&last);
        let pending = Rc::clone(&pending);
        move |cx: &mut App| {
            let cfg = crate::state::config(cx).read(cx).get().clone();
            if !crate::plugins::typography::on_in(&cfg.plugins, cx) {
                // Typography is off: push nothing more (what sync already
                // wrote stays), and sync again once it is back on.
                *last.borrow_mut() = None;
                *pending.borrow_mut() = None;
                return;
            }
            let key = Key::from(&cfg.typography);
            if last.borrow().as_ref() == Some(&key) {
                return;
            }
            *last.borrow_mut() = Some(key);
            let pending_slot = Rc::clone(&pending);
            *pending.borrow_mut() = Some(cx.spawn(async move |cx| {
                cx.background_executor().timer(SETTLE).await;
                cx.update(|cx| {
                    let cfg = crate::state::config(cx).read(cx).get().clone();
                    reconcile_now(&cfg);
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
            Job { cfg: cfg.clone(), reply: None },
            Job { cfg: cfg.clone(), reply: None },
            Job { cfg: cfg.clone(), reply: Some(tx) },
            Job { cfg: cfg.clone(), reply: None },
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
