//! The on-device AI agent's inference runtime ships only in its companion
//! (`mandara-agent`): the shell itself must never link it again. A
//! dependency that pulls candle, llguidance or the tokenizers back into
//! `mandara-app`'s normal graph fails here (`cargo test --workspace`, in CI).
//!
//! The graph is walked from the lockfile, as in `x11_guard_tests`: every
//! platform and feature at once. A workspace crate's own lockfile entry also
//! lists its dev-dependencies, so its edges come from its `Cargo.toml`
//! (`[dependencies]`, `[build-dependencies]` and every
//! `[target.….dependencies]`) instead.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Crates only the companion may link. (`tract-onnx` stays out of this list:
/// the shell's depth-mask model runs on it too.)
const COMPANION_ONLY: &[&str] = &["candle-core", "candle-nn", "candle-transformers", "llguidance", "tokenizers", "toktrie", "toktrie_hf_tokenizers"];

/// Lockfile packages by name, and each one's dependency names.
fn lock_edges(lock: &str) -> BTreeMap<String, (bool, BTreeSet<String>)> {
    let lock: toml::Table = lock.parse().expect("Cargo.lock");
    let mut out: BTreeMap<String, (bool, BTreeSet<String>)> = BTreeMap::new();
    for p in lock["package"].as_array().expect("packages") {
        let name = p["name"].as_str().unwrap().to_string();
        let local = p.get("source").is_none();
        let deps = p.get("dependencies").and_then(toml::Value::as_array).into_iter().flatten().filter_map(|d| d.as_str()?.split(' ').next().map(str::to_string));
        let entry = out.entry(name).or_default();
        entry.0 |= local;
        entry.1.extend(deps);
    }
    out
}

/// A workspace crate's linked dependencies, by package name.
fn manifest_deps(manifest: &toml::Table) -> BTreeSet<String> {
    let mut tables: Vec<&toml::Table> = ["dependencies", "build-dependencies"].iter().filter_map(|k| manifest.get(*k)?.as_table()).collect();
    for target in manifest.get("target").and_then(toml::Value::as_table).into_iter().flat_map(|t| t.values()) {
        tables.extend(["dependencies", "build-dependencies"].iter().filter_map(|k| target.get(*k)?.as_table()));
    }
    tables.into_iter().flat_map(|t| t.iter()).map(|(key, spec)| spec.get("package").and_then(toml::Value::as_str).unwrap_or(key).to_string()).collect()
}

/// Every package `start` links, per the lockfile and the workspace manifests.
fn graph(root: &Path, start: &str) -> BTreeSet<String> {
    let lock = lock_edges(&std::fs::read_to_string(root.join("Cargo.lock")).unwrap());
    let members: BTreeMap<String, toml::Table> = std::fs::read_dir(root.join("crates"))
        .unwrap()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("Cargo.toml")).ok())
        .map(|text| text.parse::<toml::Table>().unwrap())
        .map(|m| (m["package"]["name"].as_str().unwrap().to_string(), m))
        .collect();
    let mut seen = BTreeSet::new();
    let mut todo = vec![start.to_string()];
    while let Some(name) = todo.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let next = match (members.get(&name), lock.get(&name)) {
            (Some(manifest), _) => manifest_deps(manifest),
            (None, Some((_, deps))) => deps.clone(),
            (None, None) => BTreeSet::new(),
        };
        todo.extend(next.into_iter().filter(|d| !seen.contains(d)));
    }
    seen
}

#[test]
fn the_shell_never_links_the_agent_runtime() {
    let root = crate::root();
    let shell = graph(&root, "mandara-app");
    let found: Vec<&str> = COMPANION_ONLY.iter().copied().filter(|c| shell.contains(*c)).collect();
    assert!(
        found.is_empty(),
        "mandara-app links {found:?}: the inference runtime belongs to the mandara-agent companion only. Find what pulls it in with `cargo tree -p mandara-app -e normal -i <crate>`."
    );
    // A walk that found nothing would pass on any graph: the companion's own
    // graph must hold the runtime, and the shell's must be real.
    let agent = graph(&root, "mandara-agent");
    for c in ["candle-core", "llguidance", "tokenizers", "toktrie"] {
        assert!(agent.contains(c), "mandara-agent should link {c}");
    }
    for c in ["gpui", "mandara-services", "mandara-studio", "zbus"] {
        assert!(shell.contains(c), "mandara-app should link {c}");
    }
    assert!(!shell.contains("mandara-agent"), "the shell must not depend on its companion");
}

/// The wallpaper generator's renderer and Boot look's engine live only in
/// their companions: the shell links the shared model and protocol crates,
/// never the engines themselves.
#[test]
fn the_shell_never_links_the_wallgen_or_boot_look_engines() {
    let root = crate::root();
    let shell = graph(&root, "mandara-app");
    for engine in ["mandara-wallgen", "mandara-boot-look"] {
        assert!(!shell.contains(engine), "mandara-app links {engine}: it belongs to its companion only. Find what pulls it in with `cargo tree -p mandara-app -e normal -i {engine}`.");
    }
    assert!(shell.contains("mandara-wallgen-model"), "the shell keeps the wallpaper generator's recipes and protocol");
    let wallgen = graph(&root, "mandara-wallgen");
    for c in ["mandara-wallgen-model", "mandara-av1", "mandara-webp"] {
        assert!(wallgen.contains(c), "mandara-wallgen should link {c}");
    }
    let boot = graph(&root, "mandara-boot-look");
    for c in ["resvg", "tiny-skia", "mandara-services"] {
        assert!(boot.contains(c), "mandara-boot-look should link {c}");
    }
}
