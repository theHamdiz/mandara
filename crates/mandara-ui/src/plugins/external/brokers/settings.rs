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
//! Only when no shell is running does Studio commit them itself, with its
//! own live grants (it saves the config itself then).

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
    /// The shell couldn't take them; every request gets this answer.
    Failed(String),
}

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
/// whether Studio is waiting for the shell's answers (the next tick waits
/// for them, so the shell applies ticks in order).
#[derive(Default)]
struct Pending {
    changes: Vec<Change>,
    scheduled: bool,
    relaying: bool,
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
        Ok(request) => queue(Change { plugin: plugin.to_string(), id: r.id, scope: scope.to_string(), request }, cx),
    }
}

/// Queues a request: a newer change to the same settings from the same
/// plugin replaces the waiting one (which is answered as replaced) once
/// the live config would take it.
fn queue(change: Change, cx: &mut App) -> Option<Result<Value, String>> {
    let replaces = PENDING.with(|p| p.borrow().changes.iter().any(|c| c.same_settings(&change)));
    if replaces && let SettingsRequest::Set(changes) = &change.request {
        // A refused replacement must not cost the waiting change its turn.
        // Checked on one copy of the live config, thrown away after.
        let mut copy = crate::state::config(cx).read(cx).get().clone();
        if let Err(why) = settings_scope::apply_to_copy(&mut copy, &change.scope, changes) {
            return Some(Err(why));
        }
    }
    let plugin = change.plugin.clone();
    let queued = PENDING.with(|p| coalesce(&mut p.borrow_mut().changes, change));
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

/// Schedules the write tick, unless one is scheduled or the shell's
/// answers to the last one are awaited (they schedule it then).
fn schedule(cx: &mut App) {
    let schedule = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        let due = !p.changes.is_empty() && !p.scheduled && !p.relaying;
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

/// Adds `change` to `pending`, replacing a waiting change to the same
/// settings from the same plugin (returned as its id and answer). `Err`
/// when [`MAX_PENDING`] requests already wait.
fn coalesce(pending: &mut Vec<Change>, change: Change) -> Result<Option<(u64, Value)>, ()> {
    let replaced = pending.iter().position(|c| c.same_settings(&change)).map(|at| pending.remove(at)).map(|old| (old.id, old.replaced()));
    if pending.len() >= MAX_PENDING {
        return Err(());
    }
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
    // change unanswered, like a network request.
    let changes: Vec<(Change, u64)> = changes.into_iter().filter_map(|c| wanted(&c, cx).map(|a| (c, a.generation))).collect();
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
    PENDING.with(|p| p.borrow_mut().relaying = true);
    let remote: Vec<Remote> = changes.iter().map(|(c, generation)| Remote { plugin: c.plugin.clone(), generation: *generation, scope: c.scope.clone(), request: c.request.clone() }).collect();
    let changes: Vec<Change> = changes.into_iter().map(|(c, _)| c).collect();
    cx.spawn(async move |cx| {
        let result = mandara_services::runtime::unblock(move || (relay.0)(&remote)).await;
        cx.update(|cx| {
            PENDING.with(|p| p.borrow_mut().relaying = false);
            match result {
                Ok(answers) => {
                    for (c, result) in changes.iter().zip(answers_of(answers, changes.len())) {
                        deliver(&c.plugin, c.id, result, cx);
                    }
                }
                // No shell to commit them: Studio saves the config itself
                // now, so its own live grants decide.
                Err(RelayError::Offline(why)) => {
                    tracing::debug!("plugin settings: no shell ({why}); Studio commits them");
                    let still: Vec<Change> = changes.into_iter().filter(|c| wanted(c, cx).is_some()).collect();
                    if !still.is_empty() {
                        commit_here(still, cx);
                    }
                }
                Err(RelayError::Failed(why)) => {
                    for c in &changes {
                        deliver(&c.plugin, c.id, Err(why.clone()), cx);
                    }
                }
            }
            schedule(cx);
        });
    })
    .detach();
}

/// The shell's answers, one per request; any other shape answers every
/// request with an error (nothing is assumed to have landed).
fn answers_of(answers: Value, count: usize) -> Vec<Result<Value, String>> {
    let wrong = || (0..count).map(|_| Err("the shell's answer didn't match the request".to_string())).collect();
    let Value::Array(list) = answers else { return wrong() };
    if list.len() != count {
        return wrong();
    }
    list.into_iter()
        .map(|answer| match answer {
            Value::Object(mut map) => match (map.remove("ok"), map.remove("error")) {
                (Some(ok), None) => Ok(ok),
                (None, Some(Value::String(why))) => Err(why),
                _ => Err("the shell's answer didn't match the request".to_string()),
            },
            _ => Err("the shell's answer didn't match the request".to_string()),
        })
        .collect()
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
/// requests go. (Ones already handed to the shell are answered to nobody.)
pub(super) fn stop(plugin: &str, ids: Option<&[u64]>) {
    PENDING.with(|p| p.borrow_mut().changes.retain(|c| c.plugin != plugin || ids.is_some_and(|ids| !ids.contains(&c.id))));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(plugin: &str, id: u64, pointers: &[&str]) -> Change {
        Change { plugin: plugin.into(), id, scope: "/style".into(), request: SettingsRequest::Set(pointers.iter().map(|p| (p.to_string(), json!(1))).collect()) }
    }

    #[test]
    fn a_newer_change_replaces_the_waiting_one_and_the_queue_is_bounded() {
        let mut pending = Vec::new();
        assert_eq!(coalesce(&mut pending, change("a", 1, &["/style/radius_scale"])), Ok(None));
        assert_eq!(coalesce(&mut pending, change("b", 2, &["/style/radius_scale"])), Ok(None), "another plugin's change waits too");
        assert_eq!(coalesce(&mut pending, change("a", 3, &["/style/radius_scale"])), Ok(Some((1, json!({"pointer": "/style/radius_scale", "replaced": true})))));
        assert_eq!(pending.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 3], "one change per plugin and setting, newest last");
        // A batch replaces only a batch of exactly the same settings.
        assert_eq!(coalesce(&mut pending, change("a", 4, &["/style/radius_scale", "/style/shadows"])), Ok(None));
        assert_eq!(coalesce(&mut pending, change("a", 5, &["/style/radius_scale", "/style/shadows"])).unwrap().unwrap().0, 4);
        assert_eq!(pending.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 3, 5]);
        // A read waiting for the shell is never replaced.
        let get = |id| Change { plugin: "a".into(), id, scope: "/style".into(), request: SettingsRequest::Get("/style/radius_scale".into()) };
        assert_eq!(coalesce(&mut pending, get(6)), Ok(None));
        assert_eq!(coalesce(&mut pending, get(7)), Ok(None));
        for id in 10..10 + (MAX_PENDING as u64 - 5) {
            assert!(coalesce(&mut pending, change("a", id, &[&format!("/style/k{id}")])).is_ok());
        }
        assert_eq!(coalesce(&mut pending, change("a", 99, &["/style/other"])), Err(()), "bounded");
        assert!(coalesce(&mut pending, change("a", 100, &["/style/radius_scale"])).is_ok(), "replacing still fits");
        assert_eq!(pending.len(), MAX_PENDING);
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
        let answers = json!([{"ok": {"pointer": "/style/shadows", "value": false}}, {"error": "Plugin permissions changed. Try again."}]);
        let got = answers_of(answers, 2);
        assert_eq!(got[0], Ok(json!({"pointer": "/style/shadows", "value": false})));
        assert_eq!(got[1], Err("Plugin permissions changed. Try again.".into()));
        for wrong in [json!([{"ok": 1}]), json!({"ok": 1}), json!([{"ok": 1, "error": "x"}, 5]), Value::Null] {
            assert!(answers_of(wrong, 2).iter().all(Result::is_err));
        }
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
