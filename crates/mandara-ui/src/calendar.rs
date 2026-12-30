//! Calendar events for the clock panel and reminders (`[calendar]`).
//!
//! Sources (ICS subscriptions and local files / folders) are loaded off the
//! UI thread by [`mandara_services::calendar`], refreshed every
//! `refresh_minutes` and whenever the source list changes. A light ticker
//! posts a notification when an event's reminder time passes.
//!
//! The person's own events ([`own`]) come from a file in Mandara's data
//! folder. They need no source, and a change to them shows at once without
//! loading the others again.

mod own_commands;

use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Local};
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use mandara_config::desktop::{CalendarConfig, CalendarSource};
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PluginRegistry};
use mandara_services::calendar::own::{self, Done, Draft, Entry, Problem};
use mandara_services::calendar::{self, Event, OWN, Occurrence};
use mandara_theme::Color;
use serde_json::json;

use crate::state::{config, update_config};

/// Reminder times when the bar's custom time pattern is invalid.
const REMINDER_TIME_FALLBACK: &str = "%H:%M";
/// The reminder timer wakes at least this often to compare the clock with
/// the next reminder (a cheap comparison; it catches up after a suspend,
/// which a long timer would sleep through).
const REMINDER_TICK: Duration = Duration::from_secs(30);
/// When no reminder falls inside the horizon, the events are scanned again
/// after this long.
const REMINDER_RESCAN: chrono::Duration = chrono::Duration::hours(1);
/// Shortest refresh honoured, minutes.
const MIN_REFRESH_MIN: u32 = 5;
/// Seconds per minute.
const S_PER_MIN: u64 = 60;
/// Reminders whose time passed longer ago than this (asleep, shell
/// restarted) are not posted late.
const STALE_REMINDER: chrono::Duration = chrono::Duration::minutes(5);
/// Days scanned ahead for reminders (longest alarm lead honoured).
const REMINDER_HORIZON_DAYS: i64 = 8;
/// How often `calendar refresh` checks whether the reload finished.
const RELOAD_POLL: Duration = Duration::from_millis(100);
/// Reply channel capacity of pending commands.
const REPLY_QUEUE: usize = 1;

/// Loaded events, tagged with their source index.
#[derive(Default)]
pub struct CalendarStore {
    events: Vec<(usize, Event)>,
    /// Per-source load errors, for Studio / `calendar sources`.
    pub errors: Vec<(usize, String)>,
    /// Bumped on every applied reload (views cache occurrences against it).
    pub generation: u64,
    /// The newest reload started; an older one finishing later is dropped.
    reload_seq: u64,
    /// The newest reload that finished.
    reloaded: u64,
    loaded: Option<Vec<CalendarSource>>,
    /// Whether events were on for the last load: with no source to tell the
    /// two apart, the person's own events still come and go with it.
    loaded_on: bool,
    /// The person's own events file, and whether it is there.
    own_path: PathBuf,
    own_there: bool,
    /// The newest read or change of it that shows ([`Done::revision`]).
    own_revision: u64,
    loading: bool,
    last_check: Option<DateTime<Local>>,
    /// The reminder settings the pending timer was planned with.
    reminder_key: Option<(bool, bool, u32, bool)>,
    /// The `refresh_minutes` the running refresh timer waits.
    refresh_every: u32,
    _refresh: Option<Task<()>>,
    _reminders: Option<Task<()>>,
}

/// The moment the reminder timer fires, and whether a reminder is due then
/// (else it only scans the events again).
#[derive(Copy, Clone)]
struct NextReminder {
    at: DateTime<Local>,
    reminder: bool,
}

/// What one load read from the person's own file, and which changes it can
/// know about.
struct OwnFile {
    revision: u64,
    there: bool,
    events: Vec<Event>,
    error: Option<Problem>,
}

/// Reads the person's own events (nothing but a look when there is no file).
fn read_own(path: &std::path::Path) -> OwnFile {
    let (file, revision) = own::load_counted(path);
    let (there, (events, error)) = match file {
        Ok(None) => (false, (Vec::new(), None)),
        Ok(Some(text)) => (true, own::parse(&text)),
        Err(problem) => (true, (Vec::new(), Some(problem))),
    };
    OwnFile { revision, there, events, error }
}

/// The colours events show in, by their source.
pub struct SourceColors {
    /// The enabled calendars, in load order.
    sources: Vec<Option<Color>>,
    own: Option<Color>,
}

