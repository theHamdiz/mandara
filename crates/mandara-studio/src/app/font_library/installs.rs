//! The fonts Studio is installing or removing, and the source it is
//! adding. They outlive the library's page, so leaving it (or hiding
//! Studio) stops nothing; the queue goes as soon as it has nothing left to
//! do or to report.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, Context, Global, SharedString, WeakEntity};
use mandara_i18n::{t, tf, tk, tr};
use mandara_services::font_library::queue::Summary;
use mandara_services::font_library::{Env, Event, JobState, Key, Left, Outcome, Queue, Work, left};
use mandara_ui::state::{config, update_config};

use super::{Fetching, FontLibrary};

/// Notes kept while nobody has read them.
const MAX_NOTES: usize = 4;
/// How long a closed Studio stays for the fonts it is working on.
const FINISH_WITHIN: Duration = Duration::from_secs(10);
/// How long stopped jobs have to clean up after that.
const STOP_WITHIN: Duration = Duration::from_secs(1);
/// How often a closing Studio looks whether it is done.
const FINISH_LOOK: Duration = Duration::from_millis(50);

/// Something to say about a finished job.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Note {
    pub ok: bool,
    pub text: SharedString,
}

#[derive(Default)]
pub(super) struct Installs {
    queue: Option<Queue>,
    /// Counts queues, so a stopped one's last events are told apart.
    serial: u64,
    /// The page to keep up to date, while it is shown.
    page: Option<WeakEntity<FontLibrary>>,
    notes: Vec<Note>,
    /// Counts how often everything was stopped: answers from before a stop
    /// are dropped.
    stops: u64,
    /// The source being added.
    adding: Option<Fetching>,
    /// What an earlier Studio left was asked for.
    restored: bool,
    /// The file that notes what was left, while it may exist.
    left: Option<PathBuf>,
    /// What is still to be done once Studio's window is closed.
    closing: Option<Vec<Left>>,
    /// The shell is being told of new fonts, and again after that.
    telling: bool,
    tell_again: bool,
}

impl Global for Installs {}

/// Sends progress to `page` from now on.
pub(super) fn watch(page: WeakEntity<FontLibrary>, cx: &mut App) {
    cx.default_global::<Installs>().page = Some(page);
}

/// Queues `jobs`, starting the queue when there is none.
pub(super) fn add(env: &Env, jobs: impl IntoIterator<Item = (Key, Work, u64)>, cx: &mut App) {
    cx.default_global::<Installs>().notes.clear();
    open(env, cx);
    if let Some(queue) = &cx.global::<Installs>().queue {
        queue.set_sources(env.added.clone());
        queue.add(jobs);
    }
}

/// Makes sure there is a queue.
fn open(env: &Env, cx: &mut App) {
    let state = cx.default_global::<Installs>();
    if state.queue.is_none() {
        let (queue, events) = Queue::new(env.clone());
        state.serial += 1;
        state.queue = Some(queue);
        let serial = state.serial;
        cx.spawn(async move |cx| {
            while let Ok(event) = events.recv().await {
                cx.update(|cx| on_event(serial, event, cx));
            }
        })
        .detach();
    }
}

/// Runs blocking `work` on a thread of its own and hands its result to
/// `done`, whether the page is still there or not; after a [`stop`] nobody
/// waits for it.
fn on_thread<T: Send + 'static>(cx: &mut App, work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T, &mut App) + 'static) {
    let stops = cx.default_global::<Installs>().stops;
    let (tx, rx) = async_channel::bounded(1);
    if let Err(e) = std::thread::Builder::new().name("mandara-font-work".into()).spawn(move || {
        let _ = tx.try_send(work());
    }) {
        tracing::warn!("font library thread: {e}");
    }
    cx.spawn(async move |cx| {
        if let Ok(result) = rx.recv().await {
            cx.update(|cx| {
                if cx.default_global::<Installs>().stops == stops {
                    done(result, cx);
                }
            });
        }
    })
    .detach();
}

/// Tells the page, when there is one, and answers whether there was.
fn on_page(cx: &mut App, tell: impl FnOnce(&mut FontLibrary, &mut Context<FontLibrary>)) -> bool {
    let page = cx.default_global::<Installs>().page.clone();
    page.and_then(|page| page.upgrade()).map(|page| page.update(cx, tell)).is_some()
}

