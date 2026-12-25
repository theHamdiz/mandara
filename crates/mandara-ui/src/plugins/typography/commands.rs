//! `fonts search|list|install|remove|sources|reload`: the font library
//! without Studio. `fonts sync` is a core command of its own.
//!
//! Each command opens what it needs on a worker thread and lets go of it
//! when it answers. Searching reads only what was fetched before; fetching
//! happens for `install` and `sources refresh`, which are asked for by name.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use gpui::{App, AsyncApp};
use mandara_config::ShellConfig;
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PluginRegistry};
use mandara_services::font_library::source::{added_id, check_address, find_added, MAX_ADDED};
use mandara_services::font_library::{queue, view, Category, Env, Filter, Installed, Key, Library, Outcome, Script, Sort, State, Work};
use serde_json::{Value, json};

use crate::state::{config, update_config};

/// Families `fonts search` prints unless told otherwise.
const SEARCH_LIMIT: usize = 50;

/// Runs `work` on a thread of its own and answers with its result;
/// `after` runs in the shell first, on success.
fn job(cx: &mut App, work: impl FnOnce() -> Result<Value, String> + Send + 'static, after: impl FnOnce(Value, async_channel::Sender<Result<String, String>>, &mut App) + 'static) -> Output {
    let (tx, rx) = async_channel::bounded::<Result<Value, String>>(1);
    let spawned = std::thread::Builder::new().name("mandara-fonts-cmd".into()).spawn(move || {
        let result = work();
        // The lists it read are gone again.
        mandara_services::memory::request_trim();
        let _ = tx.send_blocking(result);
    });
    if let Err(e) = spawned {
        tracing::warn!("fonts command: {e}");
    }
    let (reply, out) = async_channel::bounded(1);
    cx.spawn(async move |cx: &mut AsyncApp| match rx.recv().await.unwrap_or_else(|_| Err(t("The service did not reply").into())) {
        Ok(value) => cx.update(|cx| after(value, reply, cx)),
        Err(e) => {
            let _ = reply.try_send(Err(e));
        }
    })
    .detach();
    Output::Pending(out)
}

fn answer(value: Value, reply: async_channel::Sender<Result<String, String>>, _: &mut App) {
    let _ = reply.try_send(Ok(serde_json::to_string_pretty(&value).unwrap_or_default()));
}

/// Answers once the shell draws with the fonts as they are now.
fn answer_reloaded(value: Value, reply: async_channel::Sender<Result<String, String>>, cx: &mut App) {
    crate::font_library::reload(|c| &c.typography, move |_, cx| answer(value, reply, cx), cx);
}

fn env(cx: &App) -> Env {
    Env::current(config(cx).read(cx).get().font_library.sources.clone())
}

/// What `fonts search` was asked for.
#[derive(Debug, Default, PartialEq)]
struct Search {
    text: String,
    script: Option<Script>,
    category: Option<Category>,
    variable: bool,
    sort: Sort,
    limit: Option<usize>,
}

fn parse_search(words: &str) -> Result<Search, String> {
    let mut out = Search::default();
    let mut words = words.split_whitespace();
    while let Some(word) = words.next() {
        let mut value = || words.next().ok_or_else(|| tf("{option} needs a value", &[("option", &word)]));
        let unknown = |value: &str| tf("{option} doesn't know {value}", &[("option", &word), ("value", &value)]);
        match word {
            "--script" => {
                let code = value()?;
                out.script = Some(code.as_bytes().try_into().map_err(|_| unknown(code))?);
            }
            "--category" => {
                let name = value()?;
                out.category = Some(Category::parse(name).ok_or_else(|| unknown(name))?);
            }
            "--sort" => {
                let name = value()?;
                out.sort = Sort::parse(name).ok_or_else(|| unknown(name))?;
            }
            "--limit" => {
                let n = value()?;
                out.limit = Some(n.parse().map_err(|_| unknown(n))?);
            }
            "--variable" => out.variable = true,
            option if option.starts_with("--") => return Err(tf("Unknown option {option}", &[("option", &option)])),
            text => {
                if !out.text.is_empty() {
                    out.text.push(' ');
                }
                out.text.push_str(text);
            }
        }
    }
    Ok(out)
}

/// `script` as catalogues spell it (`arab` → `Arab`).
fn script_code(script: Script) -> Script {
    let mut code = script.map(|b| b.to_ascii_lowercase());
    code[0] = code[0].to_ascii_uppercase();
    code
}

