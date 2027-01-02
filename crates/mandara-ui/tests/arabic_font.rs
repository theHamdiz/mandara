//! Mandara sets Arabic in Alexandria. This guard fails when the font Cairo
//! comes back as a default, a fallback, a Look's font or something the
//! installer, the packages or the docs ask for. It stays a font anyone may
//! pick, and tests may use its name for one that was picked.
//!
//! Every other mention is listed in [`KNOWN`] with its count: most are the
//! city.
//!
//! Long sentences have to go through `bidi::paragraph` as well: given to an
//! element as plain text, an Arabic one breaks inside its words.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Files that may say "cairo" outside comments and tests (time zone names
/// aside), how often, and why.
const KNOWN: &[(&str, usize, &str)] = &[
    ("crates/mandara-config/src/upgrade.rs", 3, "moves the two Looks that were set in it to Alexandria"),
    ("crates/mandara-services/src/radio/station.rs", 4, "radio stations of the city"),
    ("crates/mandara-services/src/world_clock.rs", 1, "the city"),
    ("crates/mandara-studio/src/app/time_card.rs", 1, "the city, as an example search"),
    ("crates/mandara-ui/src/lock/paint.rs", 1, "tells that a picked font has Arabic letters"),
    ("crates/mandara-ui/src/timezone.rs", 1, "the city, as an example filter"),
    ("docs/dock-and-launcher.md", 1, "the city, as an example question"),
    ("vendor/gpui_wgpu/src/cosmic_text_system.rs", 2, "keeps it out of the fallbacks; tells that a picked font has Arabic letters"),
];
/// What is read besides the sources: anything that ships or tells people
/// what to install.
const OTHER: &[&str] = &["AGENTS.md", "README.md", "index.html", "assets", "docs", "nix", "packaging", ".github"];
/// Text files looked at in [`OTHER`].
const TEXT: &[&str] = &["md", "html", "css", "js", "svg", "nix", "toml", "yml", "yaml", "sh", "PKGBUILD", "SRCINFO"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The files under `at` (or `at` itself) with one of `ends`, tests aside.
fn files(at: &Path, ends: &[&str], out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(at) {
        for entry in entries.flatten() {
            if !matches!(entry.file_name().to_str(), Some("tests" | "tests.rs" | "target")) {
                files(&entry.path(), ends, out);
            }
        }
        return;
    }
    let name = at.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if at.is_file() && !name.ends_with("_tests.rs") && ends.iter().any(|end| name.ends_with(end)) {
        out.push(at.to_path_buf());
    }
}

/// How often `text` says "cairo", time zone names aside.
fn mentions(text: &str) -> usize {
    text.to_lowercase().replace("africa/cairo", "").replace("chrono_tz::africa::cairo", "").matches("cairo").count()
}

/// The code of a Rust file: no comments, and nothing from its test module on.
fn code(text: &str) -> String {
    let tests = ["#[cfg(test)]\nmod ", "#[cfg(test)]\npub(crate) mod "].iter().filter_map(|start| text.find(start)).min();
    let text = &text[..tests.unwrap_or(text.len())];
    text.lines().filter(|line| !line.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

#[test]
fn nothing_depends_on_the_font_cairo() {
    let root = root();
    let mut found = BTreeMap::new();
    let mut sources = Vec::new();
    for dir in ["crates", "xtask/src", "vendor/gpui_wgpu/src"] {
        files(&root.join(dir), &["rs"], &mut sources);
    }
    assert!(sources.len() > 500, "{} sources", sources.len());
    let mut others = Vec::new();
    for at in OTHER {
        files(&root.join(at), TEXT, &mut others);
    }
    assert!(others.len() > 50, "{} other files", others.len());
    for (path, rust) in sources.iter().map(|p| (p, true)).chain(others.iter().map(|p| (p, false))) {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        let count = mentions(&if rust { code(&text) } else { text });
        if count > 0 {
            let name = path.strip_prefix(&root).expect("inside the repository").to_string_lossy().replace('\\', "/");
            found.insert(name, count);
        }
    }
    let known: BTreeMap<String, usize> = KNOWN.iter().map(|(path, count, _)| ((*path).to_string(), *count)).collect();
    assert_eq!(found, known, "Arabic is set in Alexandria; a new mention that isn't the font goes into KNOWN");
}

/// Sentences this long (in English) wrap in a card or a narrow panel.
const LONG: usize = 45;

/// The long sentences `code` hands to an element as plain text, though they
/// may wrap (one that is shortened to its row can't).
fn plain_sentences(code: &str) -> Vec<&str> {
    code.match_indices(".child(")
        .filter_map(|(at, child)| {
            let inner = code[at + child.len()..].trim_start();
            let literal = ["t(\"", "tr(\"", "tl(\""].iter().find_map(|call| inner.strip_prefix(call))?;
            let sentence = &literal[..literal.match_indices('"').find(|(i, _)| !literal[..*i].ends_with('\\'))?.0];
            let element = &code[code[..at].rfind("div()")?..at];
            (sentence.len() >= LONG && !element.contains("truncate") && !element.contains("clamp")).then_some(sentence)
        })
        .collect()
}

#[test]
fn long_sentences_are_paragraphs() {
    let long = "A sentence that is long enough to wrap in a card.";
    assert_eq!(plain_sentences(&format!("div().child(t(\"{long}\"))")), [long]);
    assert!(plain_sentences(&format!("div().truncate().child(t(\"{long}\"))")).is_empty());
    assert!(plain_sentences(&format!("div().child(paragraph(t(\"{long}\")))")).is_empty());
    let mut sources = Vec::new();
    for dir in ["crates/mandara-studio/src", "crates/mandara-ui/src"] {
        files(&root().join(dir), &["rs"], &mut sources);
    }
    assert!(sources.len() > 200);
    let plain: Vec<String> = sources
        .iter()
        .flat_map(|path| {
            let code = code(&std::fs::read_to_string(path).expect("source"));
            plain_sentences(&code).into_iter().map(|s| format!("{}: {s}", path.display())).collect::<Vec<_>>()
        })
        .collect();
    assert!(plain.is_empty(), "wrap these in bidi::paragraph: {plain:#?}");
}

/// No text shown to people names it beside Mandara's own fonts.
#[test]
fn no_catalog_names_the_font_cairo() {
    let mut catalogs = Vec::new();
    files(&root().join("crates/mandara-i18n/locales"), &["toml", "keys.txt"], &mut catalogs);
    assert!(catalogs.len() > 20);
    for path in catalogs {
        let text = std::fs::read_to_string(&path).expect("catalog");
        for line in text.lines().filter(|line| mentions(line) > 0) {
            assert!(!["Alexandria", "Inter", "JetBrains", "font"].iter().any(|word| line.contains(word)), "{}: {line}", path.display());
        }
    }
}