impl SourceColors {
    pub fn of(cfg: &CalendarConfig) -> Self {
        let color = |hex: &str| Color::from_hex(hex.trim()).ok();
        Self { sources: cfg.sources.iter().filter(|s| s.enabled).map(|s| color(&s.color)).collect(), own: color(&cfg.my_events_color) }
    }

    /// The colour of an event of `source`; `None` is the theme's accent.
    pub fn get(&self, source: usize) -> Option<Color> {
        if source == OWN { self.own } else { self.sources.get(source).copied().flatten() }
    }
}

struct GlobalCalendar(Entity<CalendarStore>);
impl Global for GlobalCalendar {}

/// The calendar store, if [`init`] ran (shell process).
pub fn store(cx: &App) -> Option<Entity<CalendarStore>> {
    cx.try_global::<GlobalCalendar>().map(|g| g.0.clone())
}

impl CalendarStore {
    /// Occurrences overlapping `[from, to)` of the enabled calendars.
    pub fn between(&self, from: DateTime<Local>, to: DateTime<Local>) -> Vec<Occurrence> {
        calendar::occurrences(&self.events, from, to)
    }

    /// Whether there is anything to show: a calendar, or an event of one's
    /// own.
    pub fn has_sources(&self) -> bool {
        self.loaded.as_ref().is_some_and(|s| !s.is_empty()) || self.events.iter().any(|(source, _)| *source == OWN)
    }

    /// The person's own event `uid` as a draft (a series, not one repeat).
    pub fn own_draft(&self, uid: &str) -> Option<Draft> {
        self.events.iter().find(|(source, e)| *source == OWN && e.uid == uid && e.recurrence_id.is_none()).map(|(_, e)| Draft::of(e))
    }

    /// Puts `events` in place of the person's own ones.
    fn set_own(&mut self, events: Vec<Event>, revision: u64) {
        self.events.retain(|(source, _)| *source != OWN);
        self.events.extend(events.into_iter().map(|e| (OWN, e)));
        self.own_revision = revision;
    }

    /// Shows a change to the person's own events, unless a later one already
    /// shows.
    fn own_changed(&mut self, done: Done, cx: &mut Context<Self>) {
        if done.revision < self.own_revision {
            return;
        }
        let shown = config(cx).read(cx).get().calendar.enabled;
        self.own_there = true;
        self.errors.retain(|(source, _)| *source != OWN);
        self.set_own(if shown { done.events } else { Vec::new() }, done.revision);
        self.generation += 1;
        self.plan_reminders(cx);
        cx.notify();
    }