fn search(env: &Env, asked: &Search) -> Result<Value, String> {
    let library = env.sources().open();
    if library.is_empty() {
        return Err(t("The font list hasn't been fetched yet: run `mandara msg fonts sources refresh`").into());
    }
    let mut found = Vec::new();
    let filter = Filter { text: &asked.text, category: asked.category, script: asked.script.map(script_code), variable: asked.variable, only: None };
    library.select(&filter, asked.sort, &mut found);
    let installed = env.store.installed();
    let sources: Vec<String> = library.catalogs().iter().map(|c| c.meta().id).collect();
    let fonts: Vec<Value> = found
        .iter()
        .take(asked.limit.unwrap_or(SEARCH_LIMIT))
        .filter_map(|id| {
            let f = library.family(*id)?;
            let source = &sources[id.catalog()];
            Some(json!({
                "family": f.name,
                "designer": f.designer,
                "categories": f.categories().map(Category::slug).collect::<Vec<_>>(),
                "variable": f.variable(),
                "files": f.files,
                "bytes": f.size,
                "source": source,
                "installed": installed.iter().any(|i| i.source == *source && i.family == f.name),
            }))
        })
        .collect();
    Ok(json!({ "total": found.len(), "fonts": fonts }))
}

fn describe(i: &Installed) -> Value {
    json!({ "family": i.family, "names": i.names, "source": i.source, "source_name": i.source_name, "license": i.license, "files": i.fonts().count(), "bytes": i.size(), "installed_at": i.installed_at, "folder": i.folder })
}

/// Comma-separated family names.
fn family_list(text: &str) -> Vec<&str> {
    text.split(',').map(str::trim).filter(|n| !n.is_empty()).collect()
}

/// The files `text` names, when it begins with a path. File names have
/// commas too (`Inter[opsz,wght].ttf`): only one before another path
/// parts two.
fn as_files(text: &str) -> Option<Vec<PathBuf>> {
    const PATH: [char; 2] = ['/', '~'];
    let text = text.trim();
    if !text.starts_with(PATH) {
        return None;
    }
    let whole = mandara_config::paths::expand_tilde(text);
    if whole.exists() {
        return Some(vec![whole]);
    }
    let (mut files, mut from) = (Vec::new(), 0);
    let ends = text.match_indices(',').map(|(at, _)| at).filter(|at| text[at + 1..].trim_start().starts_with(PATH)).chain([text.len()]);
    for end in ends {
        files.push(mandara_config::paths::expand_tilde(text[from..end].trim().trim_end_matches(',')));
        from = end + 1;
    }
    Some(files)
}

