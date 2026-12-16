//! `settings:<pointer>` requests: reading and changing the appearance
//! settings a plugin was granted, like `mandara msg config set` does.
//!
//! Every request is checked here again against the live grant, the scope,
//! the host's allow-list and deny-list ([`settings_scope`]) and the value,
//! whatever the plugin's copy of its access said. Changes are not written
//! one by one: they wait for the next write tick, a newer change to the
//! same settings from the same plugin replaces the older one (a plugin
//! dragging a slider writes at most once a tick), and all of them land in
//! one config update through the same live path Studio uses (surfaces
//! update at once, the file is saved after the usual pause). One `set` may
//! change up to [`settings_scope::MAX_BATCH`] settings at once (a preset):
//! they land together or not at all.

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

/// One `set` a plugin asked for: one setting, or a batch applied all or
/// none.
struct Change {
    plugin: String,
    id: u64,
    scope: String,
    changes: Vec<(String, Value)>,
}

impl Change {
    /// Whether `other` changes exactly the same settings for the same
    /// plugin (a newer one then replaces it).
    fn same_settings(&self, other: &Change) -> bool {
        self.plugin == other.plugin && self.changes.len() == other.changes.len() && self.changes.iter().zip(&other.changes).all(|(a, b)| a.0 == b.0)
    }

    /// The answer when a newer change replaced this one.
    fn replaced(&self) -> Value {
        match self.changes.as_slice() {
            [(pointer, _)] => json!({ "pointer": pointer, "replaced": true }),
            changes => json!({ "changes": changes.iter().map(|(pointer, _)| json!({ "pointer": pointer })).collect::<Vec<_>>(), "replaced": true }),
        }
    }

    /// The answer once written: the values as stored.
    fn stored(&self, values: Vec<Value>) -> Value {
        match self.changes.as_slice() {
            [(pointer, _)] => json!({ "pointer": pointer, "value": values.into_iter().next().unwrap_or(Value::Null) }),
            changes => json!({ "changes": changes.iter().zip(values).map(|((pointer, _), value)| json!({ "pointer": pointer, "value": value })).collect::<Vec<_>>() }),
        }
    }
}

thread_local! {
    /// Changes waiting for the write tick, and whether one is scheduled.
    static PENDING: RefCell<(Vec<Change>, bool)> = const { RefCell::new((Vec::new(), false)) };
}

/// Runs a `settings:<scope>` request. `get` answers now; `set` answers
/// when its change is written (or replaced by a newer one).
pub(super) fn run(plugin: &str, scope: &str, r: &Request, cx: &mut App) -> Option<Result<Value, String>> {
    match settings_scope::Request::parse(scope, &r.operation, &r.payload) {
        Err(why) => Some(Err(why)),
        Ok(settings_scope::Request::Get(pointer)) => {
            let config = crate::state::config(cx).read(cx).snapshot();
            Some(settings_scope::read(&config, &pointer).map(|value| json!({ "pointer": pointer, "value": value })))
        }
        Ok(settings_scope::Request::Set(changes)) => queue(Change { plugin: plugin.to_string(), id: r.id, scope: scope.to_string(), changes }, cx),
    }
}

/// Queues a change: a newer one to the same settings from the same plugin
/// replaces the waiting one (which is answered as replaced).
fn queue(change: Change, cx: &mut App) -> Option<Result<Value, String>> {
    enum Queued {
        Added { schedule: bool, replaced: Option<(u64, Value)> },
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
            if let Some((id, answer)) = replaced {
                deliver(&plugin, id, Ok(answer), cx);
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
/// settings from the same plugin (returned as its id and answer). `Err`
/// when [`MAX_PENDING`] changes already wait.
fn coalesce(pending: &mut Vec<Change>, change: Change) -> Result<Option<(u64, Value)>, ()> {
    let replaced = pending.iter().position(|c| c.same_settings(&change)).map(|at| pending.remove(at)).map(|old| (old.id, old.replaced()));
    if pending.len() >= MAX_PENDING {
        return Err(());
    }
    pending.push(change);
    Ok(replaced)
}

/// The write tick: every waiting change still allowed (grant, scope and
/// value checked again now) lands in one config update; each is answered
/// with the values as stored, or why it was refused (nothing of that
/// change lands then).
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
            let result = settings_scope::apply(config, &c.scope, &c.changes).map(|values| c.stored(values));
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

    fn change(plugin: &str, id: u64, pointers: &[&str]) -> Change {
        Change { plugin: plugin.into(), id, scope: "/style".into(), changes: pointers.iter().map(|p| (p.to_string(), json!(1))).collect() }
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
        for id in 10..10 + (MAX_PENDING as u64 - 3) {
            assert!(coalesce(&mut pending, change("a", id, &[&format!("/style/k{id}")])).is_ok());
        }
        assert_eq!(coalesce(&mut pending, change("a", 99, &["/style/other"])), Err(()), "bounded");
        assert!(coalesce(&mut pending, change("a", 100, &["/style/radius_scale"])).is_ok(), "replacing still fits");
        assert_eq!(pending.len(), MAX_PENDING);
    }

    #[test]
    fn answers_name_every_setting_of_a_batch() {
        let one = change("a", 1, &["/style/shadows"]);
        assert_eq!(one.stored(vec![json!(true)]), json!({"pointer": "/style/shadows", "value": true}));
        let batch = change("a", 2, &["/style/shadows", "/style/borders"]);
        assert_eq!(batch.stored(vec![json!(true), json!(false)]), json!({"changes": [{"pointer": "/style/shadows", "value": true}, {"pointer": "/style/borders", "value": false}]}));
        assert_eq!(batch.replaced(), json!({"changes": [{"pointer": "/style/shadows"}, {"pointer": "/style/borders"}], "replaced": true}));
    }
}