    /// Reloads every enabled source in the background.
    fn reload(&mut self, cfg: &CalendarConfig, cx: &mut Context<Self>) {
        let sources: Vec<CalendarSource> = if cfg.enabled { cfg.sources.iter().filter(|s| s.enabled).cloned().collect() } else { Vec::new() };
        self.loaded = Some(sources.clone());
        self.loaded_on = cfg.enabled;
        self.loading = true;
        self.reload_seq += 1;
        let seq = self.reload_seq;
        let own_path = cfg.enabled.then(|| self.own_path.clone());
        let task = cx.background_executor().spawn(async move {
            let own = own_path.map(|path| read_own(&path));
            let mut events = Vec::new();
            let mut errors = Vec::new();
            for (i, s) in sources.iter().enumerate() {
                // Offline mode: the last cached copy only, no request.
                let offline = calendar::is_remote(&s.location) && mandara_services::offline::is_offline();
                let loaded = if offline { calendar::load_cached(&s.location).map(calendar::Loaded::from).ok_or_else(mandara_services::offline::blocked) } else { calendar::load(&s.location) };
                match loaded {
                    Ok(loaded) => {
                        events.extend(calendar::parse(&loaded.text).into_iter().map(|e| (i, e)));
                        if !loaded.unread.is_empty() {
                            errors.push((i, loaded.unread.join("; ")));
                        }
                    }
                    Err(err) => errors.push((i, err)),
                }
            }
            (events, errors, own)
        });
        cx.spawn(async move |this, cx| {
            let (mut events, mut errors, own) = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.reload_seq != seq {
                    // A newer reload (a config edit during a slow fetch) owns the result.
                    return;
                }
                for (i, err) in &errors {
                    tracing::warn!("calendar source {i}: {err}");
                }
                match own {
                    Some(own) if own.revision > this.own_revision => {
                        if let Some(problem) = &own.error {
                            tracing::warn!("own events: {problem}");
                            errors.push((OWN, problem.to_string()));
                        }
                        events.extend(own.events.into_iter().map(|e| (OWN, e)));
                        this.own_there = own.there;
                        this.own_revision = own.revision;
                    }
                    // Read before a change that shows already: that one stays.
                    Some(_) => events.extend(this.events.drain(..).filter(|(source, _)| *source == OWN)),
                    None => this.own_there = false,
                }
                this.events = events;
                this.errors = errors;
                this.loading = false;
                this.generation += 1;
                this.reloaded = seq;
                this.plan_reminders(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// (Re)starts the periodic refresh, every `minutes` (at least
    /// [`MIN_REFRESH_MIN`]).
    fn start_refresh(&mut self, minutes: u32, cx: &mut Context<Self>) {
        self.refresh_every = minutes;
        let wait = Duration::from_secs(u64::from(minutes.max(MIN_REFRESH_MIN)) * S_PER_MIN);
        self._refresh = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(wait).await;
            let Ok(()) = this.update(cx, |this, cx| {
                let cfg = config(cx).read(cx).snapshot();
                this.reload(&cfg.calendar, cx);
            }) else {
                break;
            };
        }));
    }

    /// Plans the one timer that wakes for the next reminder: the events are
    /// expanded here, once per reload or settings change, not on a tick.
    fn plan_reminders(&mut self, cx: &mut Context<Self>) {
        let cfg = config(cx).read(cx).snapshot();
        let c = &cfg.calendar;
        self.reminder_key = Some((c.enabled, c.reminders, c.reminder_minutes, c.honour_event_alarms));
        self._reminders = None;
        if !c.enabled || !c.reminders || self.events.is_empty() {
            self.last_check = None;
            return;
        }
        let now = Local::now();
        // Reminders count from here on (or from the last check, when one ran).
        self.last_check.get_or_insert(now);
        let lead = Duration::from_secs(u64::from(c.reminder_minutes) * S_PER_MIN);
        let window = self.between(now, now + chrono::Duration::days(REMINDER_HORIZON_DAYS));
        let next = match calendar::next_reminder(&window, now, lead, c.honour_event_alarms) {
            Some(at) => NextReminder { at, reminder: true },
            None => NextReminder { at: now + REMINDER_RESCAN, reminder: false },
        };
        self._reminders = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = (next.at - Local::now()).to_std().unwrap_or(Duration::ZERO).min(REMINDER_TICK);
                if wait.is_zero() {
                    break;
                }
                cx.background_executor().timer(wait).await;
            }
            let _ = this.update(cx, |this, cx| {
                if next.reminder {
                    this.check_reminders(cx);
                }
                this.plan_reminders(cx);
            });
        }));
    }

    /// Posts the reminders that came due since the last check.
    fn check_reminders(&mut self, cx: &mut Context<Self>) {
        let cfg = config(cx).read(cx).snapshot();
        let now = Local::now();
        let after = self.last_check.unwrap_or(now).max(now - STALE_REMINDER);
        self.last_check = Some(now);
        if !cfg.calendar.enabled || !cfg.calendar.reminders || self.events.is_empty() {
            return;
        }
        let window = self.between(now - STALE_REMINDER, now + chrono::Duration::days(REMINDER_HORIZON_DAYS));
        let lead = Duration::from_secs(u64::from(cfg.calendar.reminder_minutes) * S_PER_MIN);
        for (occ, lead) in calendar::due_reminders(&window, after, now, lead, cfg.calendar.honour_event_alarms) {
            let minutes = lead.as_secs() / S_PER_MIN;
            let when = if minutes == 0 { t("Starting now").to_string() } else { tf("In {minutes} min", &[("minutes", &minutes)]) };
            // A bad custom pattern (`%Q`) would panic in `format`; this
            // falls back to 24-hour time and uses the date language.
            let time = crate::widgets::clock::format_with(&occ.start, &cfg.datetime.bar_time_pattern(cfg.general.clock_24h, false), REMINDER_TIME_FALLBACK);
            let body = if occ.location.is_empty() { format!("{when} · {time}") } else { format!("{when} · {time} · {}", occ.location) };
            crate::plugins::notifications::send(
                cx,
                mandara_services::NotificationCommand::Post { app: t("Calendar").into(), icon: "calendar".into(), summary: occ.summary.clone(), body },
            );
        }
    }
}

