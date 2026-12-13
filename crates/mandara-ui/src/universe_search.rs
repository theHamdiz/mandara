//! GPUI Universe search for the launcher and `universe search` / `universe open`.
//! The catalog loads off the UI thread and is dropped when nothing is using it.

use std::sync::Arc;

use gpui::{App, Global};
use mandara_i18n::tk;
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PluginRegistry};
use mandara_services::studio_feed::{self, UniverseProject};
use serde_json::json;

use crate::launcher_ext::{Hit, HitAction, Lead, PROVIDER_LIMIT};

/// In-memory catalog shared by the open launcher and a search command.
#[derive(Default)]
pub struct UniverseCatalog {
    pub projects: Option<Arc<Vec<UniverseProject>>>,
    loading: bool,
    failed: bool,
    generation: u64,
    views: usize,
    /// Command-only searches that need the catalog without an open launcher.
    commands: usize,
    waiters: Vec<async_channel::Sender<()>>,
}

impl Global for UniverseCatalog {}

/// Bumped when the catalog finishes loading, so an open launcher can refresh.
#[derive(Default)]
pub struct UniverseRevision(pub u64);

impl Global for UniverseRevision {}

/// Projects currently held for search.
pub fn snapshot(cx: &App) -> Arc<Vec<UniverseProject>> {
    cx.try_global::<UniverseCatalog>()
        .and_then(|catalog| catalog.projects.clone())
        .unwrap_or_default()
}

/// Starts a catalog load when none is held and none is in flight.
pub fn ensure(cx: &mut App) {
    let state = cx.default_global::<UniverseCatalog>();
    if state.projects.is_some() || state.loading || state.failed {
        return;
    }
    start(cx);
}

fn start(cx: &mut App) {
    let state = cx.default_global::<UniverseCatalog>();
    state.loading = true;
    state.failed = false;
    let generation = state.generation;
    let task = cx
        .background_executor()
        .spawn(async move { studio_feed::universe() });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| finish(cx, generation, result));
    })
    .detach();
}

fn finish(cx: &mut App, generation: u64, result: Result<Vec<UniverseProject>, String>) {
    let state = cx.default_global::<UniverseCatalog>();
    if state.generation != generation {
        return;
    }
    state.loading = false;
    match result {
        Ok(projects) => {
            state.projects = Some(Arc::new(projects));
            state.failed = false;
        }
        Err(_) => state.failed = true,
    }
    let waiters = std::mem::take(&mut state.waiters);
    for waiter in waiters {
        let _ = waiter.try_send(());
    }
    let revision = cx.default_global::<UniverseRevision>();
    revision.0 = revision.0.wrapping_add(1);
    drop_if_idle(cx);
}

/// Waits until the in-flight load finishes. `None` when the catalog is already settled.
pub fn ready(cx: &mut App) -> Option<async_channel::Receiver<()>> {
    ensure(cx);
    let state = cx.default_global::<UniverseCatalog>();
    if !state.loading {
        return None;
    }
    let (tx, rx) = async_channel::bounded(1);
    state.waiters.push(tx);
    Some(rx)
}

/// Keeps the catalog while a launcher is open.
pub fn retain_view(cx: &mut App) {
    cx.default_global::<UniverseCatalog>().views += 1;
    ensure(cx);
}

/// Drops the catalog after the last launcher closes, unless a command is waiting.
pub fn release_view(cx: &mut App) {
    if !cx.has_global::<UniverseCatalog>() {
        return;
    }
    let state = cx.global_mut::<UniverseCatalog>();
    state.views = state.views.saturating_sub(1);
    if state.views == 0 && state.commands == 0 && state.waiters.is_empty() {
        state.generation = state.generation.wrapping_add(1);
        state.projects = None;
        state.failed = false;
        state.loading = false;
    }
}

/// Keeps the catalog while a `universe` command is in flight.
pub fn retain_command(cx: &mut App) {
    cx.default_global::<UniverseCatalog>().commands += 1;
    ensure(cx);
}

/// Releases a command catalog lease.
pub fn release_command(cx: &mut App) {
    if !cx.has_global::<UniverseCatalog>() {
        return;
    }
    let state = cx.global_mut::<UniverseCatalog>();
    state.commands = state.commands.saturating_sub(1);
    drop_if_idle(cx);
}

fn clear_if_idle(state: &mut UniverseCatalog) {
    if state.views == 0 && state.commands == 0 && state.waiters.is_empty() && !state.loading {
        state.projects = None;
        state.failed = false;
    }
}

/// Drops a catalog that only a finished command needed.
pub fn drop_if_idle(cx: &mut App) {
    if !cx.has_global::<UniverseCatalog>() {
        return;
    }
    clear_if_idle(cx.global_mut::<UniverseCatalog>());
}

