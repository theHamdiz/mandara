//! A panel in which a slider is its own visualizer
//! (`style.slider_visualizer`) never draws one beside it. The drawing
//! functions take an `External`, which only
//! `mandara_ui::slider_visualizer::external` gives a panel. This reads the
//! sources to hold every plugin to that: no other way to a pass, and no
//! drawing from the sound that doesn't ask for one.

use std::path::{Path, PathBuf};

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every source under `src/`, as `(path from src, code without tests or
/// comments)`.
fn code() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    files
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            let text = text.split("\n#[cfg(test)]\nmod tests").next().unwrap_or_default();
            let code: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
            (path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/"), code.join("\n"))
        })
        .collect()
}

fn files_with<'a>(code: &'a [(String, String)], needle: &str) -> Vec<&'a str> {
    let mut found: Vec<&str> = code.iter().filter(|(_, text)| text.contains(needle)).map(|(path, _)| path.as_str()).collect();
    found.sort_unstable();
    found
}

/// The parameter list of `fn name(`.
fn parameters<'a>(code: &'a [(String, String)], file: &str, name: &str) -> &'a str {
    let (_, text) = code.iter().find(|(path, _)| path == file).unwrap_or_else(|| panic!("{file}: missing"));
    let start = text.find(&format!("fn {name}(")).unwrap_or_else(|| panic!("{file}: no {name}"));
    let end = text[start..].find("{\n").unwrap();
    &text[start..start + end]
}

#[test]
fn only_the_shared_rule_lets_a_panel_draw_a_visualizer() {
    let code = code();
    assert_eq!(files_with(&code, "External(())"), ["slider_visualizer.rs"], "one place makes the pass");
    assert_eq!(files_with(&code, "External::PLACED"), ["plugins/bar_visualizer.rs"], "a visualizer you placed yourself, in no panel");
    // Everything a panel can draw from the sound takes the pass.
    for (file, name) in [("plugins/panel_fx.rs", "spectrum_bars"), ("plugins/visualizer.rs", "media_visualizer"), ("plugins/media.rs", "level_glyph"), ("plugins/media.rs", "active_audio"), ("plugins/radio/panel.rs", "meter")] {
        assert!(parameters(&code, file, name).contains("External"), "{file}: {name} takes the pass");
    }
}

/// A panel or card that listens to the output asks the rule. A new one has
/// to be added here, which is the moment to give it its `external(…)`.
#[test]
fn every_panel_that_listens_asks_the_rule() {
    let code = code();
    let plugins: Vec<&str> = files_with(&code, "SpectrumTap::bands(").into_iter().filter(|f| f.starts_with("plugins/")).collect();
    assert_eq!(plugins, ["plugins/audio.rs", "plugins/bar_visualizer.rs", "plugins/media.rs"], "who listens for a visualizer of its own");
    for panel in ["plugins/audio.rs", "plugins/media.rs", "plugins/radio/panel.rs"] {
        let (_, text) = code.iter().find(|(path, _)| path == panel).unwrap();
        assert!(text.contains("external(&[Kind::"), "{panel}: names the sliders it shows");
    }
    // Nothing in a plugin captures around the shared tap.
    assert!(files_with(&code, "spectrum::subscribe()").iter().all(|f| !f.starts_with("plugins/") || *f == "plugins/panel_fx.rs"));
    // The setting itself is read by the rule alone.
    assert_eq!(files_with(&code, "style::slider_visualizer()"), ["slider_visualizer.rs"]);
}
