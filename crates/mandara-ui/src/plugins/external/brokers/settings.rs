//! `settings:<pointer>` requests: reading and changing the appearance
//! settings a plugin was granted, like `mandara msg config set` does.
//!
//! Every request is checked here again against the live grant, the scope,
//! the host's allow-list and deny-list ([`settings_scope`]) and the value,
//! whatever the plugin's copy of its access said. Changes are not written
//! one by one: they wait for the next write tick, a newer change to the
//! same settings from the same plugin replaces the older one (a plugin
//! dragging a slider writes at most once a tick; a replacement the live
//! config would refuse is refused at once and leaves the waiting one), and
//! all of them land in one config update through the same live path
//! Studio uses (surfaces update at once, the file is saved after the usual
//! pause). One `set` may change up to [`settings_scope::MAX_BATCH`]
//! settings at once (a preset): they land together or not at all.
//!
//! Settings are committed by the running shell. Studio running on its own
//! ([`SettingsRelay`]) doesn't change its copy of the config and forward
//! the difference: it hands each tick's requests to the shell, which
//! checks the plugin's grant there again (a grant withdrawn in the shell
//! but not yet seen by Studio is refused), applies each `set` all or none
//! to its own config and answers with what really happened ([`command`]).
//! A replacement isn't checked against Studio's copy then (it may be
//! behind the shell's): the waiting change goes along before it, so the
//! shell lands the newer one if it can and the older one otherwise.
//!
//! Only when nothing listens on the shell's socket (so nothing was sent)
//! does Studio commit the requests itself, after checking its own live
//! grants. It never does that through its own config copy, whose edits go
//! on to the shell as a plain config patch without the plugin's identity:
//! it changes the saved config file itself, under the file's lock, and
//! only where the grant saved there is still the one Studio saw (a grant
//! the shell withdrew and saved before it stopped wins), each `set` all or
//! none against the file as it is. Studio then reads the file like any
//! other edit (only when it was written), and nothing is forwarded. One
//! tick's work is in flight at a time ([`Flight`]), so ticks land in order
//! and a drag writes once per completed write. When the shell took the requests
//! but no answer came back in time, the plugin gets [`OUTCOME_UNKNOWN`]:
//! the change may or may not have landed, and Studio doesn't commit it.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::cell::RefCell;
use std::sync::Arc;

use gpui::{App, Global};
use mandara_plugins::Output;
use mandara_plugins::extension::{Access, Capability};
use mandara_plugins::settings_scope::{self, Remote, Request as SettingsRequest};
use mandara_plugins::wasm::Request;
use serde_json::{Value, json};

use super::{deliver, live_access, loaded};

/// Setting requests waiting for the next write, for every plugin together.
const MAX_PENDING: usize = settings_scope::MAX_REMOTE;
/// How long changes gather before they are written in one config update.
const WRITE_TICK: std::time::Duration = std::time::Duration::from_millis(50);

/// Why Studio couldn't hand requests to the shell.
#[derive(Debug)]
pub enum RelayError {
    /// No shell is running: Studio commits the requests itself.
    Offline(String),
    /// The shell refused them all, applying none; every request gets this
    /// answer.
    Failed(String),
    /// They were sent but no answer came back (a timeout, a broken
    /// connection): they may have landed. Every request gets
    /// [`OUTCOME_UNKNOWN`].
    Unknown(String),
}

/// The answer to a `set` the shell took but didn't answer in time: unlike
/// a refusal, the change may have landed (or still land). Read the setting
/// to see.
pub const OUTCOME_UNKNOWN: &str = "the shell didn't answer in time: the change may have landed (read the setting to see)";

/// Installed by the Studio bootstrap when it runs on its own: hands a
/// write tick's requests to the running shell and returns its answers, one
/// per request (`{"ok": answer}` or `{"error": why}`).
#[derive(Clone)]
pub struct SettingsRelay(pub Arc<dyn Fn(&[Remote]) -> Result<Value, RelayError> + Send + Sync>);
impl Global for SettingsRelay {}

/// One request a plugin made: a `get` waiting for the shell, or one `set`
/// (one setting, or a batch applied all or none).
struct Change {
    plugin: String,
    id: u64,
    scope: String,
    request: SettingsRequest,
    /// When the shell commits (Studio on its own): the waiting change this
    /// one replaced, sent before it, so a newer one the shell refuses
    /// leaves it. At most one.
    previous: Option<Box<Change>>,
}

impl Change {
    /// Whether `other` changes exactly the same settings for the same
    /// plugin (a newer one then replaces it). A `get` is never replaced.
    fn same_settings(&self, other: &Change) -> bool {
        match (&self.request, &other.request) {
            (SettingsRequest::Set(a), SettingsRequest::Set(b)) => self.plugin == other.plugin && a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.0 == b.0),
            _ => false,
        }
    }

    /// The answer when a newer change replaced this one.
    fn replaced(&self) -> Value {
        match &self.request {
            SettingsRequest::Set(changes) => match changes.as_slice() {
                [(pointer, _)] => json!({ "pointer": pointer, "replaced": true }),
                changes => json!({ "changes": changes.iter().map(|(pointer, _)| json!({ "pointer": pointer })).collect::<Vec<_>>(), "replaced": true }),
            },
            SettingsRequest::Get(pointer) => json!({ "pointer": pointer, "replaced": true }),
        }
    }
}

