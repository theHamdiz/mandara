//! `fonts search|list|install|remove|sources|reload`: the font library
//! without Studio. `fonts sync` is a core command of its own.
//!
//! Each command opens what it needs on a worker thread and lets go of it
//! when it answers. Searching reads only what was fetched before; fetching
//! happens for `install` and `sources refresh`, which are asked for by name.
//! At most [`AT_ONCE`] run at a time, and switching the plugin off stops
//! them.

// AI agents: follow the rules for plugin code in docs/performance.md.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{App, AsyncApp};
use mandara_config::ShellConfig;
use mandara_i18n::{t, tf, tk};
use mandara_plugins::{ArgKind, ArgSpec, CommandSpec, Output, PluginRegistry};
use mandara_services::font_library::source::{added_id, check_address, find_added, MAX_ADDED};
use mandara_services::font_library::{queue, view, Category, Env, Filter, Halt, Installed, Key, Library, Outcome, Script, Sort, State, Work};
use serde_json::{Value, json};

use mandara_config::paths::expand_tilde;

use crate::state::{config, update_config};

/// Families `fonts search` prints unless told otherwise.
const SEARCH_LIMIT: usize = 50;

/// Commands at work at the same time: each has a thread, and most read the
/// lists.
const AT_ONCE: usize = 4;
static AT_WORK: AtomicUsize = AtomicUsize::new(0);

/// A command's place among the ones at work.
struct Place;

impl Place {
    fn take() -> Result<Self, String> {
        let taken = AT_WORK.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < AT_ONCE).then_some(n + 1));
        taken.map(|_| Self).map_err(|_| t("Too many font commands are running; try again when one is done").into())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        AT_WORK.fetch_sub(1, Ordering::AcqRel);
    }
}

type Reply = async_channel::Sender<Result<String, String>>;
type Answer = Result<Value, String>;

/// Runs `work` on a thread of its own; `after` answers with its result, in
/// the shell. When the plugin goes off meanwhile, `work` is told to stop.
fn job(cx: &mut App, work: impl FnOnce(&Halt) -> Answer + Send + 'static, after: impl FnOnce(Answer, Reply, &mut App) + 'static) -> Result<Output, String> {
    Ok(job_in(Place::take()?, cx, work, after))
}

/// Like [`job`], for a command that changes something first: it takes its
/// place before that.
fn job_in(place: Place, cx: &mut App, work: impl FnOnce(&Halt) -> Answer + Send + 'static, after: impl FnOnce(Answer, Reply, &mut App) + 'static) -> Output {
    let halt = Arc::new(Halt::default());
    let watching = {
        let (halt, offs) = (halt.clone(), config(cx).read(cx).get().plugins.switch_offs(super::ID));
        cx.observe(&config(cx), move |config, cx| {
            let plugins = &config.read(cx).get().plugins;
            // Off and on again counts too.
            if plugins.switch_offs(super::ID) != offs || !super::on_in(plugins, cx) {
                halt.stop();
            }
        })
    };
    let result = crate::font_library::on_thread("mandara-fonts-cmd", move || {
        let _place = place;
        let result = work(&halt);
        // The lists it read are gone again.
        mandara_services::memory::request_trim();
        result
    });
    let (reply, out) = async_channel::bounded(1);
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = result.recv().await.unwrap_or_else(|_| Err(t("The service did not reply").into()));
        drop(watching);
        cx.update(|cx| after(result, reply, cx));
    })
    .detach();
    Output::Pending(out)
}

fn answer(result: Answer, reply: Reply, _: &mut App) {
    let _ = reply.try_send(result.map(|value| serde_json::to_string_pretty(&value).unwrap_or_default()));
}

