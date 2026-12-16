//! `settings:<pointer>` requests: reading and changing the appearance
//! settings a plugin was granted, like `mandara msg config set` does.
//!
//! Every request is checked here again against the live grant, the scope,
//! the host's allow-list and deny-list ([`settings_scope`]) and the value,
//! whatever the plugin's copy of its access said. Changes are not written
//! one by one: they wait for the next write tick, a newer change to the
//! same setting from the same plugin replaces the older one (a plugin
//! dragging a slider writes at most once a tick), and all of them land in
//! one config update through the same live path Studio uses (surfaces
//! update at once, the file is saved after the usual pause).

use std::cell::RefCell;

use gpui::App;
use mandara_plugins::extension::Capability;
use mandara_plugins::settings_scope;
use mandara_plugins::wasm::Request;
use serde_json::{Value, json};

use super::{deliver, live_access, loaded};

/// Setting changes waiting for the next write, for every plugin together.
const MAX_PENDING: usize = 32;
/// How long changes gather before they are written in one config update.
const WRITE_TICK: std::time::Duration = std::time::Duration::from_millis(50);

/// One change a plugin asked for.
struct Change {
    plugin: String,
    id: u64,
    scope: String,
    pointer: String,
    value: Value,
}

thread_local! {
    /// Changes waiting for the write tick, and whether one is scheduled.
    static PENDING: RefCell<(Vec<Change>, bool)> = const { RefCell::new((Vec::new(), false)) };
}

/// Runs a `settings:<scope>` request. `get` answers now; `set` answers
/// when its change is written (or replaced by a newer one).
pub(super) fn run(plugin: &str, scope: &str, r: &Request, cx: &mut App) -> Option<Result<Value, String>> {
    let Some(pointer) = r.payload.get("pointer").and_then(Value::as_str) else {
        return Some(Err("`pointer` (a setting path such as /bar/height) is needed".into()));
    };
    if let Err(why) = settings_scope::authorize(scope, pointer) {
        return Some(Err(why));
    }
    match r.operation.as_str() {
        "get" => {
            let config = crate::state::config(cx).read(cx).snapshot();
            Some(settings_scope::read(&config, pointer).map(|value| json!({ "pointer": pointer, "value": value })))
        }
        "set" => {
            let Some(value) = r.payload.get("value") else { return Some(Err("`value` is needed".into())) };
            if let Err(why) = settings_scope::check_value(value) {
                return Some(Err(why));
            }
            queue(Change { plugin: plugin.to_string(), id: r.id, scope: scope.to_string(), pointer: pointer.to_string(), value: value.clone() }, cx)
        }
        op => Some(Err(format!("`settings:{scope}` has no operation `{op}`"))),
    }
}

/// Queues a change: a newer one to the same setting from the same plugin
/// replaces the waiting one (which is answered as replaced).
fn queue(change: Change, cx: &mut App) -> Option<Result<Value, String>> {
    enum Queued {
        Added { schedule: bool, replaced: Option<(u64, String)> },
        Full,
    }
    let plugin = change.plugin.clone();
    let queued = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        match coalesce(&mut p.0, change) {
            Err(()) => Queued::Full,
            Ok(replaced) => Queued::Added { schedule: !std::mem::replace(&mut p.1, true), replaced },
        }
    });
    match queued {
        Queued::Full => Some(Err("too many setting changes are waiting; try again".into())),
        Queued::Added { schedule, replaced } => {
            if let Some((id, pointer)) = replaced {
                deliver(&plugin, id, Ok(json!({ "pointer": pointer, "replaced": true })), cx);
            }
            if schedule {
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(WRITE_TICK).await;
                    cx.update(write);
                })
                .detach();
            }
            None
        }
    }
}

/// Adds `change` to `pending`, replacing a waiting change to the same
/// setting from the same plugin (returned as its id and pointer). `Err`
/// when [`MAX_PENDING`] changes already wait.
fn coalesce(pending: &mut Vec<Change>, change: Change) -> Result<Option<(u64, String)>, ()> {
    let replaced = pending.iter().position(|c| c.plugin == change.plugin && c.pointer == change.pointer).map(|at| pending.remove(at)).map(|old| (old.id, old.pointer));
    if pending.len() >= MAX_PENDING {
        return Err(());
    }
    pending.push(change);
    Ok(replaced)
}

/// The write tick: every waiting change still allowed (grant, scope and
/// value checked again now) lands in one config update; each is answered
/// with the value as stored, or why it was refused (nothing changes then).
fn write(cx: &mut App) {
    let changes = PENDING.with(|p| {
        let mut p = p.borrow_mut();
        p.1 = false;
        std::mem::take(&mut p.0)
    });
    // A revoked grant, an unloaded plugin or a cancelled request drops the
    // change unanswered, like a network request.
    let changes: Vec<Change> = changes
        .into_iter()
        .filter(|c| live_access(&c.plugin, cx).is_some_and(|a| a.allows(&Capability::Settings(c.scope.clone()))) && loaded(&c.plugin).is_some_and(|p| p.borrow().as_ref().is_some_and(|p| p.is_open(c.id))))
        .collect();
    if changes.is_empty() {
        return;
    }
    let mut answers: Vec<(String, u64, Result<Value, String>)> = Vec::with_capacity(changes.len());
    crate::state::update_config(cx, |config| {
        for c in changes {
            let result = settings_scope::authorize(&c.scope, &c.pointer)
                .and_then(|()| settings_scope::write(config, &c.pointer, c.value))
                .and_then(|()| settings_scope::read(config, &c.pointer))
                .map(|value| json!({ "pointer": c.pointer, "value": value }));
            answers.push((c.plugin, c.id, result));
        }
    });
    for (plugin, id, result) in answers {
        deliver(&plugin, id, result, cx);
    }
}

/// Plugin `plugin` cancelled these, or unloaded (`None`): their waiting
/// changes go.
pub(super) fn stop(plugin: &str, ids: Option<&[u64]>) {
    PENDING.with(|p| p.borrow_mut().0.retain(|c| c.plugin != plugin || ids.is_some_and(|ids| !ids.contains(&c.id))));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(plugin: &str, id: u64, pointer: &str) -> Change {
        Change { plugin: plugin.into(), id, scope: "/style".into(), pointer: pointer.into(), value: json!(1) }
    }

    #[test]
    fn a_newer_change_replaces_the_waiting_one_and_the_queue_is_bounded() {
        let mut pending = Vec::new();
        assert_eq!(coalesce(&mut pending, change("a", 1, "/style/radius_scale")), Ok(None));
        assert_eq!(coalesce(&mut pending, change("b", 2, "/style/radius_scale")), Ok(None), "another plugin's change waits too");
        assert_eq!(coalesce(&mut pending, change("a", 3, "/style/radius_scale")), Ok(Some((1, "/style/radius_scale".into()))));
        assert_eq!(pending.iter().map(|c| c.id).collect::<Vec<_>>(), [2, 3], "one change per plugin and setting, newest last");
        for id in 10..10 + (MAX_PENDING as u64 - 2) {
            assert!(coalesce(&mut pending, change("a", id, &format!("/style/k{id}"))).is_ok());
        }
        assert_eq!(coalesce(&mut pending, change("a", 99, "/style/other")), Err(()), "bounded");
        assert!(coalesce(&mut pending, change("a", 100, "/style/radius_scale")).is_ok(), "replacing still fits");
        assert_eq!(pending.len(), MAX_PENDING);
    }
}
