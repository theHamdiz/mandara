//! Rows follow the reading direction.
//!
//! A plain `flex()` row starts on the left in every language, so in Arabic
//! its icon, words and buttons stand in the wrong order. Rows are written
//! with `Bidi::row()` (reading order) or `Bidi::ltr_row()` (left to right on
//! purpose). This test reads the sources and fails on a new plain row with
//! more than one child, unless it is centred. The plain ones that are right
//! are listed in [`ALLOWED`] with their reason.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const BAR: &str = "a bar chip: the bar reads left to right";
const DATA: &str = "bars of a level, a time line or a frequency axis";
const BY_HAND: &str = "turned by hand for right-to-left languages";
const DRAWING: &str = "a drawing of a screen";
const ONE: &str = "one child, or a pill as wide as what it holds";
const DOTS: &str = "equal dots, no order";

/// `(file, how many, why)`.
const ALLOWED: &[(&str, usize, &str)] = &[
    ("mandara-studio/src/app/bars_page/sidebars.rs", 1, DRAWING),
    ("mandara-studio/src/app/designer/previews.rs", 17, DRAWING),
    ("mandara-ui/src/bar/badge.rs", 1, BAR),
    ("mandara-ui/src/cards/now_playing.rs", 2, BY_HAND),
    ("mandara-ui/src/desktop.rs", 2, BY_HAND),
    ("mandara-ui/src/icons.rs", 1, DRAWING),
    ("mandara-ui/src/installer_overlay.rs", 1, ONE),
    ("mandara-ui/src/keepassxc_prompt.rs", 1, DOTS),
    ("mandara-ui/src/keyring_prompt.rs", 1, DOTS),
    ("mandara-ui/src/overlays/launcher_looks.rs", 1, ONE),
    ("mandara-ui/src/plugins/bluetooth.rs", 1, BAR),
    ("mandara-ui/src/plugins/clock.rs", 1, BAR),
    ("mandara-ui/src/plugins/color_picker.rs", 1, BAR),
    ("mandara-ui/src/plugins/containers.rs", 1, BAR),
    ("mandara-ui/src/plugins/dock/applications.rs", 1, ONE),
    ("mandara-ui/src/plugins/dock/mod.rs", 1, BAR),
    ("mandara-ui/src/plugins/dock/stacks.rs", 1, ONE),
    ("mandara-ui/src/plugins/drives.rs", 1, BAR),
    ("mandara-ui/src/plugins/equalizer/panel.rs", 1, ONE),
    ("mandara-ui/src/plugins/game_bar.rs", 1, BAR),
    ("mandara-ui/src/plugins/git_repos.rs", 1, BAR),
    ("mandara-ui/src/plugins/jannah/panel.rs", 1, ONE),
    ("mandara-ui/src/plugins/language.rs", 1, BAR),
    ("mandara-ui/src/plugins/local_ai.rs", 1, BAR),
    ("mandara-ui/src/plugins/main_menu.rs", 1, BY_HAND),
    ("mandara-ui/src/plugins/media.rs", 3, BAR),
    ("mandara-ui/src/plugins/media/lyrics_view.rs", 1, BY_HAND),
    ("mandara-ui/src/plugins/mini_stats.rs", 2, BAR),
    ("mandara-ui/src/plugins/net_speed.rs", 3, BAR),
    ("mandara-ui/src/plugins/panel_fx.rs", 3, DATA),
    ("mandara-ui/src/plugins/pomodoro.rs", 1, BAR),
    ("mandara-ui/src/plugins/ports.rs", 1, BAR),
    ("mandara-ui/src/plugins/power.rs", 1, BAR),
    ("mandara-ui/src/plugins/prayer.rs", 1, BAR),
    ("mandara-ui/src/plugins/presentation.rs", 1, BAR),
    ("mandara-ui/src/plugins/profiles.rs", 1, BAR),
    ("mandara-ui/src/plugins/quran/mod.rs", 1, BAR),
    ("mandara-ui/src/plugins/quran/panel.rs", 1, ONE),
    ("mandara-ui/src/plugins/resources/bar.rs", 2, BAR),
    ("mandara-ui/src/plugins/screen_time.rs", 1, BAR),
    ("mandara-ui/src/plugins/soundscapes.rs", 2, BAR),
    ("mandara-ui/src/plugins/stash/mod.rs", 1, BAR),
    ("mandara-ui/src/plugins/sudoku.rs", 1, BAR),
    ("mandara-ui/src/plugins/tailscale.rs", 1, BAR),
    ("mandara-ui/src/plugins/taskbar.rs", 1, BAR),
    ("mandara-ui/src/plugins/tiles.rs", 1, BAR),
    ("mandara-ui/src/plugins/todo.rs", 1, BAR),
    ("mandara-ui/src/plugins/tray.rs", 1, BAR),
    ("mandara-ui/src/plugins/uptime.rs", 1, BAR),
    ("mandara-ui/src/plugins/view.rs", 1, BAR),
    ("mandara-ui/src/plugins/visualizer.rs", 3, DATA),
    ("mandara-ui/src/plugins/workspaces.rs", 2, BAR),
    ("mandara-ui/src/plugins/world_clock.rs", 2, BAR),
    ("mandara-ui/src/polkit.rs", 1, DOTS),
    ("mandara-ui/src/powerctl/session_menu.rs", 3, ONE),
    ("mandara-ui/src/sidebar_tabs.rs", 1, ONE),
];