/// Answers once the shell draws with the fonts as they are now: what was
/// done before an error or a stop counts too.
fn answer_reloaded(result: Answer, reply: Reply, cx: &mut App) {
    crate::font_library::reload(|c| c.drawn_typography(), move |_, cx| answer(result, reply, cx), cx);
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

fn search(env: &Env, asked: &Search) -> Answer {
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

/// What `fonts install` was asked for: families, and the files that `text`
/// names by a path. File names have commas too (`Inter[opsz,wght].ttf`): a
/// path goes on until it names a font, an archive or something that is
/// there, or another path begins.
fn wanted(text: &str) -> (Vec<&str>, Vec<PathBuf>) {
    let (mut families, mut files) = (Vec::new(), Vec::new());
    let mut rest = text.trim();
    while !rest.is_empty() {
        let commas = || rest.match_indices(',').map(|(at, _)| at).chain([rest.len()]);
        let end = if is_path(rest) {
            let there = |at: &usize| expand_tilde(rest[..*at].trim()).exists();
            let ends = |at: &usize| is_font_file(rest[..*at].trim()) || at == &rest.len() || is_path(rest[at + 1..].trim_start());
            let end = commas().rfind(there).or_else(|| commas().find(ends)).unwrap_or(rest.len());
            files.push(expand_tilde(rest[..end].trim()));
            end
        } else {
            let end = commas().next().unwrap_or(rest.len());
            families.extend(Some(rest[..end].trim()).filter(|name| !name.is_empty()));
            end
        };
        rest = rest.get(end + 1..).unwrap_or_default().trim_start();
    }
    (families, files)
}

fn is_path(text: &str) -> bool {
    text.starts_with(['/', '~'])
}

/// Whether `name` ends like a font or an archive of fonts.
fn is_font_file(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|end| ["ttf", "otf", "ttc", "otc", "zip"].iter().any(|known| end.eq_ignore_ascii_case(known)))
}

/// The words after `mandara msg fonts install`, with the files among them
/// named in full: the shell has a folder of its own. A word is a file when
/// it is one, ends like one or begins with `./`; a folder isn't, as it may
/// have a family's name.
pub fn install_words(words: &[String]) -> Vec<String> {
    let is_file = |word: &str| is_path(word) || word.starts_with("./") || word.starts_with("../") || is_font_file(word) || Path::new(word).is_file();
    let mut text = String::new();
    let add_file = |text: &mut String, word: &str| {
        let whole = if is_path(word) { word.into() } else { std::path::absolute(word).map_or_else(|_| word.to_owned(), |path| path.to_string_lossy().into_owned()) };
        if !text.is_empty() && !text.ends_with(',') {
            text.push(',');
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&whole);
        text.push(',');
    };
    for word in words {
        let bare = word.trim().trim_end_matches(',');
        let parts: Vec<&str> = bare.split(',').map(str::trim).collect();
        if Path::new(word).is_file() {
            add_file(&mut text, word);
        } else if parts.len() > 1 && parts.iter().all(|part| is_file(part)) {
            parts.iter().for_each(|part| add_file(&mut text, part));
        } else if is_file(bare) {
            add_file(&mut text, bare);
        } else {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
    }
    let text = text.trim_end_matches(',');
    if text.is_empty() { Vec::new() } else { vec![text.to_owned()] }
}

/// How a batch of jobs went, as the answer. An error when none went well.
fn outcome(results: Vec<(Arc<Key>, Outcome)>, cfg: &ShellConfig) -> Answer {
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
fn library(env: &Env, halt: &Halt) -> Result<Library, String> {
    let library = env.sources().open();
    if env.sources().state(&library) != State::Missing {
        return Ok(library);
    }
    env.sources().fetch_default(&env.net, false, halt.flag())?;
    Ok(env.sources().open())
}

fn install(env: &Env, text: &str, cfg: &ShellConfig, halt: &Halt) -> Answer {
    let (families, files) = wanted(text);
    let mut jobs = Vec::new();
    if !families.is_empty() {
        let library = library(env, halt)?;
        for name in families {
            let id = library.find(name).ok_or_else(|| tf("{font} isn't in the font library", &[("font", &name)]))?;
            let (Some(family), Some(catalog)) = (library.family(id), library.catalogs().get(id.catalog())) else { continue };
            jobs.push((Key { source: catalog.meta().id, family: family.name.into() }, Work::Install, u64::from(family.size)));
        }
    }
    if !files.is_empty() {
        jobs.push((Key::import(&files), Work::Import(files), 0));
    }
    outcome(queue::run(env.clone(), jobs, halt), cfg)
}

fn remove(env: &Env, text: &str, cfg: &ShellConfig, halt: &Halt) -> Answer {
    let installed = env.store.installed();
    let mut jobs = Vec::new();
    for name in family_list(text) {
        let before = jobs.len();
        jobs.extend(installed.iter().filter(|i| view::same_family(&i.family, name)).map(|i| (Key { source: i.source.clone(), family: i.family.clone() }, Work::Remove, 0)));
        if jobs.len() == before {
            return Err(tf("{font} isn't installed by Mandara", &[("font", &name)]));
        }
    }
    outcome(queue::run(env.clone(), jobs, halt), cfg)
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

fn refresh(env: &Env, halt: &Halt) -> Answer {
    let stop = halt.flag();
    env.sources().fetch_default(&env.net, true, stop)?;
    let failed: Vec<Value> = env.added.iter().filter_map(|a| env.sources().fetch_added(&env.net, a, stop).err().map(|e| json!({ "address": a, "error": e }))).collect();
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
            job(cx, move |_| search(&env, &asked), answer)
        })
        .arg(ArgSpec::optional("words", ArgKind::String, tk("words in the family's or designer's name, and options")))
        .example("fonts search naskh --script Arab"),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts list", tk("The fonts Mandara installed, with their source, license and size"), |_, cx| {
            let env = env(cx);
            job(cx, move |_| Ok(json!({ "folder": env.store.root(), "fonts": env.store.installed().iter().map(describe).collect::<Vec<_>>() })), answer)
        }),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts install", tk("Install font families from the library, or fonts and zip archives from your own files, for you only; every download is checked"), |a, cx| {
            let (env, text, cfg) = (env(cx), a.rest(0), config(cx).read(cx).snapshot());
            job(cx, move |halt| install(&env, &text, &cfg, halt), answer_reloaded)
        })
        .arg(ArgSpec::required("fonts", ArgKind::String, tk("family names or file paths, separated by commas")))
        .example("fonts install Amiri, Rubik")
        .example("fonts install ~/Downloads/fonts.zip"),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts remove", tk("Remove font families Mandara installed; files you changed or added stay"), |a, cx| {
            let (env, text, cfg) = (env(cx), a.rest(0), config(cx).read(cx).snapshot());
            job(cx, move |halt| remove(&env, &text, &cfg, halt), answer_reloaded)
        })
        .arg(ArgSpec::required("fonts", ArgKind::String, tk("family names, separated by commas")))
        .example("fonts remove Amiri"),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts sources", tk("Where the font library's fonts are listed, and when each list was fetched"), |_, cx| {
            let env = env(cx);
            job(cx, move |_| Ok(sources(&env)), answer)
        }),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts sources refresh", tk("Fetch the newest font lists"), |_, cx| {
            let env = env(cx);
            job(cx, move |halt| refresh(&env, halt), answer)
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
            job(
                cx,
                move |halt| env.sources().fetch_added(&env.net, &address, halt.flag()).map(|(name, families)| json!({ "id": added_id(&address), "name": name, "families": families, "curated": false })),
                move |added, reply, cx| {
                    if added.is_ok() {
                        update_config(cx, move |c| {
                            if !c.font_library.sources.contains(&kept) {
                                c.font_library.sources.push(kept);
                            }
                        });
                    }
                    answer(added, reply, cx);
                },
            )
        })
        .arg(ArgSpec::required("address", ArgKind::String, tk("https address of the index")))
        .example("fonts sources add https://example.org/fonts/index.json"),
    );
    r.command(
        id,
        CommandSpec::new_output("fonts sources remove", tk("Take an added font index off the list; its installed fonts stay"), |a, cx| {
            let env = env(cx);
            let address = find_added(&env.added, a.str(0)?).ok_or_else(|| t("This address isn't one of your sources").to_string())?.clone();
            let place = Place::take()?;
            let gone = address.clone();
            update_config(cx, move |c| c.font_library.sources.retain(|s| *s != gone));
            Ok(job_in(
                place,
                cx,
                move |_| {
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
            crate::font_library::reload(|c| c.drawn_typography(), move |changed, cx| answer(Ok(json!({ "changed": changed })), reply, cx), cx);
            Ok(Output::Pending(out))
        })
        // Fonts installed just before the plugin went off are still used.
        .works_when_off(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Held by tests that take places: all of them share the count.
    fn turn() -> std::sync::MutexGuard<'static, ()> {
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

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
        let names = |families: &[&'static str], files: &[&str]| (families.to_vec(), files.iter().map(|f| expand_tilde(f)).collect::<Vec<_>>());
        assert_eq!(family_list(" Noto Sans , Amiri,,"), ["Noto Sans", "Amiri"]);
        assert_eq!(wanted(" Noto Sans , Amiri,,"), names(&["Noto Sans", "Amiri"], &[]));
        assert_eq!(wanted("/a/b c.ttf, /d.zip"), names(&[], &["/a/b c.ttf", "/d.zip"]));
        assert_eq!(wanted("/a/Inter[opsz,wght].ttf,~/b.zip ,/c, d.otf"), names(&[], &["/a/Inter[opsz,wght].ttf", "~/b.zip", "/c, d.otf"]));
        assert_eq!(wanted("Amiri, /a/b.ttf, Noto Sans"), names(&["Amiri", "Noto Sans"], &["/a/b.ttf"]));
        // One file that is there, whatever its name.
        let dir = tempfile::tempdir().unwrap();
        let odd = dir.path().join("a, ");
        std::fs::create_dir_all(&odd).unwrap();
        let odd = odd.join("b.ttf");
        std::fs::write(&odd, "font").unwrap();
        assert_eq!(wanted(odd.to_str().unwrap()), (Vec::new(), vec![odd.clone()]));
    }

    /// Names a file beside you as the shell finds it, and leaves families
    /// alone.
    #[test]
    fn files_beside_you_are_named_in_full() {
        let words = |words: &[&str]| install_words(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>()).join(" ");
        let here = |name: &str| std::path::absolute(name).unwrap().to_string_lossy().into_owned();
        // Whether they are there or not.
        assert_eq!(words(&["fonts.zip"]), here("fonts.zip"));
        assert_eq!(words(&["./My.ttf"]), here("My.ttf"));
        assert_eq!(words(&["../My Fonts/A.OTF", "/b/c.ttf", "~/d.ttc"]), format!("{}, /b/c.ttf, ~/d.ttc", here("../My Fonts/A.OTF")));
        assert_eq!(words(&["A.ttf,", "B.ttf"]), format!("{}, {}", here("A.ttf"), here("B.ttf")));
        assert_eq!(words(&["A.ttf, B.ttf"]), format!("{}, {}", here("A.ttf"), here("B.ttf")));
        assert_eq!(words(&["Inter[opsz,wght].ttf"]), here("Inter[opsz,wght].ttf"));
        // This crate's folder has a file and a folder of these names.
        assert_eq!(words(&["Cargo.toml"]), here("Cargo.toml"));
        assert_eq!(words(&["src"]), "src");
        assert_eq!(words(&["Noto", "Sans,", "Amiri"]), "Noto Sans, Amiri");
        assert_eq!(words(&["Noto", "Sans", "./A.ttf", "Amiri"]), format!("Noto Sans, {}, Amiri", here("A.ttf")));
        assert_eq!(words(&[]), "");
        // The shell reads them as they were meant.
        let (families, files) = (["Noto Sans", "Amiri"], [here("Inter[opsz,wght].ttf").into(), PathBuf::from(here("A.ttf"))]);
        let text = words(&["Noto Sans,", "Inter[opsz,wght].ttf", "A.ttf", "Amiri"]);
        assert_eq!(wanted(&text), (families.to_vec(), files.to_vec()));
    }

    /// A path never asks the network, not even when it is wrong.
    #[test]
    fn a_path_never_fetches_the_lists() {
        let dir = tempfile::tempdir().unwrap();
        let env = Env { store: mandara_services::font_library::Store::at(dir.path().join("fonts")), catalogs: dir.path().join("lists"), ..Env::current(Vec::new()) };
        for missing in ["Inter[opsz,wght].ttf", "fonts.zip"] {
            let missing = dir.path().join(missing);
            let error = install(&env, missing.to_str().unwrap(), &ShellConfig::default(), &Halt::default()).unwrap_err();
            assert!(error.starts_with(missing.file_name().unwrap().to_str().unwrap()), "{error}");
        }
        assert!(!env.catalogs.exists());
    }

    /// A few at a time, and none goes on once the plugin is off.
    #[test]
    fn commands_are_few_and_stop_with_the_plugin() {
        let _turn = turn();
        let dir = tempfile::tempdir().unwrap();
        let mut cx = gpui::TestAppContext::single();
        cx.executor().allow_parking();
        cx.update(|cx| {
            crate::init_state(mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap(), cx);
        });
        let begin = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                let wait = |halt: &Halt| {
                    let started = std::time::Instant::now();
                    while !halt.stopped() {
                        assert!(started.elapsed() < std::time::Duration::from_secs(20));
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    Err("stopped".into())
                };
                job(cx, wait, answer)
            })
        };
        let running: Vec<_> = (0..AT_ONCE).map(|_| begin(&mut cx).ok().unwrap()).collect();
        assert!(begin(&mut cx).is_err_and(|e| e.contains("Too many")));
        // Something else in the settings changes nothing.
        cx.update(|cx| update_config(cx, |c| c.general.clock_24h = !c.general.clock_24h));
        cx.run_until_parked();
        assert!(begin(&mut cx).is_err());
        cx.update(|cx| update_config(cx, |c| mandara_plugins::lifecycle::set_enabled(c, super::super::ID, "Typography", false, None).unwrap()));
        let started = std::time::Instant::now();
        for command in running {
            let Output::Pending(reply) = command else { panic!("an answer at once") };
            loop {
                cx.run_until_parked();
                match reply.try_recv() {
                    Ok(answer) => break assert_eq!(answer.unwrap_err(), "stopped"),
                    Err(_) => assert!(started.elapsed() < std::time::Duration::from_secs(20)),
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        assert_eq!(AT_WORK.load(Ordering::Acquire), 0);
        // Studio tells the shell of fonts finished just before.
        let mut registry = PluginRegistry::default();
        crate::plugins::register_builtin(&mut registry);
        let when_off: Vec<&str> = registry.commands.all().iter().filter(|c| c.owner == super::super::ID && c.works_when_off).map(|c| c.path).collect();
        assert_eq!(when_off, ["fonts reload"]);
    }

    /// With no place left, a source stays in the settings.
    #[test]
    fn a_source_is_removed_only_when_there_is_a_place_for_it() {
        let _turn = turn();
        let dir = tempfile::tempdir().unwrap();
        let cx = gpui::TestAppContext::single();
        cx.executor().allow_parking();
        let address = "https://fonts.example.com/index.json";
        cx.update(|cx| {
            crate::init_state(mandara_config::ConfigStore::open(dir.path().join("config.toml")).unwrap(), cx);
            update_config(cx, |c| c.font_library.sources = vec![address.into()]);
            let mut registry = PluginRegistry::default();
            register(&mut registry);
            let remove = registry.commands.all().iter().find(|c| c.path == "fonts sources remove").unwrap().handler.clone();
            let args = mandara_plugins::Args(vec![address.into()]);
            let places: Vec<_> = (0..AT_ONCE).map(|_| Place::take().unwrap()).collect();
            assert!(remove(&args, cx).is_err_and(|e| e.contains("Too many")));
            assert_eq!(config(cx).read(cx).get().font_library.sources, [address]);
            drop(places);
        });
    }

    #[test]
    fn a_batch_answers_with_what_worked_and_what_did_not() {
        let key = |f: &str| Arc::new(Key { source: "s".into(), family: f.into() });
        let mut cfg = ShellConfig::default();
        cfg.typography.ui_font = "Cairo".into();
        let removed = mandara_services::font_library::store::Removed { names: vec!["Cairo".into()], kept: Vec::new() };
        let out = outcome(vec![(key("Cairo"), Outcome::Removed(removed)), (key("B"), Outcome::Failed("no".into()))], &cfg).unwrap();
        assert_eq!(out["removed"][0]["was_used_for"][0], "Interface font");
        assert_eq!(out["failed"][0]["error"], "no");
        assert_eq!(outcome(vec![(key("B"), Outcome::Failed("no".into()))], &cfg).unwrap_err(), "B: no");
    }
}