/// Launcher rows for GPUI Universe matches. Each row carries the link that opens the project.
pub fn hits(query: &str, projects: &[UniverseProject], limit: usize) -> Vec<Hit> {
    studio_feed::search_universe_linked(projects, query, limit)
        .into_iter()
        .map(|project| {
            let link = studio_feed::project_link(project).expect("linked projects only");
            Hit {
                provider: "universe",
                key: link.to_string(),
                label: project.name.clone(),
                detail: link.to_string(),
                lead: Lead::Icon("globe"),
                badge: tk("GPUI Universe"),
                keywords: format!("{} {}", project.category, project.description),
                action: HitAction::Url(link.to_string()),
            }
        })
        .collect()
}

fn rows(projects: &[UniverseProject], query: &str) -> serde_json::Value {
    let found: Vec<serde_json::Value> =
        studio_feed::search_universe_linked(projects, query, PROVIDER_LIMIT)
            .into_iter()
            .map(|project| {
                let link = studio_feed::project_link(project).expect("linked projects only");
                json!({
                    "name": project.name,
                    "category": project.category,
                    "description": project.description,
                    "link": link,
                    "repo_url": project.repo_url,
                    "website_url": project.website_url,
                    "issues_url": studio_feed::issues_url(&project.repo_url),
                })
            })
            .collect();
    json!(found)
}

fn catalog_load_error(state: &UniverseCatalog) -> Option<String> {
    (state.failed && !state.loading && state.projects.is_none())
        .then(|| mandara_i18n::t("Couldn't load GPUI projects").to_string())
}

fn load_error(cx: &App) -> Option<String> {
    cx.try_global::<UniverseCatalog>()
        .and_then(catalog_load_error)
}

fn try_load_error_reply(cx: &mut App) -> Option<Result<Output, String>> {
    let error = catalog_load_error(cx.try_global::<UniverseCatalog>()?)?;
    release_command(cx);
    Some(Err(error))
}

fn search_command(query: String, cx: &mut App) -> Result<Output, String> {
    retain_command(cx);
    if let Some(projects) = cx
        .try_global::<UniverseCatalog>()
        .and_then(|catalog| catalog.projects.clone())
    {
        let value = rows(&projects, &query);
        release_command(cx);
        return Ok(value.into());
    }
    if let Some(reply) = try_load_error_reply(cx) {
        return reply;
    }
    let ready = ready(cx);
    let (tx, rx) = async_channel::bounded(1);
    cx.spawn(async move |cx| {
        if let Some(ready) = ready {
            let _ = ready.recv().await;
        }
        cx.update(|cx| {
            if let Some(error) = load_error(cx) {
                release_command(cx);
                let _ = tx.try_send(Err(error));
                return;
            }
            let projects = snapshot(cx);
            let value = rows(&projects, &query);
            release_command(cx);
            let _ = tx.try_send(Ok(value.to_string()));
        });
    })
    .detach();
    Ok(rx.into())
}

fn open_target(projects: &[UniverseProject], query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err(mandara_i18n::t("Name a GPUI project or its link").into());
    }
    if query.starts_with("https://") {
        if studio_feed::catalog_link(projects, query) {
            return Ok(query.to_string());
        }
        return Err(mandara_i18n::t("That link is not a GPUI Universe project").into());
    }
    let found = projects
        .iter()
        .find(|project| project.name.eq_ignore_ascii_case(query))
        .or_else(|| {
            studio_feed::search_universe_linked(projects, query, 1)
                .into_iter()
                .next()
        })
        .ok_or_else(|| mandara_i18n::t("No GPUI project matches that name").to_string())?;
    studio_feed::project_link(found)
        .map(str::to_string)
        .ok_or_else(|| mandara_i18n::t("That project has no link to open").into())
}

fn open_command(query: String, cx: &mut App) -> Result<Output, String> {
    retain_command(cx);
    if let Some(projects) = cx
        .try_global::<UniverseCatalog>()
        .and_then(|catalog| catalog.projects.clone())
    {
        match open_target(&projects, &query) {
            Ok(url) => return start_open(url, cx),
            Err(error) => {
                release_command(cx);
                return Err(error);
            }
        }
    }
    if let Some(reply) = try_load_error_reply(cx) {
        return reply;
    }
    let ready = ready(cx);
    let (tx, rx) = async_channel::bounded(1);
    cx.spawn(async move |cx| {
        if let Some(ready) = ready {
            let _ = ready.recv().await;
        }
        cx.update(|cx| {
            if let Some(error) = load_error(cx) {
                release_command(cx);
                let _ = tx.try_send(Err(error));
                return;
            }
            let projects = snapshot(cx);
            match open_target(&projects, &query) {
                Ok(url) => start_open_inner(url, cx, tx),
                Err(error) => {
                    release_command(cx);
                    let _ = tx.try_send(Err(error));
                }
            }
        });
    })
    .detach();
    Ok(rx.into())
}