/// Starts the calendar store: loads sources, follows config changes,
/// refreshes periodically and posts reminders (shell process).
pub fn init(cx: &mut App) {
    init_at(own::path(), cx);
}

/// [`init`] with the person's own events at `own_path`.
pub(crate) fn init_at(own_path: PathBuf, cx: &mut App) {
    let entity = cx.new(|cx: &mut Context<CalendarStore>| {
        let mut store = CalendarStore { own_path, ..Default::default() };
        let cfg = config(cx).read(cx).snapshot();
        store.reload(&cfg.calendar, cx);
        store.start_refresh(cfg.calendar.refresh_minutes, cx);
        store
    });
    // Source edits reload at once; a new refresh interval restarts the
    // timer (it used to wait out the old interval, up to 12 hours).
    let weak = entity.downgrade();
    cx.observe(&config(cx), move |store, cx| {
        let cfg = store.read(cx).snapshot();
        let Some(entity) = weak.upgrade() else { return };
        if entity.read(cx).refresh_every != cfg.calendar.refresh_minutes {
            entity.update(cx, |s, cx| s.start_refresh(cfg.calendar.refresh_minutes, cx));
        }
        let reminder_key = (cfg.calendar.enabled, cfg.calendar.reminders, cfg.calendar.reminder_minutes, cfg.calendar.honour_event_alarms);
        if entity.read(cx).reminder_key != Some(reminder_key) {
            entity.update(cx, |s, cx| s.plan_reminders(cx));
        }
        let wanted: Vec<CalendarSource> = if cfg.calendar.enabled { cfg.calendar.sources.iter().filter(|s| s.enabled).cloned().collect() } else { Vec::new() };
        if entity.read(cx).loaded.as_ref() != Some(&wanted) || entity.read(cx).loaded_on != cfg.calendar.enabled {
            entity.update(cx, |s, cx| s.reload(&cfg.calendar, cx));
        }
    })
    .detach();
    cx.set_global(GlobalCalendar(entity));
}

/// Makes a change to the person's own events off the UI thread and shows it.
/// `change` gets the file's path. Dropping the task leaves the change made.
pub fn change_own(change: impl FnOnce(PathBuf) -> Result<Done, Problem> + Send + 'static, cx: &mut App) -> Task<Result<Entry, Problem>> {
    let Some(store) = store(cx) else { return Task::ready(Err(Problem::Io(t("The calendar isn't running").into()))) };
    let path = store.read(cx).own_path.clone();
    cx.spawn(async move |cx| {
        let done = mandara_services::runtime::unblock(move || change(path)).await?;
        let entry = done.entry.clone();
        cx.update(|cx| store.update(cx, |s, cx| s.own_changed(done, cx)));
        Ok(entry)
    })
}

fn occurrence_list(days: i64, cx: &App) -> Result<serde_json::Value, String> {
    let store = store(cx).ok_or("the calendar isn't running")?;
    let now = Local::now();
    let list: Vec<serde_json::Value> = store.read(cx).between(now, now + chrono::Duration::days(days)).iter().map(Occurrence::to_json).collect();
    Ok(json!(list))
}

/// Source names for display: the configured name, else the file / host.
pub fn source_label(s: &CalendarSource) -> String {
    if !s.name.trim().is_empty() {
        return s.name.clone();
    }
    let loc = s.location.trim().trim_end_matches('/');
    loc.rsplit('/').next().unwrap_or(loc).to_string()
}