/// Runs `request` against `config` (a `set` all or none) and gives the
/// plugin's answer: the value read, or the values as stored.
fn commit(config: &mut mandara_config::ShellConfig, scope: &str, request: &SettingsRequest) -> Result<Value, String> {
    match request {
        SettingsRequest::Get(pointer) => settings_scope::read(config, pointer).map(|value| json!({ "pointer": pointer, "value": value })),
        SettingsRequest::Set(changes) => settings_scope::apply(config, scope, changes).map(|values| stored(changes, values)),
    }
}

/// The answer once written: the values as stored.
fn stored(changes: &[(String, Value)], values: Vec<Value>) -> Value {
    match changes {
        [(pointer, _)] => json!({ "pointer": pointer, "value": values.into_iter().next().unwrap_or(Value::Null) }),
        changes => json!({ "changes": changes.iter().zip(values).map(|((pointer, _), value)| json!({ "pointer": pointer, "value": value })).collect::<Vec<_>>() }),
    }
}

/// Requests waiting for the write tick, whether a tick is scheduled, and
/// whether a tick's work is in flight ([`Flight`]).
#[derive(Default)]
struct Pending {
    changes: Vec<Change>,
    scheduled: bool,
    in_flight: bool,
}

/// Whether the next write tick is due: something waits, none is scheduled
/// and no tick is in flight.
fn due(p: &Pending) -> bool {
    !p.changes.is_empty() && !p.scheduled && !p.in_flight
}

/// A tick's work in flight off the UI thread: Studio waiting for the
/// shell's answers, or committing to the saved file itself. No next tick
/// starts until it lands, so ticks land in the order they were taken
/// (the file's lock alone doesn't order two writers), and what queues
/// meanwhile is coalesced into the one tick after it: a drag writes once
/// per completed write. Whoever holds it finishes the tick; it is moved
/// along, never copied, so the tick can't end early.
#[must_use]
struct Flight(());

impl Flight {
    fn start() -> Flight {
        PENDING.with(|p| p.borrow_mut().in_flight = true);
        Flight(())
    }

    /// The work is done: schedules the next tick if anything waits.
    fn land(self, cx: &mut App) {
        drop(self);
        schedule(cx);
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        PENDING.with(|p| p.borrow_mut().in_flight = false);
    }
}

thread_local! {
    static PENDING: RefCell<Pending> = RefCell::new(Pending::default());
}

/// Runs a `settings:<scope>` request. `get` answers now (in Studio on its
/// own, after the shell answers); `set` answers when its change is written
/// (or replaced by a newer one).
pub(super) fn run(plugin: &str, scope: &str, r: &Request, cx: &mut App) -> Option<Result<Value, String>> {
    match SettingsRequest::parse(scope, &r.operation, &r.payload) {
        Err(why) => Some(Err(why)),
        Ok(SettingsRequest::Get(pointer)) if !cx.has_global::<SettingsRelay>() => {
            let config = crate::state::config(cx).read(cx).snapshot();
            Some(settings_scope::read(&config, &pointer).map(|value| json!({ "pointer": pointer, "value": value })))
        }
        Ok(request) => queue(Change { plugin: plugin.to_string(), id: r.id, scope: scope.to_string(), request, previous: None }, cx),
    }
}

/// Queues a request: a newer change to the same settings from the same
/// plugin replaces the waiting one (which is answered as replaced) once
/// the live config would take it. When the shell commits, its config
/// decides that: the waiting one goes along before it instead.
fn queue(change: Change, cx: &mut App) -> Option<Result<Value, String>> {
    let relayed = cx.has_global::<SettingsRelay>();
    let replaces = PENDING.with(|p| p.borrow().changes.iter().any(|c| c.same_settings(&change)));
    if replaces && !relayed && let SettingsRequest::Set(changes) = &change.request {
        // A refused replacement must not cost the waiting change its turn.
        // Checked on one copy of the live config, thrown away after.
        let mut copy = crate::state::config(cx).read(cx).get().clone();
        if let Err(why) = settings_scope::apply_to_copy(&mut copy, &change.scope, changes) {
            return Some(Err(why));
        }
    }
    let plugin = change.plugin.clone();
    let queued = PENDING.with(|p| coalesce(&mut p.borrow_mut().changes, change, relayed));
    match queued {
        Err(()) => Some(Err("too many setting changes are waiting; try again".into())),
        Ok(replaced) => {
            if let Some((id, answer)) = replaced {
                deliver(&plugin, id, Ok(answer), cx);
            }
            schedule(cx);
            None
        }
    }
}

/// Schedules the write tick, unless one is scheduled or a tick is in
/// flight (it schedules the next when it lands).
fn schedule(cx: &mut App) {
    let schedule = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let due = due(&p);
        p.scheduled |= due;
        due
    });
    if schedule {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(WRITE_TICK).await;
            cx.update(write);
        })
        .detach();
    }
}