fn start_open(url: String, cx: &mut App) -> Result<Output, String> {
    let (tx, rx) = async_channel::bounded(1);
    start_open_inner(url, cx, tx);
    Ok(rx.into())
}

fn start_open_inner(url: String, cx: &mut App, tx: async_channel::Sender<Result<String, String>>) {
    cx.spawn(async move |cx| {
        let opened = cx
            .background_executor()
            .spawn(async move {
                mandara_services::session::open_uri(&url)
                    .map(|_| url)
                    .map_err(|e| e.to_string())
            })
            .await;
        cx.update(|cx| {
            release_command(cx);
            let _ = tx.try_send(opened.map(|u| json!({ "opened": u }).to_string()));
        });
    })
    .detach();
}

/// `universe search` and `universe open`.
pub fn register(registry: &mut PluginRegistry) {
    registry.command(
        "core",
        CommandSpec::new_output(
            "universe search",
            tk("Search GPUI Universe projects and return each match with the link that opens it"),
            |args, cx| search_command(args.rest(0), cx),
        )
        .arg(ArgSpec::optional(
            "query",
            ArgKind::String,
            tk("words to look for"),
        ))
        .example("universe search git"),
    );
    registry.command(
        "core",
        CommandSpec::new_output(
            "universe open",
            tk("Open a GPUI Universe project link"),
            |args, cx| open_command(args.rest(0), cx),
        )
        .arg(ArgSpec::required(
            "project",
            ArgKind::String,
            tk("project name or https link"),
        ))
        .example("universe open GitComet"),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> UniverseProject {
        UniverseProject {
            name: "GitComet".into(),
            category: "Apps".into(),
            repo_url: "https://github.com/Auto-Explore/GitComet".into(),
            website_url: String::new(),
            icon: String::new(),
            screenshot: String::new(),
            description: "Git interface".into(),
        }
    }

    #[test]
    fn launcher_hits_carry_the_project_link() {
        let hits = hits("git", &[sample()], 8);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].label, "GitComet");
        assert_eq!(hits[0].detail, "https://github.com/Auto-Explore/GitComet");
        assert_eq!(
            hits[0].action,
            HitAction::Url("https://github.com/Auto-Explore/GitComet".into())
        );
    }

    #[test]
    fn late_load_drops_catalog_when_no_leases_remain() {
        let mut catalog = UniverseCatalog {
            loading: true,
            commands: 0,
            views: 0,
            ..Default::default()
        };
        clear_if_idle(&mut catalog);
        assert!(
            catalog.projects.is_none(),
            "in-flight load keeps the slot until it settles"
        );

        catalog.loading = false;
        catalog.projects = Some(Arc::new(vec![sample()]));
        clear_if_idle(&mut catalog);
        assert!(
            catalog.projects.is_none(),
            "a load that finishes after the command lease ended must not stay resident"
        );
    }

    #[test]
    fn open_launcher_keeps_catalog_after_idle_clear() {
        let mut catalog = UniverseCatalog {
            loading: false,
            views: 1,
            projects: Some(Arc::new(vec![sample()])),
            ..Default::default()
        };
        clear_if_idle(&mut catalog);
        assert!(
            catalog.projects.is_some(),
            "an open launcher view must keep the catalog"
        );
    }

    #[test]
    fn concurrent_command_does_not_erase_failure_before_waiter_reads() {
        // First `universe search` is still waiting while the catalog is in a settled failure.
        let mut catalog = UniverseCatalog {
            failed: true,
            commands: 1,
            ..Default::default()
        };
        let first_error = catalog_load_error(&catalog).expect("waiter pending");

        // Second command joins before the first waiter runs (old code cleared `failed` here).
        catalog.commands += 1;
        assert!(
            catalog_load_error(&catalog).is_some(),
            "second command should hit the settled-error reply path"
        );
        assert!(catalog.failed, "failed must stay set until idle cleanup");

        assert_eq!(
            catalog_load_error(&catalog).as_deref(),
            Some(first_error.as_str()),
            "first waiter must still see the load error"
        );

        let old_bug = UniverseCatalog {
            failed: false,
            loading: true,
            commands: catalog.commands,
            ..Default::default()
        };
        assert!(
            catalog_load_error(&old_bug).is_none(),
            "resetting failed before the first waiter runs would return an empty catalog"
        );
    }

    #[test]
    fn open_target_accepts_a_name_or_a_catalog_link() {
        let projects = [sample()];
        assert_eq!(
            open_target(&projects, "gitcomet").unwrap(),
            "https://github.com/Auto-Explore/GitComet"
        );
        assert_eq!(
            open_target(&projects, "https://github.com/Auto-Explore/GitComet").unwrap(),
            "https://github.com/Auto-Explore/GitComet"
        );
        assert!(open_target(&projects, "https://example.com/nope").is_err());
        assert!(open_target(&projects, "").is_err());
    }
}