pub fn register(r: &mut PluginRegistry) {
    let owner = crate::plugins::clock::ID;
    own_commands::register(owner, r);
    r.command(
        owner,
        CommandSpec::new("calendar", tk("Upcoming calendar events as JSON"), |a, cx| {
            let days = a.get(0).map(str::parse).transpose().map_err(|_| t("Days must be a whole number").to_string())?.unwrap_or_else(|| i64::from(config(cx).read(cx).get().calendar.agenda_days));
            occurrence_list(days, cx)
        })
        .arg(ArgSpec::optional("days", ArgKind::Integer, tk("How many days ahead (default: the agenda length)")))
        .example("calendar")
        .example("calendar 1"),
    );
    r.command(
        owner,
        CommandSpec::new("calendar sources", tk("Configured calendars and their load errors"), |_, cx| {
            let cfg = config(cx).read(cx).snapshot();
            let errors = store(cx).map(|s| s.read(cx).errors.clone()).unwrap_or_default();
            let enabled: Vec<&CalendarSource> = cfg.calendar.sources.iter().filter(|s| s.enabled).collect();
            let mut list = cfg
                .calendar
                .sources
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let loaded_index = enabled.iter().position(|e| std::ptr::eq(*e, s));
                    let error = loaded_index.and_then(|li| errors.iter().find(|(e, _)| *e == li).map(|(_, m)| m.clone()));
                    json!({ "index": i, "name": source_label(s), "location": s.location, "enabled": s.enabled, "color": s.color, "error": error })
                })
                .collect::<Vec<_>>();
            // No index: it can't be removed like a calendar you added.
            if let Some(s) = store(cx).map(|s| s.read(cx)).filter(|s| s.own_there) {
                let error = errors.iter().find(|(source, _)| *source == OWN).map(|(_, m)| m);
                list.push(json!({ "index": null, "name": t("My events"), "location": s.own_path, "enabled": true, "color": cfg.calendar.my_events_color, "error": error, "own": true }));
            }
            Ok(json!(list))
        })
        .example("calendar sources"),
    );
    r.command(
        owner,
        CommandSpec::new("calendar add", tk("Subscribe to an ICS calendar (https / webcal URL, .ics file or folder) or show the birthdays in a contacts file (.vcf)"), |a, cx| {
            let location = a.str(0)?.to_string();
            let name = a.rest(1);
            let entry = CalendarSource { name, location, color: String::new(), enabled: true };
            let label = source_label(&entry);
            update_config(cx, move |c| {
                if !c.calendar.sources.iter().any(|s| s.location == entry.location) {
                    c.calendar.sources.push(entry);
                }
            });
            Ok(json!({ "added": label }))
        })
        .arg(ArgSpec::required("location", ArgKind::String, tk("URL or path")))
        .arg(ArgSpec::optional("name", ArgKind::String, tk("Display name")))
        .example("calendar add webcal://example.com/holidays.ics Holidays")
        .example("calendar add ~/Documents/work.ics Work")
        .example("calendar add ~/Documents/contacts.vcf Birthdays"),
    );
    r.command(
        owner,
        CommandSpec::new("calendar remove", tk("Remove a calendar by index or name"), |a, cx| {
            let key = a.rest(0);
            let sources = config(cx).read(cx).get().calendar.sources.clone();
            let index = key.parse::<usize>().ok().filter(|i| *i < sources.len()).or_else(|| sources.iter().position(|s| source_label(s).eq_ignore_ascii_case(&key) || s.location == key));
            let index = index.ok_or_else(|| tf("No calendar “{name}”", &[("name", &key)]))?;
            update_config(cx, move |c| {
                if index < c.calendar.sources.len() {
                    c.calendar.sources.remove(index);
                }
            });
            Ok(json!({ "removed": index }))
        })
        .arg(ArgSpec::required("calendar", ArgKind::String, tk("Index (see calendar sources) or name")))
        .example("calendar remove 0"),
    );
    r.command(
        owner,
        CommandSpec::new_output("calendar refresh", tk("Fetch every calendar again now"), |_, cx| {
            let store = store(cx).ok_or("the calendar isn't running")?;
            let cfg = config(cx).read(cx).snapshot();
            let asked = store.update(cx, |s, cx| {
                s.reload(&cfg.calendar, cx);
                s.reload_seq
            });
            let (tx, rx) = async_channel::bounded(REPLY_QUEUE);
            cx.spawn(async move |cx| {
                // Reply once the reload lands, or the newer one that replaced it.
                loop {
                    cx.background_executor().timer(RELOAD_POLL).await;
                    let done = cx.update(|cx| store.read(cx).reloaded >= asked);
                    if done {
                        let n = cx.update(|cx| store.read(cx).events.len());
                        let _ = tx.send(Ok(json!({ "events": n }).to_string())).await;
                        break;
                    }
                }
            })
            .detach();
            Ok(Output::Pending(rx))
        })
        .example("calendar refresh"),
    );
}

#[cfg(test)]
pub(crate) mod tests;
