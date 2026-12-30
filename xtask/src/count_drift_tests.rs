//! The public pages state how many plugins Mandara ships and how many
//! compositors it supports. Those numbers drift whenever a plugin lands on
//! one branch and the docs on another, so they are checked here against the
//! sources of truth: the plugin artwork catalog plus built-ins that use app
//! icons, and the compositors the config crate knows (one driver each).
//!
//! `pages_tests` checks the website's lists as well.

use std::collections::BTreeSet;
use std::path::PathBuf;

/// Every compositor by the name the public pages use, in their order.
const COMPOSITOR_NAMES: &[&str] = &[
    "MangoWM",
    "Niri",
    "Hyprland",
    "Umbriel",
    "Sway",
    "River Classic",
    "KWin",
    "Aqueous",
    "labwc",
    "COSMIC",
    "DriftWM",
    "Jay",
    "Pinnacle",
    "scroll",
    "dwl",
    "Zoolander",
];
const COMPOSITORS: usize = COMPOSITOR_NAMES.len();

/// Files that state the number of compositors, each at least once: a
/// rewording that hides the number from the scanner fails too.
const COMPOSITOR_COUNT_PAGES: &[&str] = &[
    "README.md",
    "AGENTS.md",
    "docs/README.md",
    "index.html",
    "flake.nix",
    "nix/package.nix",
    "packaging/arch/PKGBUILD.in",
    "packaging/aur/mandara-shell/PKGBUILD",
    "packaging/aur/mandara-shell/.SRCINFO",
    "packaging/aur/mandara-shell-bin/PKGBUILD",
    "packaging/aur/mandara-shell-bin/.SRCINFO",
    "packaging/aur/mandara-shell-git/PKGBUILD",
    "packaging/aur/mandara-shell-git/.SRCINFO",
    "crates/mandara-app/Cargo.toml",
    "crates/mandara-compositor/Cargo.toml",
    "assets/artwork/banner.html",
];

/// Files that list the compositors by name.
const COMPOSITOR_LIST_PAGES: &[&str] = &[
    "README.md",
    "AGENTS.md",
    "llms.txt",
    "CITATION.cff",
    "index.html",
    "docs/install.md",
    ".github/ISSUE_TEMPLATE/bug_report.yml",
    ".github/ISSUE_TEMPLATE/compositor.yml",
    ".github/ISSUE_TEMPLATE/performance.yml",
];

/// Taskbar draws the pinned and running applications' icons. It has no
/// standalone artwork entry in the embedded plugin-art catalog.
const APP_ICON_PLUGINS: &[&str] = &["taskbar"];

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

/// Number words a count may be written in.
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
    ("thirteen", 13),
    ("fourteen", 14),
    ("fifteen", 15),
    ("sixteen", 16),
    ("seventeen", 17),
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
    .chain(COMPOSITOR_COUNT_PAGES)
    .collect::<BTreeSet<_>>()
    .into_iter()
    .map(|p| root.join(p))
    .filter(|p| p.is_file())
    .collect();
    let docs: Vec<PathBuf> = std::fs::read_dir(root.join("docs"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .collect();
    pages.extend(docs);
    pages.sort();
    pages.dedup();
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
pub(crate) fn counts_before(text: &str, noun: &str, between: &[&str]) -> Vec<usize> {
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
    let mut found = counts_before(text, " compositors", &[" supported", " wayland", " native"]);
    found.extend(counts_before(text, " native drivers", &[]));
    // The website puts the number in an element of its own.
    for (before, after) in [("class=\"fact-figure\">", "</span> <span class=\"fact-label\">compositors"), ("class=\"d-heavy\">", "</span> <em>compositors.")] {
        found.extend(text.match_indices(after).filter_map(|(at, _)| {
            let number = text[..at].rsplit_once(before)?.1.to_lowercase();
            number.parse().ok().or_else(|| NUMBER_WORDS.iter().find(|(word, _)| *word == number).map(|(_, n)| *n))
        }));
    }
    found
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
    assert_eq!(compositor_counts("for fifteen Wayland compositors, Fifteen native drivers"), vec![15, 15]);
    assert_eq!(
        compositor_counts("<span class=\"fact-figure\">15</span> <span class=\"fact-label\">compositors, each</span> <span class=\"d-heavy\">Fifteen</span> <em>compositors.</em>"),
        vec![15, 15]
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
        embedded + APP_ICON_PLUGINS.len(),
        builtins,
        "every catalog plugin has embedded art; app-icon plugins are counted separately"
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

/// Every place that states or lists the compositors knows all of them.
#[test]
fn every_page_counts_and_names_all_compositors() {
    // The config crate's targets are what the drivers are chosen by.
    let source = std::fs::read_to_string(crate::root().join("crates/mandara-config/src/compositor.rs")).unwrap();
    let targets = source.split_once("pub const ALL: [Target; ").and_then(|(_, rest)| number_at(rest)).expect("Target::ALL states how many there are");
    assert_eq!(targets, COMPOSITORS, "a compositor was added or removed: update COMPOSITOR_NAMES and the public pages");
    let read = |page: &str| std::fs::read_to_string(crate::root().join(page)).unwrap_or_else(|e| panic!("{page}: {e}"));
    for page in COMPOSITOR_COUNT_PAGES {
        assert!(compositor_counts(&read(page)).contains(&COMPOSITORS), "{page} doesn't say Mandara supports {COMPOSITORS} compositors");
    }
    for page in COMPOSITOR_LIST_PAGES {
        let text = read(page);
        let words: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        // Whole words: "scrolling" doesn't name scroll.
        let named = |name: &str| {
            words.match_indices(name).any(|(at, _)| {
                let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
                !letter(words[..at].chars().next_back()) && !letter(words[at + name.len()..].chars().next())
            })
        };
        let missing: Vec<_> = COMPOSITOR_NAMES.iter().filter(|name| !named(name)).collect();
        assert!(missing.is_empty(), "{page} doesn't mention {missing:?}");
    }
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
