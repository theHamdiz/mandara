//! The guides state how many Looks, bar presets, Studio pages, motion
//! presets, wallpaper styles, clock faces and language packs there are.
//! Each of those is a list in the code, so the numbers are compared with it.
//! Plugins, compositors and languages have their own check in
//! `count_drift_tests`.

use crate::count_drift_tests::counts_before;

fn source(path: &str) -> String {
    std::fs::read_to_string(crate::root().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The length `N` of the array declared as `<declaration>N]`.
fn length(path: &str, declaration: &str) -> usize {
    let text = source(path);
    let mut found = text.split(declaration).skip(1);
    let length = found.next().and_then(|rest| rest.split(']').next()).and_then(|n| n.trim().parse().ok());
    assert!(found.next().is_none(), "{path}: `{declaration}` is there twice");
    length.unwrap_or_else(|| panic!("{path}: no `{declaration}N]`"))
}

fn bar_presets() -> usize {
    let designer = source("crates/mandara-studio/src/app/designer.rs");
    let list = designer.split("const PRESETS: &[Preset] = &[").nth(1).unwrap().split("\n];").next().unwrap();
    let flat: String = list.chars().filter(|c| !c.is_whitespace()).collect();
    flat.matches("name:tk(").count() + flat.matches("styled(tk(").count()
}

/// Text as a reader sees it: markup never stands between a number and its
/// noun. `<` before a space or a digit is a plain "less than".
fn readable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tag = &rest[at..];
        let opens = tag[1..].starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!'));
        match tag.find('>').filter(|_| opens) {
            // Alternative text and descriptions state counts too.
            Some(end) => {
                for attribute in [" alt=\"", " content=\""] {
                    if let Some((_, words)) = tag[..end].split_once(attribute) {
                        out.push(' ');
                        out.push_str(words.split('"').next().unwrap_or_default());
                        out.push(' ');
                    }
                }
                rest = &tag[end + 1..];
            }
            None => {
                out.push('<');
                rest = &tag[1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn guides() -> Vec<(String, String)> {
    let root = crate::root();
    let mut names: Vec<String> = ["README.md", "AGENTS.md", "PLUGINS.md", "llms.txt", "CITATION.cff", "index.html", "crates/mandara-wallgen/Cargo.toml", "crates/mandara-i18n/locales/keys.txt"].map(String::from).into();
    for entry in std::fs::read_dir(root.join("docs")).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        // Past measurements keep the numbers they were taken with.
        if name.ends_with(".md") && !["performance.md", "releasing.md"].contains(&name.as_str()) {
            names.push(format!("docs/{name}"));
        }
    }
    names.into_iter().map(|name| (readable(&source(&name)), name)).map(|(text, name)| (name, text)).collect()
}

#[test]
fn counts_are_read_through_markup_and_qualifiers() {
    let text = readable("<b class=\"d-heavy\">Twenty</b> <em>bar presets.</em> <img alt=\"6 bar presets\"/> 3 < 4 and 5 bar presets");
    assert_eq!(text, "Twenty bar presets. 6 bar presets 3 < 4 and 5 bar presets");
    assert_eq!(counts_before(&text, " bar presets", &[]), [20, 6, 5]);
    assert_eq!(counts_before("twenty built-in one-click looks", " one-click looks", &[" built-in"]), [20]);
}

#[test]
fn the_guides_state_the_real_counts() {
    let pages = length("crates/mandara-studio/src/registry.rs", "pub const ALL: [Section; ");
    let looks = length("crates/mandara-config/src/looks.rs", "pub const LOOKS: [LookDef; ");
    let styles = length("crates/mandara-wallgen-model/src/style.rs", "pub const ALL: [Style; ");
    let packs = length("crates/mandara-i18n/src/lib.rs", "pub const ALL: [Lang; ") - 1;
    let presets = bar_presets();
    // Words after the number, and what it has to be.
    let claims = [
        (" bar presets", presets),
        (" one-click looks", looks),
        (" one-click desktop looks", looks),
        (" looks, one click each in studio → themes", looks),
       
        (" pages of settings", pages),
        (" pages in six groups", pages),
        (" pages preview", pages),
        (" pages into", pages),
        (" styles, up to 8k", styles),
        (" styles (mesh", styles),
        (" styles, every variable", styles),
        (" resolution-independent styles", styles),
        (" styles, any palette", styles),
        (" looks, each with its own controls", styles),
        (" faces, including", length("crates/mandara-config/src/desktop_widgets.rs", "pub const ALL: [ClockFace; ")),
        (" non-english language packs", packs),
        (" catalogs in `crates/mandara-i18n", packs),
    ];
    let mut wrong = Vec::new();
    let mut read = 0;
    for (name, text) in guides() {
        for (words, real) in claims {
            for stated in counts_before(&text, words, &[" built-in"]) {
                read += 1;
                if stated != real {
                    wrong.push(format!("{name}: \"{stated}{words}\", there are {real}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(read >= 15, "only {read} counts found: did the wording change?");
}
