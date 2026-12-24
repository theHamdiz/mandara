//! The fonts Studio is installing or removing. The queue outlives the
//! library's page, so leaving it (or hiding Studio) doesn't stop a
//! download; it goes as soon as it has nothing left to do or to report.

use std::sync::Arc;

use gpui::{App, Global, SharedString, WeakEntity};
use mandara_i18n::{t, tf, tr};
use mandara_services::font_library::queue::Summary;
use mandara_services::font_library::{Env, Event, JobState, Key, Outcome, Queue, Work};

use super::FontLibrary;

/// Notes kept while nobody has read them.
const MAX_NOTES: usize = 4;

/// Something to say about a finished job.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Note {
    pub ok: bool,
    pub text: SharedString,
}

#[derive(Default)]
struct Installs {
    queue: Option<Queue>,
    /// Counts queues, so a stopped one's last events are told apart.
    serial: u64,
    /// The page to keep up to date, while it is shown.
    page: Option<WeakEntity<FontLibrary>>,
    notes: Vec<Note>,
}

impl Global for Installs {}

/// Sends progress to `page` from now on.
pub(super) fn watch(page: WeakEntity<FontLibrary>, cx: &mut App) {
    cx.default_global::<Installs>().page = Some(page);
}

/// Queues `jobs`, starting the queue when there is none.
pub(super) fn add(env: &Env, jobs: impl IntoIterator<Item = (Key, Work, u64)>, cx: &mut App) {
    let state = cx.default_global::<Installs>();
    state.notes.clear();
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
    if let Some(queue) = &cx.global::<Installs>().queue {
        queue.set_sources(env.added.clone());
        queue.add(jobs);
    }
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
        state.notes = Vec::new();
        state.page = None;
    }
}

/// Lets go of a queue with nothing to do or to report.
fn rest(cx: &mut App) {
    let summary = summary(cx);
    if !summary.active() && summary.failed == 0 {
        cx.default_global::<Installs>().queue = None;
    }
}

fn on_event(serial: u64, event: Event, cx: &mut App) {
    let current = cx.default_global::<Installs>().serial == serial && queue(cx).is_some();
    if let Event::Finished(_, outcome) = &event
        && current
        && let Some(note) = note(outcome, cx)
    {
        let notes = &mut cx.default_global::<Installs>().notes;
        if notes.len() == MAX_NOTES {
            notes.remove(0);
        }
        notes.push(note);
    }
    if let Event::Idle { changed } = event {
        if current {
            rest(cx);
        }
        // Even a stopped queue may have finished a font before.
        if changed {
            mandara_ui::font_library::reload(|c| c.studio_typography(), |_, _| {}, cx);
            if let Some(shell) = cx.try_global::<crate::perf::ShellIpc>() {
                shell.fire(vec!["fonts".into(), "reload".into()]);
            }
        }
    }
    let page = cx.default_global::<Installs>().page.clone();
    if let Some(page) = page.and_then(|page| page.upgrade()) {
        page.update(cx, |page, cx| page.on_install(&event, cx));
    }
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
