//! End to end, against a local mock of GitHub's REST API (pointed at with
//! `MANDARA_MARKETPLACE_API`): marketplace search → install of a real
//! example plugin's release archive → the plugin host discovers and runs
//! it → uninstall. Also covers pagination, the saved list, rate limits,
//! repositories without a release, pre-release-only repositories and
//! offline mode.
//!
//! One test function: it sets process-wide environment variables (XDG
//! folders, the API base) that every step shares.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use mandara_plugins::wasm::{self, Source, WasmPlugin};
use mandara_services::marketplace::{self, Before, Class, InstallError, SEARCH_PER_PAGE, Vetting};

const PLUGIN_REPO: &str = "mock-author/mandara-moon-phase";
const NO_RELEASE_REPO: &str = "mock-author/no-release-yet";
const PRERELEASE_REPO: &str = "mock-author/prerelease-only";
const PLUGIN_ID: &str = "moon-phase";
const TAG: &str = "v0.1.0";
const PRERELEASE_TAG: &str = "v0.2.0-beta.1";
/// Repositories a long list holds (more than one search page).
const MANY_TOTAL: usize = 150;
/// Seconds until the mock's rate limit resets.
const RATE_LIMIT_RESET_SECS: u64 = 42;
const ASSET_PATH: &str = "/download/moon-phase.mandara.tar.gz";

type Log = Arc<Mutex<Vec<String>>>;

/// Every network request in this fixture stays on its local GitHub mock.
struct FixturePolicy;

impl marketplace::moderation::PolicySource for FixturePolicy {
    fn policy(&self, _: bool) -> Result<marketplace::moderation::policy::Policy, String> {
        Ok(marketplace::moderation::policy::Policy::default())
    }
}

fn example_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/examples/moon-phase")
}

fn example_wasm() -> PathBuf {
    example_dir().join("target/wasm32-wasip2/release/moon_phase.wasm")
}

/// The release asset, packed the way PLUGINS.md tells authors to
/// (`tar -czf <id>.mandara.tar.gz -C dist <id>`).
fn release_archive() -> Vec<u8> {
    let dir = example_dir();
    let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    b.append_path_with_name(dir.join("plugin.toml"), format!("{PLUGIN_ID}/plugin.toml")).unwrap();
    b.append_path_with_name(example_wasm(), format!("{PLUGIN_ID}/plugin.wasm")).unwrap();
    b.append_path_with_name(dir.join("icon.png"), format!("{PLUGIN_ID}/icon.png")).unwrap();
    b.append_dir_all(format!("{PLUGIN_ID}/locales"), dir.join("locales")).unwrap();
    b.into_inner().unwrap().finish().unwrap()
}

fn repo_json(full_name: &str, archived: bool, fork: bool) -> serde_json::Value {
    let (owner, name) = full_name.split_once('/').unwrap();
    serde_json::json!({
        "full_name": full_name, "name": name, "description": format!("{name} for Mandara"),
        "html_url": format!("https://github.com/{full_name}"), "stargazers_count": 3,
        "topics": [marketplace::TOPIC], "owner": { "login": owner, "avatar_url": "" },
        "updated_at": "2026-10-01T00:00:00Z", "archived": archived, "fork": fork,
    })
}

fn release_json(base: &str, tag: &str, size: usize, prerelease: bool) -> serde_json::Value {
    serde_json::json!({
        "tag_name": tag, "draft": false, "prerelease": prerelease,
        "assets": [
            { "name": "checksums.txt", "browser_download_url": format!("{base}/download/checksums.txt"), "size": 10 },
            { "name": format!("{PLUGIN_ID}{}", marketplace::ASSET_SUFFIX), "browser_download_url": format!("{base}{ASSET_PATH}"), "size": size },
        ],
    })
}

fn query_param<'a>(target: &'a str, key: &str) -> Option<&'a str> {
    target.split_once('?')?.1.split('&').find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
}

