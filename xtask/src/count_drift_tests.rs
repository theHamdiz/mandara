//! The public pages state how many plugins Mandara ships and how many
//! compositors it supports. Those numbers drift whenever a plugin lands on
//! one branch and the docs on another, so they are checked here against the
//! sources of truth: the plugin artwork catalog plus built-ins that use app
//! icons, and the eleven compositor drivers.
//!
//! The website (`index.html`) has its own check in `pages_tests`.

use std::collections::BTreeSet;
use std::path::PathBuf;

/// MangoWM, Niri, Hyprland, Umbriel, Sway, River Classic, KWin, Aqueous, labwc, COSMIC and DriftWM.
const COMPOSITORS: usize = 11;

/// Taskbar draws the pinned and running applications' icons. It has no
/// standalone artwork entry in the embedded plugin-art catalog.
const APP_ICON_PLUGINS: &[&str] = &["taskbar"];

/// Built-ins whose logo and cover are still to be made: registered and
/// counted, shown with Studio's placeholder tile until their artwork joins
/// the catalog (then they leave this list).
const ART_PENDING: &[&str] = &["equalizer"];

/// Phrases that end in a plugin count: the number comes right before them.
const PLUGIN_COUNT_BEFORE: &[&str] = &[
    " built-in plugins",
    " first-party plugins",
    " plugins built in",
    " built-ins",
    "-plugin set",
    " plugins plus WebAssembly",
];

/// Phrases that a plugin count comes right after.
const PLUGIN_COUNT_AFTER: &[&str] = &["| **Plugins** | ", "badge/plugins-"];

/// Number words a compositor count may be written in.
const NUMBER_WORDS: &[(&str, usize)] = &[
    ("two", 2),
    ("three", 3),
    ("four", 4),
    ("five", 5),
    ("six", 6),
    ("seven", 7),
    ("eight", 8),
    ("nine", 9),
    ("ten", 10),
    ("eleven", 11),
    ("twelve", 12),
    ("eighteen", 18),
    ("nineteen", 19),
    ("twenty", 20),
    ("twenty-one", 21),
    ("twenty-two", 22),
];

/// The public text that states the counts: the README, the LLM summaries,
/// the guides, the artwork notes and the citation.
fn public_pages() -> Vec<PathBuf> {
    let root = crate::root();
    let mut pages: Vec<PathBuf> = [
        "README.md",
        "AGENTS.md",
        "llms.txt",
        "llms-full.txt",
        "assets/README.md",
        "CITATION.cff",
    ]
    .iter()
    .map(|p| root.join(p))
    .filter(|p| p.is_file())
    .collect();
    let mut docs: Vec<PathBuf> = std::fs::read_dir(root.join("docs"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    docs.sort();
    pages.extend(docs);
    pages
}

/// The plugin ids in the catalog that are built in (not an example plugin).
fn builtin_ids() -> BTreeSet<String> {
    let root = crate::root();
    let catalog: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("assets/catalog.json")).unwrap())
            .unwrap();
    let examples: BTreeSet<String> = std::fs::read_dir(root.join("plugins/examples"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let ids: BTreeSet<String> = catalog
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        examples.iter().all(|e| ids.contains(e)),
        "an example plugin is missing from the catalog"
    );
    let mut builtins: BTreeSet<_> = ids.difference(&examples).cloned().collect();
    for id in APP_ICON_PLUGINS {
        assert!(
            builtins.insert((*id).to_string()),
            "{id} now has catalog artwork: remove its app-icon exception"
        );
        let source =
            std::fs::read_to_string(root.join(format!("crates/mandara-ui/src/plugins/{id}.rs")))
                .unwrap();
        // `cargo fmt` may put the call's arguments on their own lines.
        let flat: String = source.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            flat.contains("PluginManifest::builtin(ID,"),
            "{id}: the app-icon plugin must still be registered"
        );
    }
    for id in ART_PENDING {
        assert!(
            builtins.insert((*id).to_string()),
            "{id} now has catalog artwork: remove it from ART_PENDING"
        );
        let source =
            std::fs::read_to_string(root.join(format!("crates/mandara-ui/src/plugins/{id}.rs")))
                .unwrap();
        let flat: String = source.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            flat.contains("PluginManifest::builtin(ID,"),
            "{id}: the plugin waiting for artwork must still be registered"
        );
    }
    builtins
}

/// The number written right before byte `end` of `text`.
fn number_ending_at(text: &str, end: usize) -> Option<usize> {
    let start = text[..end]
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .len();
    text[start..end].parse().ok()
}

/// The number written right at the start of `text`.
fn number_at(text: &str) -> Option<usize> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    text[..digits].parse().ok()
}

/// Every plugin count `text` states.
fn plugin_counts(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    for phrase in PLUGIN_COUNT_BEFORE {
        found.extend(
            text.match_indices(phrase)
                .filter_map(|(at, _)| number_ending_at(text, at)),
        );
    }
    for phrase in PLUGIN_COUNT_AFTER {
        found.extend(
            text.match_indices(phrase)
                .filter_map(|(at, _)| number_at(&text[at + phrase.len()..])),
        );
    }
    found
}

