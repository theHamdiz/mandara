//! Studio and CLI share the shell's display transaction and countdown.

use crate::perf::{QueryError, ShellQuery};
use gpui::{App, Task};
use mandara_config::outputs::OutputConfig;
use mandara_services::outputs;
use serde_json::{Value, json};

fn available(result: Result<Value, QueryError>) -> Result<Option<Value>, String> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(QueryError::Unavailable(_)) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn request(arguments: Vec<String>, cx: &mut App) -> Task<Result<Option<Value>, String>> {
    // A standalone test keeps its original owner if the shell starts later.
    let query = (!outputs::can_revert())
        .then(|| cx.try_global::<ShellQuery>().cloned())
        .flatten();
    cx.spawn(async move |_| {
        let Some(query) = query else {
            return Ok(None);
        };
        available(mandara_services::runtime::unblock(move || (query.0)(arguments)).await)
    })
}

pub(super) struct Snapshot {
    pub heads: Vec<outputs::Head>,
    pub remaining: Option<std::time::Duration>,
    pub state: outputs::TestState,
}

/// How a test stands by the shell's answer. A shell from before an update
/// only tells the time left.
fn state_of(answer: &Value) -> outputs::TestState {
    let told = serde_json::from_value(answer["revert"].clone()).ok();
    told.unwrap_or(if answer["revert_pending_secs"].is_null() { outputs::TestState::Idle } else { outputs::TestState::Counting })
}

pub(super) fn heads(cx: &mut App) -> Task<Result<Snapshot, String>> {
    let remote = request(vec!["display".into(), "list".into()], cx);
    cx.spawn(async move |_| {
        if let Some(value) = remote.await? {
            return Ok(Snapshot {
                state: state_of(&value),
                heads: serde_json::from_value(value["heads"].clone())
                    .map_err(|error| error.to_string())?,
                remaining: value["revert_pending_secs"]
                    .as_u64()
                    .map(std::time::Duration::from_secs),
            });
        }
        outputs::jobs::run(|| {
            outputs::heads().map(|heads| Snapshot {
                heads,
                state: outputs::test_state(),
                remaining: outputs::revert_remaining(),
            })
        })
        .await
    })
}

pub(super) fn test(
    before: Option<Vec<OutputConfig>>,
    outputs: Vec<OutputConfig>,
    profile: Option<String>,
    seconds: u32,
    cx: &mut App,
) -> Task<Result<u32, String>> {
    let document = json!({"before":before,"outputs":outputs,"profile":profile}).to_string();
    let remote = request(vec!["display".into(), "test".into(), document], cx);
    cx.spawn(async move |_| {
        if let Some(value) = remote.await? {
            return value["reverts_in_secs"]
                .as_u64()
                .and_then(|seconds| u32::try_from(seconds).ok())
                .ok_or_else(|| "invalid display countdown reply".into());
        }
        outputs::jobs::run(move || match (before, profile) {
            (Some(before), _) => outputs::apply_edits_with_revert(&before, &outputs, seconds),
            (None, Some(profile)) => outputs::apply_profile_with_revert(&outputs, profile, seconds),
            (None, None) => outputs::apply_with_revert(&outputs, seconds),
        })
        .await
    })
}

pub(super) fn keep(cx: &mut App) -> Task<Result<bool, String>> {
    let remote = request(vec!["display".into(), "confirm".into()], cx);
    cx.spawn(async move |cx| {
        if let Some(value) = remote.await? {
            return value["kept"]
                .as_bool()
                .ok_or_else(|| "invalid display confirmation reply".into());
        }
        cx.update(mandara_ui::plugins::displays::keep).await
    })
}

pub(super) fn revert(cx: &mut App) -> Task<Result<bool, String>> {
    let remote = request(vec!["display".into(), "revert".into()], cx);
    cx.spawn(async move |_| {
        if let Some(value) = remote.await? {
            return value["reverted"]
                .as_bool()
                .ok_or_else(|| "invalid display revert reply".into());
        }
        outputs::jobs::run(outputs::revert_now).await
    })
}

/// The arrangement on the screens, to save it: not while it is only tested.
pub(super) fn to_save(cx: &mut App) -> Task<Result<Vec<OutputConfig>, String>> {
    let now = heads(cx);
    let saved = mandara_ui::state::config(cx).read(cx).get().compositor.outputs.clone();
    cx.spawn(async move |_| Ok(mandara_config::outputs::with_saved_vrr(chosen(now.await?)?, &saved)))
}

fn chosen(now: Snapshot) -> Result<Vec<OutputConfig>, String> {
    match now.state {
        outputs::TestState::Counting | outputs::TestState::Reverting => Err(outputs::still_testing()),
        _ => Ok(now.heads.iter().map(outputs::Head::to_config).collect()),
    }
}

/// The displays stay as they are, though a change couldn't be undone.
pub(super) fn dismiss(cx: &mut App) -> Task<Result<(), String>> {
    let remote = request(vec!["display".into(), "dismiss".into()], cx);
    cx.spawn(async move |_| {
        if remote.await?.is_none() {
            outputs::jobs::run(outputs::dismiss).await?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use outputs::TestState;

    #[test]
    fn what_is_only_tested_is_not_saved() {
        let states = [TestState::Idle, TestState::Reverted, TestState::Failed, TestState::Counting, TestState::Reverting];
        let saved = states.map(|state| chosen(Snapshot { state, heads: Vec::new(), remaining: None }).is_ok());
        assert_eq!(saved, [true, true, true, false, false]);
    }

    #[test]
    fn the_shell_tells_how_a_test_stands_and_an_older_one_only_the_time_left() {
        let states = [TestState::Idle, TestState::Counting, TestState::Reverting, TestState::Reverted, TestState::Failed];
        for state in states {
            assert_eq!(state_of(&json!({"revert": state, "revert_pending_secs": null})), state);
        }
        assert_eq!(state_of(&json!({"revert_pending_secs": 3})), TestState::Counting);
        assert_eq!(state_of(&json!({"revert_pending_secs": null})), TestState::Idle);
    }

    #[test]
    fn only_an_unavailable_shell_allows_a_standalone_transaction() {
        assert!(
            available(Err(QueryError::Unavailable("not running".into())))
                .unwrap()
                .is_none()
        );
        assert!(available(Err(QueryError::Failed("timed out after sending".into()))).is_err());
        assert_eq!(
            available(Ok(json!({"kept":true}))).unwrap().unwrap()["kept"],
            true
        );
    }
}