/// Requests `pending` holds, each change's previous one counted.
fn requests(pending: &[Change]) -> usize {
    pending.iter().map(|c| 1 + usize::from(c.previous.is_some())).sum()
}

/// Adds `change` to `pending`, replacing a waiting change to the same
/// settings from the same plugin (returned as its id and answer). With
/// `keep_previous` (the shell checks the newer one), the waiting change
/// stays as the newer one's previous, and only one it held is replaced.
/// `Err` when [`MAX_PENDING`] requests already wait (the waiting one then
/// stays as it was).
fn coalesce(pending: &mut Vec<Change>, mut change: Change, keep_previous: bool) -> Result<Option<(u64, Value)>, ()> {
    let Some(at) = pending.iter().position(|c| c.same_settings(&change)) else {
        if requests(pending) >= MAX_PENDING {
            return Err(());
        }
        pending.push(change);
        return Ok(None);
    };
    if !keep_previous {
        let old = pending.remove(at);
        pending.push(change);
        return Ok(Some((old.id, old.replaced())));
    }
    if pending[at].previous.is_none() && requests(pending) >= MAX_PENDING {
        return Err(());
    }
    let mut old = pending.remove(at);
    let replaced = old.previous.take().map(|p| (p.id, p.replaced()));
    change.previous = Some(Box::new(old));
    pending.push(change);
    Ok(replaced)
}

/// Whether `c` is still wanted: its plugin still holds the grant and the
/// request is still open. Returns the grant it holds.
fn wanted(c: &Change, cx: &App) -> Option<Access> {
    live_access(&c.plugin, cx).filter(|a| a.allows(&Capability::Settings(c.scope.clone())) && loaded(&c.plugin).is_some_and(|p| p.borrow().as_ref().is_some_and(|p| p.is_open(c.id))))
}

/// The write tick: every waiting request still allowed (grant, scope and
/// value checked again now) lands in one config update, or goes to the
/// shell in one hand-over; each is answered with the values as stored, or
/// why it was refused (nothing of that change lands then).
fn write(cx: &mut App) {
    let changes = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        p.scheduled = false;
        std::mem::take(&mut p.changes)
    });
    // A revoked grant, an unloaded plugin or a cancelled request drops the
    // change unanswered, like a network request. A previous change goes
    // first.
    let mut wanted_now = Vec::with_capacity(requests(&changes));
    for mut c in changes {
        if let Some(previous) = c.previous.take()
            && let Some(access) = wanted(&previous, cx)
        {
            wanted_now.push((*previous, access.generation));
        }
        if let Some(access) = wanted(&c, cx) {
            wanted_now.push((c, access.generation));
        }
    }
    let changes = wanted_now;
    if changes.is_empty() {
        return;
    }
    match cx.try_global::<SettingsRelay>().cloned() {
        Some(relay) => forward(relay, changes, cx),
        None => commit_here(changes.into_iter().map(|(c, _)| c).collect(), cx),
    }
}

/// Commits requests to this process's config (the shell's, or Studio's
/// when no shell runs) in one update.
fn commit_here(changes: Vec<Change>, cx: &mut App) {
    let mut answers: Vec<(String, u64, Result<Value, String>)> = Vec::with_capacity(changes.len());
    crate::state::update_config(cx, |config| {
        for c in changes {
            let result = commit(config, &c.scope, &c.request);
            answers.push((c.plugin, c.id, result));
        }
    });
    for (plugin, id, result) in answers {
        deliver(&plugin, id, result, cx);
    }
}

/// Hands a tick's requests to the shell (off the UI thread) and answers
/// each with the shell's outcome.
fn forward(relay: SettingsRelay, changes: Vec<(Change, u64)>, cx: &mut App) {
    let flight = Flight::start();
    let remote: Vec<Remote> = changes.iter().map(|(c, generation)| Remote { plugin: c.plugin.clone(), generation: *generation, scope: c.scope.clone(), request: c.request.clone() }).collect();
    cx.spawn(async move |cx| {
        let result = mandara_services::runtime::unblock(move || (relay.0)(&remote)).await;
        cx.update(|cx| match result {
            Ok(answers) => {
                let requests: Vec<&SettingsRequest> = changes.iter().map(|(c, _)| &c.request).collect();
                for ((c, _), result) in changes.iter().zip(answers_of(answers, &requests)) {
                    deliver(&c.plugin, c.id, result, cx);
                }
                flight.land(cx);
            }
            // Nothing was sent, and no shell commits them: Studio does, on
            // the saved file, where its live grants still hold. The tick
            // stays in flight until that write is done.
            Err(RelayError::Offline(why)) => {
                tracing::debug!("plugin settings: no shell ({why}); Studio commits them to the file");
                let still: Vec<(Change, u64)> = changes.into_iter().filter(|(c, generation)| wanted(c, cx).is_some_and(|a| a.generation == *generation)).collect();
                commit_offline(still, flight, cx);
            }
            Err(RelayError::Failed(why)) => {
                for (c, _) in &changes {
                    deliver(&c.plugin, c.id, Err(why.clone()), cx);
                }
                flight.land(cx);
            }
            Err(RelayError::Unknown(why)) => {
                tracing::debug!("plugin settings: no answer from the shell ({why})");
                for (c, _) in &changes {
                    deliver(&c.plugin, c.id, Err(OUTCOME_UNKNOWN.to_string()), cx);
                }
                flight.land(cx);
            }
        });
    })
    .detach();
}

