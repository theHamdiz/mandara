//! Every plugin file carries the rules for whoever changes it next.
//!
//! The text lives in `tests/plugin_rules.txt`. A file that registers a plugin
//! has all of it after its module docs; the other files under `src/plugins/`
//! have one line that points to it. `MANDARA_PLUGIN_RULES_WRITE=1` adds what is
//! missing (new plugins) and replaces an older text.

use std::path::{Path, PathBuf};

/// The whole text, for a file that registers a plugin.
const RULES: &str = include_str!("plugin_rules.txt");
/// How the text starts, whatever its version.
const RULES_START: &str = "// Rules for AI agents,";
/// The line for a plugin's other files and the helpers plugins share.
const POINTER: &str = "// AI agents: follow the rules for plugin code in docs/performance.md.\n";
const POINTER_START: &str = "// AI agents: ";
/// What registers a plugin.
const REGISTERS: &str = "PluginManifest::builtin(";

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a source folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// The text `source` should carry.
fn wanted(source: &str) -> &'static str {
    if source.contains(REGISTERS) { RULES } else { POINTER }
}

/// Where the module docs end: the text goes there.
fn docs_end(source: &str) -> usize {
    source.split_inclusive('\n').take_while(|line| line.starts_with("//!")).map(str::len).sum()
}

/// `source` with the rules it should carry, and no older ones.
fn with_rules(source: &str) -> String {
    let (docs, rest) = source.split_at(docs_end(source));
    let mut rest = rest.trim_start_matches('\n');
    if rest.starts_with(RULES_START) || rest.starts_with(POINTER_START) {
        let old: usize = rest.split_inclusive('\n').take_while(|line| line.starts_with("//")).map(str::len).sum();
        rest = rest[old..].trim_start_matches('\n');
    }
    let gap = if docs.is_empty() { "" } else { "\n" };
    format!("{docs}{gap}{}\n{rest}", wanted(source))
}

#[test]
fn every_plugin_file_carries_the_rules() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugins");
    let mut all = Vec::new();
    files(&root, &mut all);
    let write = std::env::var_os("MANDARA_PLUGIN_RULES_WRITE").is_some();
    let mut missing = Vec::new();
    for path in all {
        let source = std::fs::read_to_string(&path).expect("a source file");
        let (docs, rest) = source.split_at(docs_end(&source));
        let gap = if docs.is_empty() { "" } else { "\n" };
        if rest.strip_prefix(gap).is_some_and(|rest| rest.starts_with(wanted(&source))) {
            continue;
        }
        if write {
            std::fs::write(&path, with_rules(&source)).expect("the source file is written");
        } else {
            missing.push(path.strip_prefix(&root).expect("under the root").display().to_string());
        }
    }
    assert!(missing.is_empty(), "these plugin files lack the current rules; run this test with MANDARA_PLUGIN_RULES_WRITE=1: {missing:#?}");
}

/// The few places that draw every surface again, and how often each does:
/// what they change shows on several surfaces, once per press or per write.
const REFRESHES: [(&str, usize); 3] = [
    // The brightness of a monitor: the dimming, the sliders, the on-screen display.
    ("displays.rs", 3),
    // A third-party plugin came, went or was replaced: any surface may show it.
    ("external.rs", 1),
    // Keep awake and night light: bar items, panels and the desktop show them.
    ("quick_settings.rs", 2),
];

/// A plugin tells its own views; the whole shell is not drawn for it.
#[test]
fn no_plugin_draws_the_whole_shell_again() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/plugins");
    let mut all = Vec::new();
    files(&root, &mut all);
    let mut found: Vec<(String, usize)> = all
        .iter()
        .filter_map(|path| {
            let source = std::fs::read_to_string(path).expect("a source file");
            let code = source.lines().filter(|line| !line.trim_start().starts_with("//"));
            let n = code.map(|line| line.matches("refresh_windows(").count() + line.matches("window.refresh(").count()).sum();
            (n > 0).then(|| (path.strip_prefix(&root).expect("under the root").display().to_string(), n))
        })
        .collect();
    found.sort();
    let allowed: Vec<(String, usize)> = REFRESHES.iter().map(|(file, n)| ((*file).to_string(), *n)).collect();
    assert_eq!(found, allowed, "notify the plugin's own views instead (rule 2 in tests/plugin_rules.txt)");
}

#[test]
fn the_rules_go_after_the_module_docs_and_replace_older_ones() {
    let plugin = format!("//! Docs.\n\nuse a;\nfn f() {{ {REGISTERS}) }}\n");
    let once = with_rules(&plugin);
    assert_eq!(once, format!("//! Docs.\n\n{RULES}\nuse a;\nfn f() {{ {REGISTERS}) }}\n"));
    assert_eq!(with_rules(&once), once);
    let older = plugin.replace("use a;", "// Rules for AI agents, an older text.\n// 1. More.\n\nuse a;");
    assert_eq!(with_rules(&older), once);
    assert_eq!(with_rules("use a;\n"), format!("{POINTER}\nuse a;\n"));
}
