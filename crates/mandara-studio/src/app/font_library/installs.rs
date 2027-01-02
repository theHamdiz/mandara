//! The fonts Studio is installing or removing, and the source it is
//! adding. They outlive the library's page, so leaving it (or hiding
//! Studio) stops nothing; the queue goes as soon as it has nothing left to
//! do or to report.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, Context, Global, SharedString, WeakEntity};
use mandara_i18n::{t, tf, tk, tn, tr};
use mandara_services::font_library::queue::Summary;
use mandara_services::font_library::queue::FULL;
use mandara_services::font_library::{Env, Event, JobState, Key, Left, Outcome, Queue, Work, left};
use mandara_ui::state::{config, update_config};

use super::{Fetching, FontLibrary, Part};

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
    /// Tells it apart from the others.
    pub id: u64,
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
    /// Counts notes.
    said: u64,
    /// Counts how often everything was stopped: answers from before a stop
    /// are dropped.
    stops: u64,
    /// The source being added, and its address.
    adding: Option<(Fetching, String)>,
    /// What an earlier Studio left was asked for.
    restored: bool,
    /// The file that notes what was left, while it may exist.
    left: Option<PathBuf>,
    noting: Arc<Noting>,
    /// What is still to be done once Studio's window is closed.
    closing: Option<Vec<Left>>,
    /// The queue has begun jobs, and its last word on them has not come yet:
    /// one is done there a moment before it is heard of here.
    working: bool,
    /// The shell is being told of new fonts, and again after that.
    telling: bool,
    tell_again: bool,
}

impl Global for Installs {}

/// Sends progress to `page` from now on.
pub(super) fn watch(page: WeakEntity<FontLibrary>, cx: &mut App) {
    cx.default_global::<Installs>().page = Some(page);
}

/// Leaves the page out of what happens, for a test that tells it itself.
#[cfg(test)]
pub(super) fn forget_page(cx: &mut App) {
    cx.default_global::<Installs>().page = None;
}