/// Every count `text` states for `noun`: a number or number word right
/// before it, skipping one of `between` ("supported compositors",
/// "interface languages").
fn counts_before(text: &str, noun: &str, between: &[&str]) -> Vec<usize> {
    let lower = text.to_lowercase();
    let mut found = Vec::new();
    for (at, _) in lower.match_indices(noun) {
        let mut before = &lower[..at];
        for word in between {
            before = before.trim_end_matches(word);
        }
        let word = before
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .next()
            .unwrap_or_default();
        if let Ok(n) = word.parse() {
            found.push(n);
        } else if let Some((_, n)) = NUMBER_WORDS.iter().find(|(w, _)| *w == word) {
            found.push(*n);
        }
    }
    found
}

/// Every compositor count `text` states.
fn compositor_counts(text: &str) -> Vec<usize> {
    counts_before(text, " compositors", &[" supported"])
}

/// Every interface-language count `text` states.
fn language_counts(text: &str) -> Vec<usize> {
    counts_before(text, " languages", &[" interface", " ui"])
}

/// English plus one catalog per other language.
fn languages() -> usize {
    let dir = crate::root().join("crates/mandara-i18n/locales");
    1 + std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .count()
}

#[test]
fn the_scanners_read_every_way_a_count_is_written() {
    let text = "and 81 built-in plugins. | **Plugins** | 81 built in; badge/plugins-81%20built alt=\"81 plugins plus WebAssembly\" The 82 plugins below include 81 built-ins. The 81-plugin set uses";
    assert_eq!(plugin_counts(text).len(), 6);
    assert!(plugin_counts(text).iter().all(|n| *n == 81));
    assert_eq!(
        plugin_counts("2048 plugins on, 31 plugin panels"),
        Vec::<usize>::new()
    );
    assert_eq!(
        compositor_counts(
            "Seven compositors, all seven compositors, 6 supported compositors, many compositors"
        ),
        vec![7, 7, 6]
    );
    assert_eq!(
        language_counts(
            "Twenty languages, 20 interface languages, twenty-one UI languages, many languages"
        ),
        vec![20, 20, 21]
    );
}

#[test]
fn public_pages_state_the_real_plugin_and_compositor_counts() {
    let builtins = builtin_ids().len();
    let art_index =
        std::fs::read_to_string(crate::root().join("crates/mandara-ui/assets/plugin-art/index.rs"))
            .unwrap();
    let embedded = art_index
        .lines()
        .filter(|l| l.trim_start().starts_with("(\""))
        .count();
    assert_eq!(
        embedded + APP_ICON_PLUGINS.len() + ART_PENDING.len(),
        builtins,
        "every catalog plugin has embedded art; app-icon plugins and plugins waiting for art are counted separately"
    );
    let mut wrong = Vec::new();
    let (mut plugin_mentions, mut compositor_mentions, mut language_mentions) = (0, 0, 0);
    let languages = languages();
    for page in public_pages() {
        let text = std::fs::read_to_string(&page).unwrap();
        let name = page
            .strip_prefix(crate::root())
            .unwrap()
            .display()
            .to_string();
        for n in plugin_counts(&text) {
            plugin_mentions += 1;
            if n != builtins {
                wrong.push(format!(
                    "{name}: {n} plugins, Mandara has {builtins} built in"
                ));
            }
        }
        for n in compositor_counts(&text) {
            compositor_mentions += 1;
            if n != COMPOSITORS {
                wrong.push(format!(
                    "{name}: {n} compositors, Mandara supports {COMPOSITORS}"
                ));
            }
        }
        for n in language_counts(&text) {
            language_mentions += 1;
            if n != languages {
                wrong.push(format!("{name}: {n} languages, Mandara ships {languages} (English plus the locale catalogs)"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(
        plugin_mentions >= 5 && compositor_mentions >= 2 && language_mentions >= 3,
        "the scanners found too little ({plugin_mentions} plugin, {compositor_mentions} compositor and {language_mentions} language counts): did the wording change?"
    );
}

/// The plugin guide's table lists every built-in plugin once, and the
/// number of opt-in plugins it states is the number it marks.
#[test]
fn the_plugin_guide_lists_every_builtin_and_counts_its_opt_ins() {
    let guide = std::fs::read_to_string(crate::root().join("docs/plugins.md")).unwrap();
    let rows: Vec<&str> = guide.lines().filter(|l| l.starts_with("| **")).collect();
    assert_eq!(
        rows.len(),
        builtin_ids().len(),
        "docs/plugins.md: one table row per built-in plugin"
    );
    let marked = rows.iter().filter(|r| r.contains("*(opt-in)*")).count();
    let stated = guide
        .split_once(" first-party plugins (")
        .and_then(|(_, rest)| number_at(rest))
        .expect("docs/plugins.md states how many plugins are opt-in");
    assert_eq!(
        stated, marked,
        "docs/plugins.md: the opt-in count differs from the rows marked opt-in"
    );
}