fn say(ok: bool, text: impl Into<SharedString>, cx: &mut App) {
    let notes = &mut cx.default_global::<Installs>().notes;
    if notes.len() == MAX_NOTES {
        notes.remove(0);
    }
    notes.push(Note { ok, text: text.into() });
    on_page(cx, |page, cx| page.status.update(cx, |_, cx| cx.notify()));
}

/// `env` with the sources as they are now.
fn current(mut env: Env, cx: &App) -> Env {
    env.added = config(cx).read(cx).get().font_library.sources.clone();
    env
}

/// Asks for files with `choose` and installs what they hold.
pub(super) fn pick(env: Env, choose: impl FnOnce() -> Result<Vec<PathBuf>, String> + Send + 'static, cx: &mut App) {
    on_thread(cx, choose, move |picked, cx| match picked {
        Ok(files) if files.is_empty() => {}
        Ok(files) => {
            add(&current(env, cx), [(Key::import(&files), Work::Import(files), 0)], cx);
            on_page(cx, |page, cx| page.status.update(cx, |_, cx| cx.notify()));
        }
        Err(e) => say(false, e, cx),
    });
}

/// Fetches the index at `address` and, when it is one, keeps it.
pub(super) fn add_source(env: Env, address: String, cx: &mut App) {
    if adding(cx) {
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    cx.default_global::<Installs>().adding = Some(Fetching(stop.clone()));
    let work = {
        let (env, address, stop) = (env.clone(), address.clone(), stop.clone());
        move || env.sources().fetch_added(&env.net, &address, &stop)
    };
    on_thread(cx, work, move |result, cx| {
        if stop.load(Ordering::Acquire) {
            env.sources().forget(&address);
            return;
        }
        cx.default_global::<Installs>().adding = None;
        let result = result.map(|(name, _)| {
            let kept = address.clone();
            update_config(cx, move |c| {
                if !c.font_library.sources.contains(&kept) {
                    c.font_library.sources.push(kept);
                }
            });
            name
        });
        let shown = {
            let result = result.clone().map(|_| ());
            on_page(cx, |page, cx| page.source_added(result, cx))
        };
        if !shown {
            match result {
                Ok(name) => say(true, tf("Added {name}", &[("name", &name)]), cx),
                Err(e) => say(false, format!("{address}: {e}"), cx),
            }
        }
    });
}

/// Whether a source is being added.
pub(super) fn adding(cx: &App) -> bool {
    cx.try_global::<Installs>().is_some_and(|i| i.adding.is_some())
}

pub(super) fn stop_adding(cx: &mut App) {
    cx.default_global::<Installs>().adding = None;
}

/// Once, lists what an earlier Studio was closed before.
pub(super) fn restore(env: &Env, cx: &mut App) {
    let state = cx.default_global::<Installs>();
    if std::mem::replace(&mut state.restored, true) {
        return;
    }
    let work = {
        let env = env.clone();
        move || left::load(&env.left, &env.store)
    };
    let env = env.clone();
    on_thread(cx, work, move |left, cx| {
        if left.is_empty() {
            return left::save(&env.left, &[]);
        }
        cx.default_global::<Installs>().left = Some(env.left.clone());
        open(&env, cx);
        if let Some(queue) = queue(cx) {
            // Translated where it is shown: the language can change meanwhile.
            queue.add_failed(left, tk("Studio was closed before this was done"));
        }
        on_page(cx, |page, cx| page.status.update(cx, |_, cx| cx.notify()));
    });
}

/// Studio was opened again before it ended: the jobs in `left` go on.
pub(super) fn go_on(env: &Env, left: Vec<Left>, cx: &mut App) {
    left::save(&env.left, &[]);
    let taken_off: Vec<_> = left.into_iter().filter(|job| state(&job.key, cx).is_none()).map(|job| (job.key, job.work, job.bytes)).collect();
    if !taken_off.is_empty() {
        add(&current(env.clone(), cx), taken_off, cx);
        on_page(cx, |page, cx| page.status.update(cx, |_, cx| cx.notify()));
    }
}

/// Studio's window is closed: ends what is being worked on, within a short
/// time, notes the rest and calls `done`. When a window opens meanwhile,
/// everything goes on.
pub(super) fn close(done: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    if !cx.has_global::<Installs>() {
        return done(cx);
    }
    let active = summary(cx).active();
    let state = cx.global_mut::<Installs>();
    state.adding = None;
    if state.closing.is_some() {
        // Opened and closed again meanwhile: the first one ends Studio.
        return;
    }
    if !active && !state.telling {
        return done(cx);
    }
    let batch = state.queue.as_ref().filter(|_| active).map(|queue| (queue.env().clone(), queue.finish()));
    if let Some((env, left)) = &batch {
        left::save(&env.left, left);
    }
    let (env, left) = batch.map_or((None, Vec::new()), |(env, left)| (Some(env), left));
    state.closing = Some(left);
    cx.spawn(async move |cx| {
        let busy = |cx: &mut App| cx.windows().is_empty() && (summary(cx).active() || cx.global::<Installs>().telling);
        for (stop, within) in [(false, FINISH_WITHIN), (true, STOP_WITHIN)] {
            if stop && cx.update(|cx| busy(cx)) {
                cx.update(|cx| cancel(None, cx));
            }
            let since = Instant::now();
            while cx.update(|cx| busy(cx)) && since.elapsed() < within {
                cx.background_executor().timer(FINISH_LOOK).await;
            }
        }
        let count = cx.update(|cx| {
            let left = cx.global_mut::<Installs>().closing.take().unwrap_or_default();
            let Some(env) = env else { return 0 };
            if !cx.windows().is_empty() {
                go_on(&env, left, cx);
                return 0;
            }
            left::save(&env.left, &left);
            left.len()
        });
        let shell = cx.update(|cx| cx.try_global::<crate::perf::ShellIpc>().map(|shell| shell.0.clone()));
        if let (1.., Some(shell)) = (count, shell) {
            let (tx, rx) = async_channel::bounded(1);
            let words = [tf("Fonts left to do: {count}", &[("count", &count)]), t("Studio was closed first. Its font library offers to go on.").into()];
            std::thread::spawn(move || {
                let _ = tx.try_send(shell(["notifications".into(), "send".into()].into_iter().chain(words).collect()));
            });
            let since = Instant::now();
            while rx.is_empty() && since.elapsed() < STOP_WITHIN {
                cx.background_executor().timer(FINISH_LOOK).await;
            }
        }
        cx.update(done);
    })
    .detach();
}

fn queue(cx: &App) -> Option<&Queue> {
    cx.try_global::<Installs>()?.queue.as_ref()
}

pub(super) fn state(key: &Key, cx: &App) -> Option<JobState> {
    queue(cx)?.state(key)
}

pub(super) fn summary(cx: &App) -> Summary {
    queue(cx).map(Queue::summary).unwrap_or_default()
}

/// The failed jobs, each with its reason (an English text or a translated
/// one: [`tr`] it).
pub(super) fn failed(cx: &App) -> Vec<(Arc<Key>, Arc<str>)> {
    queue(cx).map(Queue::failed).unwrap_or_default()
}

pub(super) fn running(cx: &App) -> Vec<(Arc<Key>, JobState)> {
    queue(cx).map(Queue::running).unwrap_or_default()
}

pub(super) fn notes(cx: &App) -> &[Note] {
    cx.try_global::<Installs>().map_or(&[], |i| &i.notes)
}

/// Stops `key`'s job, or every job.
pub(super) fn cancel(key: Option<&Key>, cx: &App) {
    match (queue(cx), key) {
        (Some(queue), Some(key)) => queue.cancel(key),
        (Some(queue), None) => queue.cancel_all(),
        (None, _) => {}
    }
}

/// Tries `key` again, or everything that failed.
pub(super) fn retry(env: &Env, key: Option<&Key>, cx: &App) {
    if let Some(queue) = queue(cx) {
        queue.set_sources(env.added.clone());
        queue.retry(key);
    }
}

/// Forgets the failures and the notes.
pub(super) fn dismiss(cx: &mut App) {
    let state = cx.default_global::<Installs>();
    state.notes.clear();
    if let Some(queue) = &state.queue {
        queue.dismiss(None);
    }
    rest(cx);
}

/// The plugin went off: everything stops, installed fonts stay.
pub(super) fn stop(cx: &mut App) {
    if cx.has_global::<Installs>() {
        let state = cx.global_mut::<Installs>();
        // Dropping the queue cancels its jobs.
        state.queue = None;
        state.adding = None;
        state.notes = Vec::new();
        state.page = None;
        state.stops += 1;
        if let Some(file) = state.left.take() {
            left::save(&file, &[]);
        }
    }
}

/// Lets go of a queue with nothing to do or to report.
fn rest(cx: &mut App) {
    let summary = summary(cx);
    if !summary.active() && summary.failed == 0 {
        let state = cx.default_global::<Installs>();
        state.queue = None;
        if let Some(file) = state.left.take() {
            left::save(&file, &[]);
        }
    }
}

/// Has the shell look at the folder; changes that come while it does are
/// looked at after that.
pub(super) fn tell_shell(cx: &mut App) {
    let Some(shell) = cx.try_global::<crate::perf::ShellIpc>().map(|shell| shell.0.clone()) else { return };
    let state = cx.default_global::<Installs>();
    if std::mem::replace(&mut state.telling, true) {
        state.tell_again = true;
        return;
    }
    let (tx, rx) = async_channel::bounded(1);
    let started = std::thread::Builder::new().name("mandara-fonts-tell".into()).spawn(move || {
        let _ = tx.try_send(shell(vec!["fonts".into(), "reload".into()]));
    });
    if let Err(e) = started {
        tracing::warn!("telling the shell of new fonts: {e}");
    }
    cx.spawn(async move |cx| {
        if let Ok(Err(e)) = rx.recv().await {
            tracing::warn!("`fonts reload` failed: {e}");
        }
        cx.update(|cx| {
            let state = cx.default_global::<Installs>();
            state.telling = false;
            if std::mem::take(&mut state.tell_again) {
                tell_shell(cx);
            }
        });
    })
    .detach();
}

fn on_event(serial: u64, event: Event, cx: &mut App) {
    let current = cx.default_global::<Installs>().serial == serial && queue(cx).is_some();
    if let Event::Finished(key, outcome) = &event
        && current
    {
        if matches!(**outcome, Outcome::Installed(_) | Outcome::Removed(_) | Outcome::Imported(_))
            && let Some(left) = &mut cx.default_global::<Installs>().closing
        {
            left.retain(|job| job.key != **key);
        }
        if let Some(Note { ok, text }) = note(outcome, cx) {
            say(ok, text, cx);
        }
    }
    if let Event::Idle { changed } = event {
        if current {
            rest(cx);
        }
        // Even a stopped queue may have finished a font before.
        if changed {
            mandara_ui::font_library::reload(|c| c.studio_typography(), |_, _| {}, cx);
            tell_shell(cx);
        }
    }
    on_page(cx, |page, cx| page.on_install(&event, cx));
}

/// What is worth saying about `outcome`, beyond the row's own state.
fn note(outcome: &Outcome, cx: &App) -> Option<Note> {
    match outcome {
        Outcome::Removed(removed) => {
            let config = mandara_ui::state::config(cx).read(cx);
            let uses: Vec<String> = mandara_ui::font_library::uses(config.get(), &removed.names).into_iter().map(tr).collect();
            let name = removed.names.first().map(String::as_str).unwrap_or_default();
            if !uses.is_empty() {
                return Some(Note { ok: true, text: tf("{font} was in use ({places}). Mandara draws with another font there until you pick one.", &[("font", &name), ("places", &uses.join(" · "))]).into() });
            }
            let kept = removed.kept.first()?;
            Some(Note { ok: true, text: tf("Kept {file}: it isn't the file Mandara installed.", &[("file", &kept.display())]).into() })
        }
        Outcome::Imported(report) => {
            let mut text = match report.installed.len() {
                1 => t("Installed from your files: 1 family").to_string(),
                count => tf("Installed from your files: {count} families", &[("count", &count)]),
            };
            if let Some((file, why)) = report.skipped.first() {
                text.push_str(". ");
                text.push_str(&tf("Left out {file}: {reason}", &[("file", file), ("reason", why)]));
                if let more @ 1.. = report.skipped.len() - 1 {
                    text.push_str(&format!(" (+{more})"));
                }
            }
            Some(Note { ok: report.skipped.is_empty(), text: text.into() })
        }
        Outcome::Installed(_) | Outcome::Failed(_) | Outcome::Cancelled => None,
    }
}

/// What a running or waiting job is doing, in a word or two.
pub(super) fn progress(state: &JobState) -> SharedString {
    match state {
        JobState::Waiting => t("Waiting").into(),
        JobState::Running { removing: true, .. } => t("Removing…").into(),
        JobState::Running { done, total, .. } if *total > 0 => format!("{}%", done.min(total) * 100 / total).into(),
        JobState::Running { .. } => t("Installing…").into(),
        JobState::Failed(_) => t("Failed").into(),
    }
}