/// The shell's answers, one per request, each `{"ok": answer}` of the
/// request's own shape ([`fits`]) or `{"error": why}`. The shell ran the
/// requests, so an answer of any other shape says nothing of what landed:
/// [`OUTCOME_UNKNOWN`], never success.
fn answers_of(answers: Value, requests: &[&SettingsRequest]) -> Vec<Result<Value, String>> {
    let unknown = || Err(OUTCOME_UNKNOWN.to_string());
    let Value::Array(list) = answers else { return requests.iter().map(|_| unknown()).collect() };
    if list.len() != requests.len() {
        return requests.iter().map(|_| unknown()).collect();
    }
    list.into_iter()
        .zip(requests)
        .map(|(answer, request)| match answer {
            Value::Object(mut map) if map.len() == 1 => match (map.remove("ok"), map.remove("error")) {
                (Some(ok), None) if fits(request, &ok) => Ok(ok),
                (None, Some(Value::String(why))) => Err(why),
                _ => unknown(),
            },
            _ => unknown(),
        })
        .collect()
}

/// Whether `answer` is what [`commit`] answers `request`: `{pointer,
/// value}` for a `get` or a single `set` (its own pointer; the value may
/// be anything, `null` included), `{changes: [{pointer, value}, …]}` for a
/// batch, every pointer the request's, in order.
fn fits(request: &SettingsRequest, answer: &Value) -> bool {
    let one = |answer: &Value, pointer: &str| answer.as_object().is_some_and(|m| m.len() == 2 && m.get("pointer").and_then(Value::as_str) == Some(pointer) && m.contains_key("value"));
    match request {
        SettingsRequest::Get(pointer) => one(answer, pointer),
        SettingsRequest::Set(changes) => match changes.as_slice() {
            [(pointer, _)] => one(answer, pointer),
            changes => answer.as_object().is_some_and(|m| {
                m.len() == 1 && m.get("changes").and_then(Value::as_array).is_some_and(|list| list.len() == changes.len() && list.iter().zip(changes).all(|(answer, (pointer, _))| one(answer, pointer)))
            }),
        },
    }
}

/// A request Studio commits itself (no shell running), with what it is
/// checked against on the saved file: the grant generation Studio saw and
/// the plugin's declared permissions.
struct Offline {
    change: Change,
    generation: u64,
    permissions: Vec<String>,
}

/// Commits requests to the saved config file itself (off the UI thread),
/// answers each, and reads the file back like any other edit when it was
/// written. The tick's `flight` lands once that is done.
fn commit_offline(changes: Vec<(Change, u64)>, flight: Flight, cx: &mut App) {
    let path = crate::state::config(cx).read(cx).path().to_path_buf();
    let mut list = Vec::with_capacity(changes.len());
    for (change, generation) in changes {
        match super::discovered(&change.plugin) {
            Some(d) => list.push(Offline { permissions: d.permissions.clone(), change, generation }),
            None => deliver(&change.plugin, change.id, Err(mandara_i18n::t("Plugin permissions changed. Try again.").to_string()), cx),
        }
    }
    if list.is_empty() {
        flight.land(cx);
        return;
    }
    cx.spawn(async move |cx| {
        let (list, saved) = mandara_services::runtime::unblock(move || {
            let saved = commit_saved(&path, &list);
            (list, saved)
        })
        .await;
        cx.update(|cx| {
            for (o, result) in list.iter().zip(saved.outcomes) {
                deliver(&o.change.plugin, o.change.id, result, cx);
            }
            if saved.written {
                crate::state::reload_config_from_disk(cx).detach();
            }
            flight.land(cx);
        });
    })
    .detach();
}

/// [`commit_saved`]'s answer to each request, and whether the file was
/// written (not when every request was refused, a `get` or changed
/// nothing).
#[derive(Debug, PartialEq)]
struct Saved {
    outcomes: Vec<Result<Value, String>>,
    written: bool,
}

/// Commits `list` to the config file at `path`, in one write at most, each
/// request checked against the file as it is ([`saved_commit`]).
fn commit_saved(path: &std::path::Path, list: &[Offline]) -> Saved {
    match mandara_config::store::edit_file(path, |saved| Ok::<_, std::convert::Infallible>(list.iter().map(|o| saved_commit(saved, o)).collect::<Vec<_>>())) {
        Ok(Ok(edited)) => Saved { outcomes: edited.out, written: edited.written },
        Ok(Err(never)) => match never {},
        Err(why) => Saved { outcomes: list.iter().map(|_| Err(format!("{why:#}"))).collect(), written: false },
    }
}