/// Queues `jobs`, starting the queue when there is none. Whoever calls it
/// has the bar shown again.
pub(super) fn add(env: &Env, jobs: impl IntoIterator<Item = (Key, Work, u64)>, cx: &mut App) {
    // (A queue without jobs would never say that it is done.)
    let mut jobs = jobs.into_iter().peekable();
    if jobs.peek().is_none() {
        return;
    }
    cx.default_global::<Installs>().notes.clear();
    open(env, cx);
    let state = cx.default_global::<Installs>();
    if let Some(queue) = &state.queue {
        queue.set_sources(env.added.clone());
        let refused = queue.add(jobs);
        state.working |= queue.summary().active();
        if refused > 0 {
            keep_note(false, t(FULL), cx);
        }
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
    let result = mandara_ui::font_library::on_thread("mandara-font-work", work);
    cx.spawn(async move |cx| {
        if let Ok(result) = result.recv().await {
            cx.update(|cx| {
                if cx.default_global::<Installs>().stops == stops {
                    done(result, cx);
                }
            });
        }
    })
    .detach();
}

/// Keeps the notes of what was left in their order: the number of the
/// newest one, and whose turn it is to write.
#[derive(Default)]
struct Noting {
    newest: AtomicU64,
    turn: std::sync::Mutex<()>,
}

/// Notes `left` in `file`, off the window's thread; of several at the same
/// time the newest stays. The answer comes once it is written.
pub(super) fn note_left(file: PathBuf, left: Vec<Left>, cx: &mut App) -> async_channel::Receiver<()> {
    let noting = cx.default_global::<Installs>().noting.clone();
    let this = noting.newest.fetch_add(1, Ordering::AcqRel) + 1;
    mandara_ui::font_library::on_thread("mandara-font-work", move || {
        let _turn = noting.turn.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if noting.newest.load(Ordering::Acquire) == this {
            left::save(&file, &left);
        }
    })
}

/// Tells the page, when there is one, and answers whether there was.
fn on_page(cx: &mut App, tell: impl FnOnce(&mut FontLibrary, &mut Context<FontLibrary>)) -> bool {
    let page = cx.default_global::<Installs>().page.clone();
    page.and_then(|page| page.upgrade()).map(|page| page.update(cx, tell)).is_some()
}

pub(super) fn say(ok: bool, text: impl Into<SharedString>, cx: &mut App) {
    keep_note(ok, text, cx);
    show(cx);
}

fn keep_note(ok: bool, text: impl Into<SharedString>, cx: &mut App) {
    let state = cx.default_global::<Installs>();
    if state.notes.len() == MAX_NOTES {
        state.notes.remove(0);
    }
    state.said += 1;
    state.notes.push(Note { id: state.said, ok, text: text.into() });
}

/// Has the bar shown again, when the page is there.
fn show(cx: &mut App) {
    on_page(cx, |page, cx| page.changed(&[Part::Bar], cx));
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
            show(cx);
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
    cx.default_global::<Installs>().adding = Some((Fetching(stop.clone()), address.clone()));
    let work = {
        let (env, address, stop) = (env.clone(), address.clone(), stop.clone());
        move || env.sources().fetch_added(&env.net, &address, &stop)
    };
    on_thread(cx, work, move |result, cx| {
        if stop.load(Ordering::Acquire) {
            // Stopped just as it was put in place. Added again meanwhile,
            // it belongs to that.
            let again = cx.default_global::<Installs>().adding.as_ref().is_some_and(|(_, of)| *of == address);
            if !again && !config(cx).read(cx).get().font_library.sources.contains(&address) {
                forget_source(env, address);
            }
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

/// Deletes what was fetched from the source at `address`.
pub(super) fn forget_source(env: Env, address: String) {
    mandara_ui::font_library::on_thread("mandara-font-work", move || env.sources().forget(&address));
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
            note_left(env.left, left, cx);
            return;
        }
        cx.default_global::<Installs>().left = Some(env.left.clone());
        open(&env, cx);
        if let Some(queue) = queue(cx) {
            // Translated where it is shown: the language can change meanwhile.
            queue.add_failed(left, tk("Studio was closed before this was done"));
        }
        show(cx);
    });
}

/// Studio was opened again before it ended: the jobs in `left` go on.
pub(super) fn go_on(env: &Env, left: Vec<Left>, cx: &mut App) {
    note_left(env.left.clone(), Vec::new(), cx);
    let taken_off: Vec<_> = left.into_iter().filter(|job| state(&job.key, cx).is_none()).map(|job| (job.key, job.work, job.bytes)).collect();
    if !taken_off.is_empty() {
        add(&current(env.clone(), cx), taken_off, cx);
        on_page(cx, |page, cx| page.jobs_changed(cx));
    }
}

/// Studio's window is closed: ends what is being worked on, within a short
/// time, notes the rest and calls `done`. When a window opens meanwhile,
/// everything goes on.
pub(super) fn close(done: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    if !cx.has_global::<Installs>() {
        return done(cx);
    }
    let (active, busy) = (summary(cx).active() || cx.global::<Installs>().working, still_at_it(cx));
    let state = cx.global_mut::<Installs>();
    state.adding = None;
    if state.closing.is_some() {
        // Opened and closed again meanwhile: the first one ends Studio.
        return;
    }
    if !busy {
        return done(cx);
    }
    let batch = state.queue.as_ref().filter(|_| active).map(|queue| (queue.env().clone(), queue.finish()));
    if let Some((env, left)) = &batch {
        note_left(env.left.clone(), left.clone(), cx);
    }
    let (env, left) = batch.map_or((None, Vec::new()), |(env, left)| (Some(env), left));
    cx.global_mut::<Installs>().closing = Some(left);
    cx.spawn(async move |cx| {
        let busy = |cx: &mut App| cx.windows().is_empty() && still_at_it(cx);
        for (stop, within) in [(false, FINISH_WITHIN), (true, STOP_WITHIN)] {
            if stop && cx.update(|cx| busy(cx)) {
                cx.update(|cx| cancel(None, cx));
            }
            let since = Instant::now();
            while cx.update(|cx| busy(cx)) && since.elapsed() < within {
                cx.background_executor().timer(FINISH_LOOK).await;
            }
        }
        let (count, noted) = cx.update(|cx| {
            let left = cx.global_mut::<Installs>().closing.take().unwrap_or_default();
            let Some(env) = env else { return (0, None) };
            if !cx.windows().is_empty() {
                go_on(&env, left, cx);
                return (0, None);
            }
            (left.len(), Some(note_left(env.left, left, cx)))
        });
        if let Some(noted) = noted {
            // Studio ends after this.
            let _ = noted.recv().await;
        }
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

/// Whether fonts are being worked on, or what came of it is still on its way.
fn still_at_it(cx: &App) -> bool {
    let state = cx.global::<Installs>();
    summary(cx).active() || state.working || state.telling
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

/// The families waiting or worked on.
pub(super) fn unfinished(cx: &App) -> Vec<Arc<Key>> {
    queue(cx).map(Queue::unfinished).unwrap_or_default()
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

/// Forgets the failures.
pub(super) fn dismiss(cx: &mut App) {
    if let Some(queue) = queue(cx) {
        queue.dismiss(None);
    }
    rest(cx);
}

/// Takes one note away.
pub(super) fn dismiss_note(id: u64, cx: &mut App) {
    cx.default_global::<Installs>().notes.retain(|note| note.id != id);
}

/// The plugin went off: everything stops, installed fonts stay.
pub(super) fn stop(cx: &mut App) {
    if cx.has_global::<Installs>() {
        let state = cx.global_mut::<Installs>();
        // Dropping the queue cancels its jobs.
        state.queue = None;
        state.working = false;
        state.adding = None;
        state.notes = Vec::new();
        state.page = None;
        state.stops += 1;
        if let Some(file) = state.left.take() {
            note_left(file, Vec::new(), cx);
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
            note_left(file, Vec::new(), cx);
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
    let rx = mandara_ui::font_library::on_thread("mandara-fonts-tell", move || shell(vec!["fonts".into(), "reload".into()]));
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
    if matches!(event, Event::Started(_)) && current {
        cx.default_global::<Installs>().working = true;
    }
    if let Event::Finished(key, outcome) = &event
        && current
    {
        if matches!(**outcome, Outcome::Installed(_) | Outcome::Removed(_) | Outcome::Imported(_))
            && let Some(left) = &mut cx.default_global::<Installs>().closing
        {
            left.retain(|job| job.key != **key);
        }
        if let Some((ok, text)) = note(outcome, cx) {
            say(ok, text, cx);
        }
    }
    if let Event::Idle { changed } = event {
        let state = cx.default_global::<Installs>();
        state.working &= state.serial != serial;
        if current {
            rest(cx);
        }
        // Even a stopped queue may have finished a font before.
        if changed {
            mandara_ui::font_library::reload(|c| c.drawn_studio_typography(), |_, _| {}, cx);
            tell_shell(cx);
        }
    }
    on_page(cx, |page, cx| page.on_install(&event, cx));
}

/// What is worth saying about `outcome`, beyond the row's own state.
fn note(outcome: &Outcome, cx: &App) -> Option<(bool, String)> {
    match outcome {
        Outcome::Removed(removed) => {
            let config = mandara_ui::state::config(cx).read(cx);
            let uses: Vec<String> = mandara_ui::font_library::uses(config.get(), &removed.names).into_iter().map(tr).collect();
            let name = removed.names.first().map(String::as_str).unwrap_or_default();
            if !uses.is_empty() {
                return Some((true, tf("{font} was in use ({places}). Mandara draws with another font there until you pick one.", &[("font", &name), ("places", &uses.join(" · "))])));
            }
            let kept = removed.kept.first()?;
            Some((true, tf("Kept {file}: it isn't the file Mandara installed.", &[("file", &kept.display())])))
        }
        Outcome::Imported(report) => {
            let count = report.installed.len();
            let mut text = tn("Installed from your files: 1 family", "Installed from your files: {count} families", count, &[("count", &count)]);
            if let Some((file, why)) = report.skipped.first() {
                text.push_str(". ");
                text.push_str(&tf("Left out {file}: {reason}", &[("file", file), ("reason", why)]));
                if let more @ 1.. = report.skipped.len() - 1 {
                    text.push_str(&format!(" (+{more})"));
                }
            }
            Some((report.skipped.is_empty(), text))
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