/// `source` with comments and the insides of strings and characters blanked,
/// up to its unit tests.
fn code(source: &str) -> Vec<u8> {
    let s = source.split("#[cfg(test)]\nmod tests").next().unwrap_or_default().as_bytes();
    let mut out = s.to_vec();
    let mut i = 0;
    while i < s.len() {
        let end = match s[i] {
            b'/' if s.get(i + 1) == Some(&b'/') => s[i..].iter().position(|&b| b == b'\n').map_or(s.len(), |n| i + n),
            b'"' => {
                let mut k = i + 1;
                while k < s.len() && s[k] != b'"' {
                    k += if s[k] == b'\\' { 2 } else { 1 };
                }
                k + 1
            }
            b'\'' if s.get(i + 2) == Some(&b'\'') => i + 3,
            b'\'' if s.get(i + 1) == Some(&b'\\') && s.get(i + 3) == Some(&b'\'') => i + 4,
            _ => {
                i += 1;
                continue;
            }
        };
        let end = end.min(s.len());
        out[i..end].iter_mut().filter(|b| **b != b'\n').for_each(|b| *b = b' ');
        i = end;
    }
    out
}

/// The method names called on the element whose chain holds byte `at`, in
/// order, the arguments' own calls left out.
fn chain(s: &[u8], at: usize) -> String {
    let (mut depth, mut from) = (0, at);
    while from > 0 {
        match s[from - 1] {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' if depth == 0 => break,
            b'(' | b'[' | b'{' => depth -= 1,
            b';' | b',' if depth == 0 => break,
            _ => {}
        }
        from -= 1;
    }
    let mut out = String::new();
    depth = 0;
    for &b in &s[from..] {
        match b {
            b')' | b']' | b'}' if depth == 0 => break,
            b')' | b']' | b'}' => depth -= 1,
            b';' | b',' if depth == 0 => break,
            _ => {}
        }
        if depth == 0 && !b.is_ascii_whitespace() {
            out.push(char::from(b));
        }
        if matches!(b, b'(' | b'[' | b'{') {
            depth += 1;
        }
    }
    out
}

/// The lines of plain rows with more than one child.
fn plain_rows(source: &str) -> Vec<usize> {
    let s = code(source);
    let mut lines = Vec::new();
    for at in (0..s.len()).filter(|&i| s[i..].starts_with(b".flex()")) {
        let calls = chain(&s, at);
        let has = |name: &str| calls.contains(name);
        let children = calls.matches(".child(").count() + calls.matches(".when_some(").count() + calls.matches(".when(").count();
        let row = !has(".flex_col") && !has(".flex_row_reverse(") && !has(".justify_center(");
        if row && (has(".children(") || children > 1 && has(".child(")) {
            lines.push(s[..at].iter().filter(|&&b| b == b'\n').count() + 1);
        }
    }
    lines
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())).flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn rows_follow_the_reading_direction() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates/");
    let mut files = Vec::new();
    for krate in ["mandara-ui/src", "mandara-studio/src"] {
        sources(&crates.join(krate), &mut files);
    }
    assert!(files.len() > 100, "sources not found");
    let allowed: BTreeMap<&str, usize> = ALLOWED.iter().map(|&(file, n, _)| (file, n)).collect();
    let mut wrong = Vec::new();
    for path in files {
        let name = path.strip_prefix(crates).expect("under crates/").to_string_lossy().into_owned();
        let rows = plain_rows(&fs::read_to_string(&path).expect("readable source"));
        if rows.len() > allowed.get(name.as_str()).copied().unwrap_or(0) {
            wrong.push(format!("{name}: lines {rows:?}"));
        }
    }
    assert!(wrong.is_empty(), "plain `flex()` rows stay left to right in Arabic; use `.row()` (or `.ltr_row()` when that is meant), or list them with a reason:\n{}", wrong.join("\n"));
}

#[test]
fn a_plain_row_is_found_and_a_mirrored_or_centred_one_is_not() {
    let row = "fn a() { div().flex().gap(px(2.0)).child(icon).child(div().flex_col().child(x)) }";
    assert_eq!(plain_rows(row), [1]);
    for fine in [
        "fn a() { div().row().child(icon).child(label) }",
        "fn a() { div().flex().flex_col().child(icon).child(label) }",
        "fn a() { div().flex().justify_center().child(icon).child(label) }",
        "fn a() { div().flex().child(label) }",
        "// div().flex().child(icon).child(label)",
    ] {
        assert_eq!(plain_rows(fine), Vec::<usize>::new(), "{fine}");
    }
}