/// One request against the saved config: refused unless the plugin is on
/// there and its saved grant is still the one Studio saw (any change to a
/// grant, switching the plugin off included, gives it a new generation)
/// and allows the request; a `set` lands all or none against the file.
fn saved_commit(saved: &mut mandara_config::ShellConfig, o: &Offline) -> Result<Value, String> {
    let plugin = &o.change.plugin;
    let access = Access::from_grant(&o.permissions, saved.plugins.grants.get(plugin));
    if access.generation != o.generation || saved.plugins.is_removed(plugin) || saved.plugins.disabled.iter().any(|d| d == plugin) {
        return Err(mandara_i18n::t("Plugin permissions changed. Try again.").to_string());
    }
    let operation = match o.change.request {
        SettingsRequest::Get(_) => "get",
        SettingsRequest::Set(_) => "set",
    };
    if let Some(why) = access.refuse(&Capability::Settings(o.change.scope.clone()), operation) {
        return Err(why);
    }
    commit(saved, &o.change.scope, &o.change.request)
}

/// `plugins settings <requests>`: Studio's plugin settings requests,
/// committed here. Each one's plugin must hold its grant in this config,
/// as Studio saw it (the same generation), and each `set` lands all or
/// none; the answer lists every request's outcome in order.
pub fn command(json: &str, cx: &mut App) -> Result<Output, String> {
    let remote = Remote::parse_list(json)?;
    let checked: Vec<Result<Remote, String>> = remote.into_iter().map(|r| authorize(&r, cx).map(|()| r)).collect();
    let mut outcomes: Vec<Result<Value, String>> = Vec::with_capacity(checked.len());
    crate::state::update_config(cx, |config| {
        for r in checked {
            outcomes.push(r.and_then(|r| commit(config, &r.scope, &r.request)));
        }
    });
    Ok(Value::Array(outcomes.into_iter().map(|r| match r {
        Ok(answer) => json!({ "ok": answer }),
        Err(why) => json!({ "error": why }),
    }).collect()).into())
}

