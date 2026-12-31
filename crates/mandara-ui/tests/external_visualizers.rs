//! A panel in which a slider is its own visualizer
//! (`style.slider_visualizer`) never draws one beside it. The drawing
//! functions take an `External`, which only
//! `mandara_ui::slider_visualizer::external` gives a panel that shows
//! sliders. This reads the sources, Studio's too, to hold everything to
//! that: no other way to a pass, no drawing that doesn't take one, and the
//! right sliders named for each panel.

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

/// Every source of the shell's interface, as `(path from src, code without
/// tests or comments)`; Studio's paths start with `studio/`.
fn code() -> Vec<(String, String)> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = code_in(&here.join("src"), "");
    all.extend(code_in(&here.join("../mandara-studio/src"), "studio/"));
    all
}

fn code_in(src: &Path, prefix: &str) -> Vec<(String, String)> {
    let mut files = Vec::new();
    sources(src, &mut files);
    files
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            let text = text.split("\n#[cfg(test)]\nmod tests").next().unwrap_or_default();
            let code: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
            (format!("{prefix}{}", path.strip_prefix(src).unwrap().to_string_lossy().replace('\\', "/")), code.join("\n"))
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

/// The files that mention `name` as a whole word, however it is imported or
/// renamed.
fn mentions<'a>(code: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found: Vec<&str> = code
        .iter()
        .filter(|(_, text)| text.match_indices(name).any(|(at, _)| !text[..at].ends_with(word) && !text[at + name.len()..].starts_with(word)))
        .map(|(path, _)| path.as_str())
        .collect();
    found.sort_unstable();
    found
}

/// What each `external([…])` in `text` names.
fn named(text: &str) -> Vec<&str> {
    text.match_indices("external([").map(|(at, call)| text[at + call.len()..].split(']').next().unwrap()).collect()
}

const RULE: &str = "slider_visualizer.rs";
const AUDIO: &str = "plugins/audio.rs";
const MEDIA: &str = "plugins/media.rs";
const RADIO: &str = "plugins/radio/panel.rs";
const BAR: &str = "plugins/bar_visualizer.rs";
const FX: &str = "plugins/panel_fx.rs";
const VISUALIZER: &str = "plugins/visualizer.rs";
const WALLPAPER: &str = "wallpaper.rs";
const STUDIO: &str = "studio/app/audio_page.rs";

#[test]
fn every_way_to_a_pass_is_named_and_has_one_user() {
    let code = code();
    assert_eq!(files_with(&code, "External(())"), [RULE], "one place makes a pass");
    // The three that no slider can take away, each for one surface.
    assert_eq!(mentions(&code, "PLACED_IN_BAR"), [BAR, RULE], "the visualizer you placed in the bar, in no panel");
    assert_eq!(mentions(&code, "WITHOUT_SLIDERS"), [MEDIA, RULE], "sound without a player: no track, so no slider");
    assert_eq!(mentions(&code, "STUDIO_PREVIEW"), [RULE, STUDIO], "Studio's preview of the visualizer itself");
    // Whoever holds a pass is known here; a new one needs a look at the
    // rule. (Other things named External don't come from it.)
    let holders: Vec<&str> = mentions(&code, "External").into_iter().filter(|f| *f == RULE || files_with(&code, "slider_visualizer::").contains(f)).collect();
    assert_eq!(holders, [AUDIO, BAR, MEDIA, FX, RADIO, VISUALIZER, RULE, STUDIO]);
}

#[test]
fn everything_drawn_from_the_sound_takes_a_pass() {
    let code = code();
    for (file, name) in [(FX, "spectrum_bars"), (VISUALIZER, "media_visualizer"), (VISUALIZER, "draw"), (MEDIA, "level_glyph"), (MEDIA, "active_audio"), (RADIO, "meter")] {
        assert!(parameters(&code, file, name).contains("External"), "{file}: {name} takes the pass");
    }
    // What the two public ones are built from stays private to its file.
    for name in ["draw_source", "bars", "wave", "ring"] {
        let (_, text) = code.iter().find(|(path, _)| path == VISUALIZER).unwrap();
        assert!(text.contains(&format!("\nfn {name}(")), "{VISUALIZER}: {name} is private");
    }
}

/// Each panel names exactly the sliders it shows. A new one has to be added
/// here, which is the moment to give it its `external([…])`.
#[test]
fn every_panel_names_the_sliders_it_shows() {
    let code = code();
    let mut asks: Vec<(&str, Vec<&str>)> = code.iter().filter(|(path, _)| path != RULE).map(|(path, text)| (path.as_str(), named(text))).filter(|(_, kinds)| !kinds.is_empty()).collect();
    asks.sort_unstable();
    assert_eq!(asks, [(AUDIO, vec!["Kind::Volume"; 2]), (MEDIA, vec!["Kind::Progress"; 2]), (RADIO, vec!["Kind::Volume"; 2])]);
    let listens: Vec<&str> = files_with(&code, "SpectrumTap::bands(").into_iter().filter(|f| *f != RULE).collect();
    assert_eq!(listens, [AUDIO, BAR, MEDIA, WALLPAPER], "who listens for a visualizer of its own; the wallpaper is no panel");
    // Nothing in a plugin captures around the shared tap.
    assert!(files_with(&code, "spectrum::subscribe()").iter().all(|f| !f.starts_with("plugins/") || *f == FX));
    // The setting itself is read by the rule alone.
    assert_eq!(files_with(&code, "style::slider_visualizer()"), [RULE]);
}

/// A moving slider repaints itself; a timer that redraws its whole panel
/// for it would bring back the stutter.
#[test]
fn no_slider_redraws_its_panel_to_move() {
    let code = code();
    let (_, radio) = code.iter().find(|(path, _)| path == RADIO).unwrap();
    let own = &radio[radio.find("fn own_sound(").unwrap()..];
    let own = &own[..own.find("\n}\n").unwrap()];
    assert!(own.contains("wake.ask(") && !own.contains("redraw_in("), "the radio's slider asks for its frames like the others");
    // A panel hands its slider the sound; `slider.rs` alone paints it.
    let live = files_with(&code, "paint_live(");
    assert!(live.contains(&"slider.rs") && !live.contains(&AUDIO) && !live.contains(&MEDIA), "one place paints the sound of a slider: {live:?}");
}