/// How a batch of jobs went, as the answer. An error when none went well.
fn outcome(results: Vec<(std::sync::Arc<Key>, Outcome)>, cfg: &ShellConfig) -> Result<Value, String> {
    let (mut installed, mut removed, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    for (key, outcome) in results {
        match outcome {
            Outcome::Installed(i) => installed.push(describe(&i)),
            Outcome::Imported(report) => {
                installed.extend(report.installed.iter().map(describe));
                failed.extend(report.skipped.into_iter().map(|(name, why)| json!({ "file": name, "error": why })));
            }
            Outcome::Removed(r) => removed.push(json!({ "family": key.family, "kept": r.kept, "was_used_for": crate::font_library::uses(cfg, &r.names) })),
            Outcome::Failed(why) => failed.push(json!({ "family": key.family, "error": why })),
            Outcome::Cancelled => failed.push(json!({ "family": key.family, "error": t("Cancelled") })),
        }
    }
    if installed.is_empty() && removed.is_empty()
        && let Some(first) = failed.first()
    {
        let name = first["family"].as_str().or(first["file"].as_str()).unwrap_or_default();
        return Err(format!("{name}: {}", first["error"].as_str().unwrap_or_default()));
    }
    Ok(json!({ "installed": installed, "removed": removed, "failed": failed }))
}

/// The library, fetched first when it never was.
fn library(env: &Env) -> Result<Library, String> {
    let library = env.sources().open();
    if env.sources().state(&library) != State::Missing {
        return Ok(library);
    }
    env.sources().fetch_default(&env.net, false, &AtomicBool::new(false))?;
    Ok(env.sources().open())
}

fn install(env: &Env, text: &str, cfg: &ShellConfig) -> Result<Value, String> {
    if let Some(files) = as_files(text) {
        return outcome(queue::run(env.clone(), vec![(Key::import(&files), Work::Import(files), 0)]), cfg);
    }
    let library = library(env)?;
    let mut jobs = Vec::new();
    for name in family_list(text) {
        let id = library.find(name).ok_or_else(|| tf("{font} isn't in the font library", &[("font", &name)]))?;
        let (Some(family), Some(catalog)) = (library.family(id), library.catalogs().get(id.catalog())) else { continue };
        jobs.push((Key { source: catalog.meta().id, family: family.name.into() }, Work::Install, u64::from(family.size)));
    }
    drop(library);
    outcome(queue::run(env.clone(), jobs), cfg)
}

fn remove(env: &Env, text: &str, cfg: &ShellConfig) -> Result<Value, String> {
    let installed = env.store.installed();
    let mut jobs = Vec::new();
    for name in family_list(text) {
        let before = jobs.len();
        jobs.extend(installed.iter().filter(|i| view::same_family(&i.family, name)).map(|i| (Key { source: i.source.clone(), family: i.family.clone() }, Work::Remove, 0)));
        if jobs.len() == before {
            return Err(tf("{font} isn't installed by Mandara", &[("font", &name)]));
        }
    }
    outcome(queue::run(env.clone(), jobs), cfg)
}

fn sources(env: &Env) -> Value {
    let library = env.sources().open();
    let metas: Vec<_> = library.catalogs().iter().map(|c| (c.meta(), c.len())).collect();
    let mut list: Vec<Value> = metas
        .iter()
        .map(|(m, families)| json!({ "id": m.id, "name": m.name, "homepage": m.homepage, "curated": m.curated, "revision": m.revision, "index_revision": m.index_revision, "fetched_at": m.fetched_at, "families": families }))
        .collect();
    list.extend(env.added.iter().filter(|a| !metas.iter().any(|(m, _)| m.id == added_id(a))).map(|a| json!({ "id": added_id(a), "curated": false, "fetched_at": null })));
    json!({ "sources": list, "added": env.added })
}

fn refresh(env: &Env) -> Result<Value, String> {
    let stop = AtomicBool::new(false);
    env.sources().fetch_default(&env.net, true, &stop)?;
    let failed: Vec<Value> = env.added.iter().filter_map(|a| env.sources().fetch_added(&env.net, a, &stop).err().map(|e| json!({ "address": a, "error": e }))).collect();
    let mut out = sources(env);
    out["failed"] = failed.into();
    Ok(out)
}

pub(super) fn register(r: &mut PluginRegistry) {
    let id = super::ID;
    r.command(
        id,
        CommandSpec::new_output("fonts search", tk("Search the font library's list (fetched before with `fonts sources refresh`); --script Arab, --category serif, --variable, --sort name|styles|size, --limit 50"), |a, cx| {
            let (env, asked) = (env(cx), parse_search(&a.rest(0))?);
            Ok(job(cx, move || search(&env, &asked), answer))
        })
        .arg(ArgSpec::optional("words", ArgKind::String, tk("words in the family's or designer's name, and options")))
        .example("fonts search naskh --script Arab"),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts list", tk("The fonts Mandara installed, with their source, license and size"), |_, cx| {
            let env = env(cx);
            Ok(job(cx, move || Ok(json!({ "folder": env.store.root(), "fonts": env.store.installed().iter().map(describe).collect::<Vec<_>>() })), answer))
        }),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts install", tk("Install font families from the library, or fonts and zip archives from your own files, for you only; every download is checked"), |a, cx| {
            let (env, text, cfg) = (env(cx), a.rest(0), config(cx).read(cx).snapshot());
            Ok(job(cx, move || install(&env, &text, &cfg), answer_reloaded))
        })
        .arg(ArgSpec::required("fonts", ArgKind::String, tk("family names or file paths, separated by commas")))
        .example("fonts install Amiri, Rubik"),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts remove", tk("Remove font families Mandara installed; files you changed or added stay"), |a, cx| {
            let (env, text, cfg) = (env(cx), a.rest(0), config(cx).read(cx).snapshot());
            Ok(job(cx, move || remove(&env, &text, &cfg), answer_reloaded))
        })
        .arg(ArgSpec::required("fonts", ArgKind::String, tk("family names, separated by commas")))
        .example("fonts remove Amiri"),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts sources", tk("Where the font library's fonts are listed, and when each list was fetched"), |_, cx| {
            let env = env(cx);
            Ok(job(cx, move || Ok(sources(&env)), answer))
        }),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts sources refresh", tk("Fetch the newest font lists"), |_, cx| {
            let env = env(cx);
            Ok(job(cx, move || refresh(&env), answer))
        }),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts sources add", tk("Add a font index by its https address; Mandara doesn't vouch for it"), |a, cx| {
            let address = check_address(a.str(0)?)?;
            let mut env = env(cx);
            if env.added.contains(&address) {
                return Err(t("This address is already a source").into());
            }
            if env.added.len() >= MAX_ADDED {
                return Err(t("There are too many sources; remove one first").into());
            }
            env.added.push(address.clone());
            let kept = address.clone();
            Ok(job(
                cx,
                move || env.sources().fetch_added(&env.net, &address, &AtomicBool::new(false)).map(|(name, families)| json!({ "id": added_id(&address), "name": name, "families": families, "curated": false })),
                move |value, reply, cx| {
                    update_config(cx, move |c| {
                        if !c.font_library.sources.contains(&kept) {
                            c.font_library.sources.push(kept);
                        }
                    });
                    answer(value, reply, cx);
                },
            ))
        })
        .arg(ArgSpec::required("address", ArgKind::String, tk("https address of the index")))
        .example("fonts sources add https://example.org/fonts/index.json"),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts sources remove", tk("Take an added font index off the list; its installed fonts stay"), |a, cx| {
            let env = env(cx);
            let address = find_added(&env.added, a.str(0)?).ok_or_else(|| t("This address isn't one of your sources").to_string())?.clone();
            let gone = address.clone();
            update_config(cx, move |c| c.font_library.sources.retain(|s| *s != gone));
            Ok(job(
                cx,
                move || {
                    env.sources().forget(&address);
                    Ok(json!({ "removed": address }))
                },
                answer,
            ))
        })
        .arg(ArgSpec::required("address", ArgKind::String, tk("https address of the index"))),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts reload", tk("Use the library's fonts as they are on disk now (Studio does this after installing or removing one)"), |_, cx| {
            let (reply, out) = async_channel::bounded(1);
            crate::font_library::reload(|c| &c.typography, move |changed, cx| answer(json!({ "changed": changed }), reply, cx), cx);
            Ok(Output::Pending(out))
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_words_and_options_are_told_apart() {
        let s = parse_search("noto naskh --script arab --category serif --variable --sort size --limit 3").unwrap();
        assert_eq!(s, Search { text: "noto naskh".into(), script: Some(*b"arab"), category: Some(Category::Serif), variable: true, sort: Sort::Size, limit: Some(3) });
        assert_eq!(script_code(*b"ARAB"), *b"Arab");
        assert_eq!(parse_search("").unwrap(), Search::default());
        for bad in ["--script", "--script arabic", "--category x", "--limit many", "--wat"] {
            assert!(parse_search(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn families_and_files_are_told_apart() {
        assert_eq!(family_list(" Noto Sans , Amiri,,"), ["Noto Sans", "Amiri"]);
        assert_eq!(as_files("/a/b c.ttf, /d.zip").unwrap(), [PathBuf::from("/a/b c.ttf"), "/d.zip".into()]);
        assert!(as_files("Amiri").is_none() && as_files("").is_none());
        assert_eq!(as_files("/a/Inter[opsz,wght].ttf,~/b.zip ,/c, d.otf").unwrap(), [PathBuf::from("/a/Inter[opsz,wght].ttf"), mandara_config::paths::expand_tilde("~/b.zip"), "/c, d.otf".into()]);
        // One file that is there, whatever its name.
        let dir = tempfile::tempdir().unwrap();
        let odd = dir.path().join("a, ");
        std::fs::create_dir_all(&odd).unwrap();
        let odd = odd.join("b.ttf");
        std::fs::write(&odd, "font").unwrap();
        assert_eq!(as_files(odd.to_str().unwrap()).unwrap(), [odd]);
    }

    /// A path never asks the network, not even when it is wrong.
    #[test]
    fn a_path_never_fetches_the_lists() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("Inter[opsz,wght].ttf");
        let env = Env { store: mandara_services::font_library::Store::at(dir.path().join("fonts")), catalogs: dir.path().join("lists"), ..Env::current(Vec::new()) };
        let error = install(&env, missing.to_str().unwrap(), &ShellConfig::default()).unwrap_err();
        assert!(error.starts_with("Inter[opsz,wght].ttf: "), "{error}");
        assert!(!env.catalogs.exists());
    }

    #[test]
    fn a_batch_answers_with_what_worked_and_what_did_not() {
        let key = |f: &str| std::sync::Arc::new(Key { source: "s".into(), family: f.into() });
        let mut cfg = ShellConfig::default();
        cfg.typography.ui_font = "Cairo".into();
        let removed = mandara_services::font_library::store::Removed { names: vec!["Cairo".into()], kept: Vec::new() };
        let out = outcome(vec![(key("Cairo"), Outcome::Removed(removed)), (key("B"), Outcome::Failed("no".into()))], &cfg).unwrap();
        assert_eq!(out["removed"][0]["was_used_for"][0], "Interface font");
        assert_eq!(out["failed"][0]["error"], "no");
        assert_eq!(outcome(vec![(key("B"), Outcome::Failed("no".into()))], &cfg).unwrap_err(), "B: no");
    }
}