/// The shell's own check of a request Studio handed over.
fn authorize(r: &Remote, cx: &App) -> Result<(), String> {
    let access = live_access(&r.plugin, cx).ok_or_else(|| mandara_i18n::tf("{plugin} is switched off (Studio → Plugins)", &[("plugin", &r.plugin)]))?;
    if access.generation != r.generation {
        return Err(mandara_i18n::t("Plugin permissions changed. Try again.").to_string());
    }
    let operation = match r.request {
        SettingsRequest::Get(_) => "get",
        SettingsRequest::Set(_) => "set",
    };
    match access.refuse(&Capability::Settings(r.scope.clone()), operation) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

/// Plugin `plugin` cancelled these, or unloaded (`None`): their waiting
/// requests go, a previous one too. (Ones already handed to the shell are
/// answered to nobody.)
pub(super) fn stop(plugin: &str, ids: Option<&[u64]>) {
    PENDING.with(|p| cancel(&mut p.borrow_mut().changes, plugin, ids));
}

fn cancel(pending: &mut Vec<Change>, plugin: &str, ids: Option<&[u64]>) {
    let cancelled = |c: &Change| c.plugin == plugin && ids.is_none_or(|ids| ids.contains(&c.id));
    *pending = std::mem::take(pending)
        .into_iter()
        .filter_map(|mut c| {
            if c.previous.as_deref().is_some_and(cancelled) {
                c.previous = None;
            }
            if cancelled(&c) { c.previous.map(|p| *p) } else { Some(c) }
        })
        .collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(plugin: &str, id: u64, pointers: &[&str]) -> Change {
        Change { plugin: plugin.into(), id, scope: "/style".into(), request: SettingsRequest::Set(pointers.iter().map(|p| (p.to_string(), json!(1))).collect()), previous: None }
    }

    fn ids(pending: &[Change]) -> Vec<(u64, Option<u64>)> {
        pending.iter().map(|c| (c.id, c.previous.as_ref().map(|p| p.id))).collect()
    }

    #[test]
    fn a_newer_change_replaces_the_waiting_one_and_the_queue_is_bounded() {
        let mut pending = Vec::new();
        assert_eq!(coalesce(&mut pending, change("a", 1, &["/style/radius_scale"]), false), Ok(None));
        assert_eq!(coalesce(&mut pending, change("b", 2, &["/style/radius_scale"]), false), Ok(None), "another plugin's change waits too");
        assert_eq!(coalesce(&mut pending, change("a", 3, &["/style/radius_scale"]), false), Ok(Some((1, json!({"pointer": "/style/radius_scale", "replaced": true})))));
        assert_eq!(pending.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 3], "one change per plugin and setting, newest last");
        // A batch replaces only a batch of exactly the same settings.
        assert_eq!(coalesce(&mut pending, change("a", 4, &["/style/radius_scale", "/style/shadows"]), false), Ok(None));
        assert_eq!(coalesce(&mut pending, change("a", 5, &["/style/radius_scale", "/style/shadows"]), false).unwrap().unwrap().0, 4);
        assert_eq!(pending.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 3, 5]);
        // A read waiting for the shell is never replaced.
        let get = |id| Change { plugin: "a".into(), id, scope: "/style".into(), request: SettingsRequest::Get("/style/radius_scale".into()), previous: None };
        assert_eq!(coalesce(&mut pending, get(6), false), Ok(None));
        assert_eq!(coalesce(&mut pending, get(7), false), Ok(None));
        for id in 10..10 + (MAX_PENDING as u64 - 5) {
            assert!(coalesce(&mut pending, change("a", id, &[&format!("/style/k{id}")]), false).is_ok());
        }
        assert_eq!(coalesce(&mut pending, change("a", 99, &["/style/other"]), false), Err(()), "bounded");
        assert!(coalesce(&mut pending, change("a", 100, &["/style/radius_scale"]), false).is_ok(), "replacing still fits");
        assert_eq!(pending.len(), MAX_PENDING);
    }

    /// When the shell commits, Studio's copy may be behind it, so a
    /// replacement isn't judged there: the waiting change goes along before
    /// the newer one, and the shell lands the newer one if it can, the
    /// older one otherwise. At most one previous change waits, counted in
    /// the bound; a replacement that doesn't fit leaves the waiting one.
    #[test]
    fn a_relayed_replacement_keeps_the_waiting_change_for_the_shell() {
        let mut pending = Vec::new();
        assert_eq!(coalesce(&mut pending, change("a", 1, &["/theme/source/preset"]), true), Ok(None));
        assert_eq!(coalesce(&mut pending, change("a", 2, &["/theme/source/preset"]), true), Ok(None), "the waiting one isn't dropped");
        assert_eq!(ids(&pending), [(2, Some(1))]);
        assert_eq!(coalesce(&mut pending, change("a", 3, &["/theme/source/preset"]), true), Ok(Some((1, json!({"pointer": "/theme/source/preset", "replaced": true})))), "only the oldest goes");
        assert_eq!(ids(&pending), [(3, Some(2))]);
        assert_eq!(requests(&pending), 2);
        for id in 10..10 + (MAX_PENDING as u64 - 2) {
            assert!(coalesce(&mut pending, change("a", id, &[&format!("/style/k{id}")]), true).is_ok());
        }
        assert_eq!(requests(&pending), MAX_PENDING);
        assert_eq!(coalesce(&mut pending, change("a", 50, &["/style/k10"]), true), Err(()), "a previous wouldn't fit");
        assert!(pending.iter().any(|c| c.id == 10 && c.previous.is_none()), "the waiting one stays");
        assert!(coalesce(&mut pending, change("a", 51, &["/theme/source/preset"]), true).is_ok(), "replacing a previous fits");
        assert_eq!(requests(&pending), MAX_PENDING);
        // The shell lands them in order: a newer one it refuses leaves the
        // previous one landed.
        let mut shell = mandara_config::ShellConfig::default();
        let previous = SettingsRequest::Set(vec![("/style/shadows".into(), json!(!shell.style.shadows))]);
        let newer = SettingsRequest::Set(vec![("/style/shadows".into(), json!("yes"))]);
        assert!(commit(&mut shell, "/style", &previous).is_ok());
        assert!(commit(&mut shell, "/style", &newer).is_err());
        assert_eq!(shell.style.shadows, !mandara_config::ShellConfig::default().style.shadows);
    }

    /// Cancelling a change keeps the one it replaced waiting, and
    /// cancelling that one keeps the newer one.
    #[test]
    fn cancelling_keeps_the_other_of_a_pair() {
        let pair = || {
            let mut pending = Vec::new();
            coalesce(&mut pending, change("a", 1, &["/style/shadows"]), true).unwrap();
            coalesce(&mut pending, change("a", 2, &["/style/shadows"]), true).unwrap();
            coalesce(&mut pending, change("b", 3, &["/style/shadows"]), true).unwrap();
            pending
        };
        let mut pending = pair();
        cancel(&mut pending, "a", Some(&[2]));
        assert_eq!(ids(&pending), [(1, None), (3, None)]);
        let mut pending = pair();
        cancel(&mut pending, "a", Some(&[1]));
        assert_eq!(ids(&pending), [(2, None), (3, None)]);
        let mut pending = pair();
        cancel(&mut pending, "a", None);
        assert_eq!(ids(&pending), [(3, None)]);
    }

    #[test]
    fn answers_name_every_setting_of_a_batch() {
        let one = [("/style/shadows".to_string(), json!(true))];
        assert_eq!(stored(&one, vec![json!(true)]), json!({"pointer": "/style/shadows", "value": true}));
        let batch = change("a", 2, &["/style/shadows", "/style/borders"]);
        let SettingsRequest::Set(changes) = &batch.request else { unreachable!() };
        assert_eq!(stored(changes, vec![json!(true), json!(false)]), json!({"changes": [{"pointer": "/style/shadows", "value": true}, {"pointer": "/style/borders", "value": false}]}));
        assert_eq!(batch.replaced(), json!({"changes": [{"pointer": "/style/shadows"}, {"pointer": "/style/borders"}], "replaced": true}));
    }

    /// Studio answers each plugin with what the shell did, request by
    /// request; an answer of the wrong shape never reads as success.
    #[test]
    fn the_shells_answers_are_matched_to_requests_in_order() {
        let one = SettingsRequest::Set(vec![("/style/shadows".into(), json!(false))]);
        let two = one.clone();
        let answers = json!([{"ok": {"pointer": "/style/shadows", "value": false}}, {"error": "Plugin permissions changed. Try again."}]);
        let got = answers_of(answers, &[&one, &two]);
        assert_eq!(got[0], Ok(json!({"pointer": "/style/shadows", "value": false})));
        assert_eq!(got[1], Err("Plugin permissions changed. Try again.".into()));
        for wrong in [json!([{"ok": 1}]), json!({"ok": 1}), json!([{"ok": 1, "error": "x"}, 5]), Value::Null] {
            assert!(answers_of(wrong, &[&one, &two]).iter().all(|r| *r == Err(OUTCOME_UNKNOWN.to_string())));
        }
    }

    /// A success is the request's own answer, or it isn't one: a missing
    /// body, another pointer or a batch of another length reads as an
    /// unknown outcome. A stored `null` inside a valid answer is a value.
    #[test]
    fn a_success_must_have_the_requests_shape() {
        let single = SettingsRequest::Set(vec![("/style/shadows".into(), json!(false))]);
        let get = SettingsRequest::Get("/style/shadows".into());
        let batch = SettingsRequest::Set(vec![("/style/shadows".into(), json!(false)), ("/style/borders".into(), json!(true))]);
        let unknown = || vec![Err::<Value, String>(OUTCOME_UNKNOWN.to_string())];
        assert_eq!(answers_of(json!([{"ok": null}]), &[&single]), unknown());
        assert_eq!(answers_of(json!([{"ok": {"pointer": "/style/borders", "value": true}}]), &[&single]), unknown());
        assert_eq!(answers_of(json!([{"ok": {"pointer": "/style/shadows"}}]), &[&get]), unknown());
        assert_eq!(answers_of(json!([{"ok": {"pointer": "/style/shadows", "value": null}}]), &[&get]), [Ok(json!({"pointer": "/style/shadows", "value": null}))]);
        assert_eq!(answers_of(json!([{"ok": {"changes": [{"pointer": "/style/shadows", "value": false}]}}]), &[&batch]), unknown());
        assert_eq!(answers_of(json!([{"ok": {"pointer": "/style/shadows", "value": false}}]), &[&batch]), unknown());
        let whole = json!({"changes": [{"pointer": "/style/shadows", "value": false}, {"pointer": "/style/borders", "value": true}]});
        assert_eq!(answers_of(json!([{ "ok": whole.clone() }]), &[&batch]), [Ok(whole)]);
        // What `commit` answers always fits.
        let mut config = mandara_config::ShellConfig::default();
        for request in [&single, &get, &batch] {
            assert!(fits(request, &commit(&mut config, "/style", request).unwrap()));
        }
    }

    /// A grant for `settings:/style` saved for plugin `moon`.
    fn granted(path: &std::path::Path) -> (mandara_config::store::ConfigStore, u64) {
        let mut store = mandara_config::store::ConfigStore::open(path).unwrap();
        store.update(|c| {
            c.plugins.set_granted("moon", "settings:/style", true);
        });
        store.flush().unwrap();
        let generation = store.get().plugins.grants["moon"].generation;
        (store, generation)
    }

    fn offline(id: u64, generation: u64, scope: &str, changes: Vec<(String, Value)>) -> Offline {
        Offline { change: Change { plugin: "moon".into(), id, scope: scope.into(), request: SettingsRequest::Set(changes), previous: None }, generation, permissions: vec![format!("settings:{scope}")] }
    }

    /// With no shell running, Studio commits to the saved file, where the
    /// grant as last saved decides: one the shell withdrew and saved before
    /// it stopped is refused, even though Studio still has the old one.
    #[test]
    fn an_offline_commit_checks_the_grant_saved_in_the_file() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let (mut store, generation) = granted(&path);
        let shadows = !store.get().style.shadows;
        let set = |id| offline(id, generation, "/style", vec![("/style/shadows".into(), json!(shadows))]);
        assert_eq!(commit_saved(&path, &[set(1)]).outcomes, [Ok(json!({"pointer": "/style/shadows", "value": shadows}))]);
        assert_eq!(mandara_config::store::ConfigStore::open(&path).unwrap().get().style.shadows, shadows);
        // The shell withdraws and grants it again, and saves; Studio's copy
        // still has the generation it saw.
        store.update(|c| {
            c.plugins.set_granted("moon", "settings:/style", false);
        });
        store.update(|c| {
            c.plugins.set_granted("moon", "settings:/style", true);
        });
        store.update(|c| c.style.shadows = !shadows);
        store.flush().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(commit_saved(&path, &[set(2)]).outcomes, [Err(mandara_i18n::t("Plugin permissions changed. Try again.").to_string())]);
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "nothing is written");
        // Switched off in the file: refused too.
        store.update(|c| c.plugins.disabled.push("moon".into()));
        store.flush().unwrap();
        let now = store.get().plugins.grants["moon"].generation;
        assert!(commit_saved(&path, &[offline(3, now, "/style", vec![("/style/shadows".into(), json!(shadows))])]).outcomes[0].is_err());
    }

    /// Studio's own commits to the file land in the order their ticks were
    /// taken, even when an earlier one is slow: while one is in flight no
    /// tick is due, and what a drag queues meanwhile waits for it, then
    /// goes in one tick (one write) with the newest value last.
    #[test]
    fn offline_ticks_land_in_order_and_one_at_a_time() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let (_store, generation) = granted(&path);
        let slider = |id, design: &str| offline(id, generation, "/style", vec![("/style/slider_design".into(), json!(design))]);
        PENDING.with(|p| *p.borrow_mut() = Pending::default());
        // The first tick's write is slow.
        let flight = Flight::start();
        let slow = {
            let path = path.clone();
            let first = slider(1, "continuous");
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                commit_saved(&path, &[first])
            })
        };
        // A drag goes on meanwhile: it queues, and no tick is due.
        PENDING.with(|p| {
            let mut p = p.borrow_mut();
            for id in [2, 3, 4] {
                coalesce(&mut p.changes, change("moon", id, &["/style/slider_design"]), true).unwrap();
            }
            assert!(!due(&p), "no tick starts while one is in flight");
        });
        let first = slow.join().unwrap();
        assert!(first.written, "{first:?}");
        drop(flight);
        let queued = PENDING.with(|p| {
            let mut p = p.borrow_mut();
            assert!(due(&p), "the next tick is due once it lands");
            std::mem::take(&mut p.changes)
        });
        assert_eq!(ids(&queued), [(4, Some(3))], "what queued meanwhile goes in one tick");
        // That tick: the waiting change, then the newest, in one write.
        let saved = commit_saved(&path, &[slider(3, "pill"), slider(4, "wavy")]);
        assert!(saved.written && saved.outcomes.iter().all(Result::is_ok), "{saved:?}");
        assert_eq!(mandara_config::store::ConfigStore::open(&path).unwrap().get().style.slider_design, mandara_config::desktop::SliderDesign::Wavy, "the newest tick lands last");
    }

    /// A commit that writes nothing (every request refused, a `get`, or no
    /// change) says so, and the file isn't read back for it.
    #[test]
    fn a_commit_that_writes_nothing_says_so() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let (store, generation) = granted(&path);
        let bytes = std::fs::read(&path).unwrap();
        let get = Offline { change: Change { request: SettingsRequest::Get("/style/shadows".into()), ..offline(1, generation, "/style", Vec::new()).change }, generation, permissions: vec!["settings:/style".into()] };
        let same = offline(2, generation, "/style", vec![("/style/shadows".into(), json!(store.get().style.shadows))]);
        let refused = offline(3, generation + 1, "/style", vec![("/style/shadows".into(), json!(!store.get().style.shadows))]);
        let saved = commit_saved(&path, &[get, same, refused]);
        assert!(!saved.written, "{saved:?}");
        assert!(saved.outcomes[0].is_ok() && saved.outcomes[1].is_ok() && saved.outcomes[2].is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let changed = commit_saved(&path, &[offline(4, generation, "/style", vec![("/style/shadows".into(), json!(!store.get().style.shadows))])]);
        assert!(changed.written);
    }

    /// A preset Studio commits offline lands whole or not at all against
    /// the file: a bar the shell removed (and saved) fails the whole batch.
    #[test]
    fn an_offline_preset_lands_whole_or_not_at_all() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config.toml");
        let mut store = mandara_config::store::ConfigStore::open(&path).unwrap();
        store.update(|c| {
            c.plugins.set_granted("moon", "settings:/bars", true);
        });
        store.flush().unwrap();
        let generation = store.get().plugins.grants["moon"].generation;
        let primary = store.get().bars.primary_id().unwrap().to_string();
        let accent = !store.get().bar().accent_line;
        let batch = vec![(format!("/bars/{primary}/accent_line"), json!(accent)), ("/bars/gone/accent_line".into(), json!(true))];
        let bytes = std::fs::read(&path).unwrap();
        let answers = commit_saved(&path, &[offline(1, generation, "/bars", batch)]).outcomes;
        assert!(answers[0].as_ref().unwrap_err().contains("no setting"), "{answers:?}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "nothing of a refused batch lands");
    }

    /// The shell commits a batch all or none against its own config: a
    /// bar Studio still had but the shell removed fails the whole batch,
    /// and the other setting doesn't land either.
    #[test]
    fn the_shell_commits_a_batch_all_or_none_against_its_own_config() {
        let mut shell = mandara_config::ShellConfig::default();
        let before = shell.clone();
        let primary = format!("/bars/{}/accent_line", shell.bars.primary_id().unwrap());
        let batch = SettingsRequest::Set(vec![(primary, json!(!before.bars.primary().unwrap().accent_line)), ("/bars/gone/accent_line".into(), json!(true))]);
        assert!(commit(&mut shell, "/bars", &batch).unwrap_err().contains("no setting"));
        assert_eq!(shell, before, "nothing of a refused batch lands");
    }
}