/// What the server's list is like: as it is, refused, long, or refused
/// except to searches with words.
static MODE: AtomicU8 = AtomicU8::new(0);
const RATE_LIMITED: u8 = 1;
const MANY: u8 = 2;
const WORDS_ONLY: u8 = 3;

/// Answers one request: (status line, extra headers, body).
fn route(target: &str, base: &str, archive: &[u8]) -> (&'static str, Vec<String>, Vec<u8>) {
    let json = |v: serde_json::Value| ("200 OK", vec!["Content-Type: application/json".to_string()], v.to_string().into_bytes());
    let path = target.split('?').next().unwrap_or_default();
    if path == "/search/repositories" {
        let q = query_param(target, "q").unwrap_or_default();
        assert!(q.contains(&format!("topic:{}", marketplace::TOPIC)), "search without the topic: {q}");
        let page: usize = query_param(target, "page").and_then(|p| p.parse().ok()).unwrap_or(1);
        let mode = MODE.load(Ordering::Relaxed);
        if mode == RATE_LIMITED || mode == WORDS_ONLY && q.starts_with("topic:") {
            let reset = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + RATE_LIMIT_RESET_SECS;
            return ("403 Forbidden", vec!["X-RateLimit-Remaining: 0".into(), format!("X-RateLimit-Reset: {reset}")], br#"{"message":"API rate limit exceeded"}"#.to_vec());
        }
        if mode == MANY {
            let per_page = SEARCH_PER_PAGE as usize;
            let items: Vec<_> = ((page - 1) * per_page..(page * per_page).min(MANY_TOTAL)).map(|i| repo_json(&format!("mass/plugin-{i}"), false, false)).collect();
            return json(serde_json::json!({ "total_count": MANY_TOTAL, "incomplete_results": false, "items": items }));
        }
        let items = vec![repo_json(PLUGIN_REPO, false, false), repo_json(NO_RELEASE_REPO, true, true), repo_json(PRERELEASE_REPO, false, false)];
        return json(serde_json::json!({ "total_count": items.len(), "incomplete_results": false, "items": items }));
    }
    let not_found = ("404 Not Found", vec!["Content-Type: application/json".to_string()], br#"{"message":"Not Found"}"#.to_vec());
    match path {
        p if p == format!("/repos/{PLUGIN_REPO}") => json(repo_json(PLUGIN_REPO, false, false)),
        p if p == format!("/repos/{NO_RELEASE_REPO}") => json(repo_json(NO_RELEASE_REPO, true, true)),
        p if p == format!("/repos/{PRERELEASE_REPO}") => json(repo_json(PRERELEASE_REPO, false, false)),
        p if p == format!("/repos/{PLUGIN_REPO}/releases/latest") => json(release_json(base, TAG, archive.len(), false)),
        p if p == format!("/repos/{NO_RELEASE_REPO}/releases") => json(serde_json::json!([])),
        p if p == format!("/repos/{PRERELEASE_REPO}/releases") => {
            let mut draft = release_json(base, "v9.9.9", archive.len(), false);
            draft["draft"] = true.into();
            json(serde_json::json!([draft, release_json(base, PRERELEASE_TAG, archive.len(), true)]))
        }
        ASSET_PATH => ("200 OK", vec!["Content-Type: application/gzip".into()], archive.to_vec()),
        _ => not_found,
    }
}

fn serve(stream: TcpStream, base: &str, archive: &[u8], log: &Log) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() {
        return;
    }
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).map_or(true, |n| n == 0) || line == "\r\n" {
            break;
        }
    }
    let target = request_line.split_whitespace().nth(1).unwrap_or("/").to_string();
    log.lock().unwrap().push(target.clone());
    let (status, headers, body) = route(&target, base, archive);
    let mut out = stream;
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for h in headers {
        head.push_str(&h);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let _ = out.write_all(head.as_bytes()).and_then(|_| out.write_all(&body)).and_then(|_| out.flush());
    // Drain anything left so the client sees a clean close.
    let _ = reader.read(&mut [0u8; 1]);
}

/// Starts the mock on 127.0.0.1 and returns its base URL and request log.
fn start_mock(archive: Vec<u8>) -> (String, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log: Log = Arc::default();
    let (b, l) = (base.clone(), log.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve(stream, &b, &archive, &l);
        }
    });
    (base, log)
}

fn requests(log: &Log) -> usize {
    log.lock().unwrap().len()
}

fn palette() -> wasm::mandara::plugin::types::Palette {
    wasm::mandara::plugin::types::Palette {
        dark: true,
        primary: "#80cbc4".into(),
        on_primary: "#00201d".into(),
        surface: "#101418".into(),
        on_surface: "#e0e3e8".into(),
        on_surface_variant: "#c0c7cd".into(),
        container: "#1c2024".into(),
        error: "#ffb4ab".into(),
        success: "#7dd3a0".into(),
        warning: "#f5c26b".into(),
    }
}

#[test]
fn marketplace_search_install_load_uninstall() {
    if !example_wasm().is_file() {
        eprintln!("skipped: {} not built (cargo build --release --target wasm32-wasip2 in plugins/examples/moon-phase)", example_wasm().display());
        return;
    }
    let root = std::env::temp_dir().join(format!("mandara-marketplace-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (base, log) = start_mock(release_archive());
    // SAFETY: set before any other thread of this test binary reads them
    // (the mock server never reads the environment).
    unsafe {
        std::env::set_var("XDG_DATA_HOME", root.join("data"));
        std::env::set_var("XDG_CACHE_HOME", root.join("cache"));
        std::env::set_var("XDG_CONFIG_HOME", root.join("config"));
        std::env::set_var("XDG_DATA_DIRS", root.join("system"));
        std::env::set_var("LC_ALL", "C");
        std::env::set_var(marketplace::API_ENV, &base);
    }
    assert_eq!(marketplace::api_base(), base);
    mandara_services::offline::set(false);

    // With an unrestricted policy, forks, archived repositories and a
    // repository without a release are all listed.
    let found = marketplace::search_with_policy("", &FixturePolicy).unwrap();
    let names: Vec<&str> = found.items.iter().map(|l| l.full_name.as_str()).collect();
    assert_eq!(names, [PLUGIN_REPO, NO_RELEASE_REPO, PRERELEASE_REPO]);
    assert!(found.items[1].archived && found.items[1].fork && !found.truncated());
    assert!(log.lock().unwrap()[0].contains("fork:true"));

    // Reopening the store and searching in it ask GitHub nothing more: one
    // request brought every plugin, whatever their number.
    let before = requests(&log);
    assert_eq!(before, 1, "one request for the whole list");
    assert_eq!(marketplace::search_with_policy("", &FixturePolicy).unwrap(), found);
    let one = marketplace::search_with_policy(PLUGIN_REPO.rsplit('/').next().unwrap(), &FixturePolicy).unwrap();
    assert!(one.items.iter().any(|l| l.full_name == PLUGIN_REPO));
    assert_eq!(marketplace::search_with_policy("no-such-plugin", &FixturePolicy).unwrap().items, []);
    assert_eq!(requests(&log), before);

    // The whole list is kept for the next start; "Check now" forgets it.
    let saved = root.join("cache/mandara/marketplace-list.json");
    assert!(saved.is_file());
    marketplace::clear_cache();
    assert!(!saved.exists());
    assert_eq!(marketplace::search_with_policy("", &FixturePolicy).unwrap(), found);
    assert_eq!(requests(&log) - before, 1);

    // GitHub refuses: the last list still shows, however old it is; without
    // one, a clear message with the wait, not a raw HTTP error.
    let list = std::fs::read_to_string(&saved).unwrap();
    let mut old: serde_json::Value = serde_json::from_str(&list).unwrap();
    old["saved_at"] = 1.into();
    MODE.store(RATE_LIMITED, Ordering::Relaxed);
    marketplace::clear_cache();
    std::fs::write(&saved, old.to_string()).unwrap();
    assert_eq!(marketplace::search_with_policy("", &FixturePolicy).unwrap(), found);
    marketplace::clear_cache();
    let err = marketplace::search_with_policy("", &FixturePolicy).unwrap_err();
    assert!(err.contains("anonymous requests") && err.contains("Try again in"), "{err}");

    // More than a hundred: another request for each further hundred, and
    // searching them still asks nothing.
    MODE.store(MANY, Ordering::Relaxed);
    let before = requests(&log);
    let many = marketplace::search_with_policy("", &FixturePolicy).unwrap();
    assert_eq!((many.items.len(), many.total), (MANY_TOTAL, MANY_TOTAL as u64));
    assert_eq!(marketplace::search_with_policy("mass 149", &FixturePolicy).unwrap().items.len(), 1);
    assert_eq!(requests(&log) - before, 2, "two pages of the list");
    // Cancelled on the way, it finds nothing, even what is known already.
    let mut asked = 0;
    let cancelled = marketplace::search_with_policy_while("mass 149", &FixturePolicy, || {
        asked += 1;
        asked == 1
    });
    assert_eq!(cancelled, Err("Search cancelled.".to_string()));

    // The same while the whole list is on its way, with an answer to just
    // these words kept from a moment ago.
    MODE.store(WORDS_ONLY, Ordering::Relaxed);
    marketplace::clear_cache();
    let few = marketplace::search_with_policy("moon", &FixturePolicy).unwrap();
    let before = requests(&log);
    assert_eq!(marketplace::search_with_policy("moon", &FixturePolicy), Ok(few));
    assert_eq!(requests(&log) - before, 1, "only the whole list is asked for again");
    let mut asked = 0;
    let cancelled = marketplace::search_with_policy_while("moon", &FixturePolicy, || {
        asked += 1;
        asked <= 2
    });
    assert_eq!((cancelled, requests(&log) - before), (Err("Search cancelled.".to_string()), 2));
    MODE.store(0, Ordering::Relaxed);
    marketplace::clear_cache();

    // The compliance check, as Studio runs it (no built-ins reserved here).
    let check = |dir: &Path, repo: &str| mandara_plugins::vet::vet(dir, &[], Some(repo));
    let (strict, forced) = (Vetting { check: &check, force: false }, Vetting { check: &check, force: true });
    // What Studio is asked to take back, and whether it manages to.
    let (asked, saves) = (Mutex::new(Vec::new()), std::sync::atomic::AtomicBool::new(true));
    let take_back = |id: &str, before: Before| {
        assert_eq!(id, PLUGIN_ID);
        asked.lock().unwrap().push(before);
        if saves.load(std::sync::atomic::Ordering::Relaxed) { Ok(()) } else { Err("not saved".to_string()) }
    };
    let asked = || std::mem::take(&mut *asked.lock().unwrap());

    // A listed repository without a release: a clear state, no crash.
    assert_eq!(marketplace::install_with_policy(NO_RELEASE_REPO, &strict, &take_back, &|_| {}, &FixturePolicy), Err(InstallError::NoRelease));

    // The example republished as it is fails the compliance check: it isn't
    // installed, and that release is flagged.
    let dir = marketplace::install_dir().join(PLUGIN_ID);
    match marketplace::install_with_policy(PLUGIN_REPO, &strict, &take_back, &|_| {}, &FixturePolicy) {
        Err(InstallError::Rejected { tag, class: Class::Placeholder, .. }) => assert_eq!(tag, TAG),
        other => panic!("the unchanged example was not rejected: {other:?}"),
    }
    assert!(!dir.exists() && marketplace::installed(PLUGIN_REPO).is_none());
    assert_eq!(marketplace::flag_for(PLUGIN_REPO, TAG).map(|f| f.class), Some(Class::Placeholder));

    // Install anyway: it installs and the warning stays on that version.
    let steps = Mutex::new(Vec::new());
    let (id, tag) = marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|s| steps.lock().unwrap().push(s.to_string()), &FixturePolicy).unwrap();
    assert_eq!((id.as_str(), tag.as_str()), (PLUGIN_ID, TAG));
    assert_eq!(steps.lock().unwrap().len(), 4);
    assert!(marketplace::flag_for(PLUGIN_REPO, TAG).is_some());
    assert_eq!(dir, root.join("data/mandara/plugins").join(PLUGIN_ID));
    assert!(dir.join("plugin.wasm").is_file() && dir.join("icon.png").is_file() && dir.join("locales").is_dir());
    assert_eq!(marketplace::installed(PLUGIN_REPO).map(|(_, t)| t), Some(TAG.to_string()));
    assert!(log.lock().unwrap().iter().any(|r| r == ASSET_PATH));

    // The plugin host finds it in the installed folder and runs it.
    let discovered = wasm::discover();
    let plugin = discovered.iter().find(|d| d.id == PLUGIN_ID).expect("installed plugin discovered");
    assert_eq!((plugin.source, plugin.dir.as_path()), (Source::Installed, dir.as_path()));
    let (pid, pdir, entry) = (plugin.id.clone(), plugin.dir.clone(), plugin.entry.clone());
    let settings = plugin.settings.iter().map(|s| (s.key.clone(), s.default_json())).collect();
    let ran = std::thread::spawn(move || {
        let mut p = WasmPlugin::load(&pid, &pdir, &entry, settings, mandara_plugins::extension::Access::default()).map_err(|e| format!("{e:#}"))?;
        let theme = palette();
        let mut shown = |surface| matches!(p.render(&theme, &mandara_plugins::wasm::RenderContext { surface, outlet: String::new(), instance: String::new(), width: 0.0, height: 0.0, numerals: String::new(), calendar: String::new(), language: String::new() }), Ok(Some(_)));
        let surfaces = (shown(mandara_plugins::wasm::SurfaceKind::Bar), shown(mandara_plugins::wasm::SurfaceKind::Panel));
        Ok::<_, String>((surfaces, p.disabled.clone()))
    })
    .join()
    .unwrap();
    assert_eq!(ran, Ok(((true, true), None)), "the installed plugin's bar and panel render");

    assert_eq!(asked(), [Before::Unknown]);

    // What it stored stays when it is uninstalled.
    let data = root.join("data/mandara");
    let storage = data.join("plugin-storage").join(format!("{PLUGIN_ID}.json"));
    std::fs::create_dir_all(storage.parent().unwrap()).unwrap();
    std::fs::write(&storage, "first").unwrap();

    // Uninstall: gone from disk and from discovery.
    assert_eq!(marketplace::uninstall(PLUGIN_REPO).as_deref(), Ok(PLUGIN_ID));
    assert!(!dir.exists() && marketplace::installed(PLUGIN_REPO).is_none());
    assert!(!wasm::discover().iter().any(|d| d.id == PLUGIN_ID));

    // Another repository's plugin with that id isn't installed until what the
    // first one was given is taken back for good, however often it is tried.
    saves.store(false, std::sync::atomic::Ordering::Relaxed);
    for _ in 0..2 {
        assert_eq!(marketplace::install_with_policy(PRERELEASE_REPO, &forced, &take_back, &|_| {}, &FixturePolicy), Err(InstallError::Failed("not saved".into())));
        assert!(!dir.exists());
        // Left for the next try, which takes back again.
        let handover = std::fs::read_to_string(marketplace::install_dir().join(format!(".{PLUGIN_ID}.handover")));
        assert_eq!(handover.ok(), Some(format!("{PRERELEASE_REPO}\nother\n")));
    }
    assert_eq!(asked(), [Before::Other, Before::Other]);
    saves.store(true, std::sync::atomic::Ordering::Relaxed);

    // A repository whose only plugin release is a pre-release (and whose
    // newest release is a draft) still installs.
    assert_eq!(marketplace::install_with_policy(PRERELEASE_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).map(|(_, t)| t), Ok(PRERELEASE_TAG.to_string()));
    assert_eq!(asked(), [Before::Other]);
    assert!(!storage.exists(), "another publisher never reads the first one's data");
    assert!(!marketplace::install_dir().join(format!(".{PLUGIN_ID}.handover")).exists());
    let kept = |n: u32| std::fs::read_to_string(data.join(format!("plugin-kept/{PLUGIN_ID}/{n}/storage.json"))).ok();
    assert_eq!(kept(1).as_deref(), Some("first"));

    // While it is installed, no other repository can take its id over.
    match marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy) {
        Err(InstallError::Failed(e)) => assert!(e.contains(PRERELEASE_REPO) && e.contains("Uninstall"), "{e}"),
        other => panic!("another repository replaced an installed plugin: {other:?}"),
    }
    // Its own can, installed or not, and keeps everything.
    std::fs::write(&storage, "second").unwrap();
    for _ in 0..2 {
        marketplace::install_with_policy(PRERELEASE_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
        assert!(storage.exists());
        assert_eq!(marketplace::uninstall(PRERELEASE_REPO).as_deref(), Ok(PLUGIN_ID));
    }
    assert_eq!(asked(), []);
    // Going back to the first loses nothing.
    marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
    assert_eq!((asked(), kept(1).as_deref(), kept(2).as_deref()), (vec![Before::Other], Some("first"), Some("second")));

    // A copy without a source isn't replaced, nor is anything else in the
    // folder. Once it is removed, it was somebody else's, whatever the record
    // said before.
    std::fs::remove_file(dir.join(".source")).unwrap();
    for manifest in [None, Some("id = \"other\""), Some("broken")] {
        if let Some(manifest) = manifest {
            std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        }
        match marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy) {
            Err(InstallError::Failed(e)) => assert!(e.contains(dir.to_str().unwrap()), "{e}"),
            other => panic!("a plugin copied by hand was replaced: {other:?}"),
        }
    }
    assert_eq!(asked(), []);
    assert_eq!(marketplace::uninstall_unknown(&dir).as_deref(), Ok(PLUGIN_ID));
    marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
    assert_eq!(asked(), [Before::Other]);
    assert_eq!(marketplace::uninstall(PLUGIN_REPO).as_deref(), Ok(PLUGIN_ID));
    // A distribution's copy is somebody else's too.
    let system = root.join("system/mandara/plugins/packaged");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::write(system.join("plugin.toml"), format!("id = \"{PLUGIN_ID}\"\nname = \"Packaged\"\n")).unwrap();
    marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
    assert_eq!(asked(), [Before::Other]);
    // Its own copy, installed, shadows the distribution's: a reinstall from
    // the same repository keeps everything.
    marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
    assert_eq!(asked(), []);
    std::fs::remove_dir_all(&system).unwrap();
    assert_eq!(marketplace::uninstall(PLUGIN_REPO).as_deref(), Ok(PLUGIN_ID));
    // A handover stopped once the record already named the new repository,
    // but before its plugin was in place, is done again on the next try.
    // Whose the id was then is what is taken back, and the version the
    // earlier one kept for rollback is kept aside, not dropped.
    let handover = marketplace::install_dir().join(format!(".{PLUGIN_ID}.handover"));
    let rollback = data.join(format!("plugin-rollback/{PLUGIN_ID}"));
    for (from, expected) in [("other", Before::Other), ("unknown", Before::Unknown)] {
        std::fs::create_dir_all(&rollback).unwrap();
        std::fs::write(rollback.join("plugin.toml"), from).unwrap();
        std::fs::write(&handover, format!("{PLUGIN_REPO}\n{from}\n")).unwrap();
        // Read-only: the retry keeps it as it is, never rewrites it, so being
        // stopped meanwhile can't lose it.
        std::fs::set_permissions(&handover, std::os::unix::fs::PermissionsExt::from_mode(0o444)).unwrap();
        marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
        assert_eq!(asked(), [expected]);
        assert!(!handover.exists(), "done once the plugin is in place");
        assert!(!rollback.exists());
        let kept = std::fs::read_dir(data.join(format!("plugin-kept/{PLUGIN_ID}"))).unwrap().flatten();
        let mut previous = kept.filter_map(|dir| std::fs::read_to_string(dir.path().join("previous-version/plugin.toml")).ok());
        assert!(previous.any(|text| text == from), "{from}: the previous version is kept");
        assert_eq!(marketplace::uninstall(PLUGIN_REPO).as_deref(), Ok(PLUGIN_ID));
    }
    // One to another repository, never finished, says nothing about this
    // one, which the record names: what it had stays, and its install ends
    // the other's handover.
    std::fs::write(&handover, format!("{PRERELEASE_REPO}\nother\n")).unwrap();
    marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
    assert_eq!(asked(), []);
    assert!(!handover.exists());
    assert_eq!(marketplace::uninstall(PLUGIN_REPO).as_deref(), Ok(PLUGIN_ID));
    let record = marketplace::install_dir().join(".publishers.toml");
    std::fs::write(&record, format!("schema = 2\n{}", std::fs::read_to_string(&record).unwrap())).unwrap();
    // One entry Mandara doesn't know changes nothing. A record it can't read
    // gives nothing to anyone, and is left as it is: nothing is installed, as
    // it couldn't be recorded, and nothing is taken back for nothing.
    marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
    assert_eq!(asked(), []);
    assert_eq!(marketplace::uninstall(PLUGIN_REPO).as_deref(), Ok(PLUGIN_ID));
    let readable = std::fs::read_to_string(&record).unwrap();
    std::fs::write(&record, "not = = toml").unwrap();
    match marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy) {
        Err(InstallError::Failed(e)) => assert!(e.contains(".publishers.toml"), "{e}"),
        other => panic!("installed without its record: {other:?}"),
    }
    assert_eq!(asked(), []);
    assert!(!dir.exists());
    assert_eq!(std::fs::read_to_string(&record).unwrap(), "not = = toml");
    std::fs::write(&record, readable).unwrap();
    // Nor is anything uninstalled without the record: the next plugin with
    // its id could inherit what this one was given.
    marketplace::install_with_policy(PLUGIN_REPO, &forced, &take_back, &|_| {}, &FixturePolicy).unwrap();
    std::fs::remove_file(&record).unwrap();
    std::fs::create_dir(&record).unwrap();
    assert!(marketplace::uninstall(PLUGIN_REPO).is_err());
    assert!(dir.exists());
    std::fs::remove_dir(&record).unwrap();
    assert_eq!(marketplace::uninstall(PLUGIN_REPO).as_deref(), Ok(PLUGIN_ID));

    // Offline mode: nothing reaches the network, cached or not.
    mandara_services::offline::set(true);
    let before = requests(&log);
    assert_eq!(marketplace::search_with_policy("", &FixturePolicy), Err(mandara_services::offline::blocked()));
    assert_eq!(marketplace::install_with_policy(PLUGIN_REPO, &strict, &take_back, &|_| {}, &FixturePolicy), Err(InstallError::Failed(mandara_services::offline::blocked())));
    assert_eq!(requests(&log), before, "offline mode sent a request");
    mandara_services::offline::set(false);

    assert!(log.lock().unwrap().iter().all(|r| r.starts_with('/')), "every request went to the mock");
    std::fs::remove_dir_all(&root).unwrap();
}
