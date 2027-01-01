use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

use super::*;
use crate::catalog;
use crate::palette::PaletteAdjustments;

/// Every built-in theme in both looks.
fn every_builtin() -> impl Iterator<Item = MandaraPalette> {
    catalog::builtin().iter().flat_map(|t| [t.palette(true), t.palette(false)])
}

fn parse(body: &str) -> toml::Table {
    body.parse::<toml::Table>().unwrap_or_else(|e| panic!("not TOML: {e}\n{body}"))
}

fn look<'a>(file: &'a toml::Table, p: &MandaraPalette) -> &'a toml::Table {
    let name = if p.is_dark { "dark" } else { "light" };
    file[name].as_table().unwrap_or_else(|| panic!("no [{name}] table"))
}

fn color(table: &toml::Table, key: &str) -> Color {
    let hex = table[key].as_str().unwrap_or_else(|| panic!("{key} is not a string"));
    assert!(
        hex.len() == 7 && hex.starts_with('#') && hex[1..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "{key} = {hex:?} is not an opaque lowercase #rrggbb"
    );
    Color::hex(hex)
}

fn hex(c: Color) -> String {
    let [r, g, b, _] = c.to_rgba8();
    format!("#{r:02x}{g:02x}{b:02x}")
}

const CORNICHE_DARK: &str = include_str!("golden/corniche-dark.toml");
const CORNICHE_LIGHT: &str = include_str!("golden/corniche-light.toml");

/// Whether `MANDARA_GOLDEN_DUMP` asks for the golden files to be rewritten:
/// only `1` does; any other value still checks them.
fn golden_dump(value: Option<std::ffi::OsString>) -> bool {
    value.is_some_and(|value| value == "1")
}

#[test]
fn only_a_golden_dump_of_1_skips_the_check() {
    assert!(golden_dump(Some("1".into())));
    for value in [None, Some("0"), Some(""), Some("yes"), Some("11")] {
        assert!(!golden_dump(value.map(Into::into)), "{value:?}");
    }
}

/// `MANDARA_GOLDEN_DUMP=1` rewrites the golden files after a deliberate
/// change of the format or of the Corniche palette.
#[test]
fn golden_output_for_a_dark_and_a_light_preset() {
    let theme = catalog::find("mandara-corniche").unwrap();
    if golden_dump(std::env::var_os("MANDARA_GOLDEN_DUMP")) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/desktop_colors/golden");
        std::fs::write(dir.join("corniche-dark.toml"), render(&theme.palette(true))).unwrap();
        std::fs::write(dir.join("corniche-light.toml"), render(&theme.palette(false))).unwrap();
        return;
    }
    assert_eq!(render(&theme.palette(true)), CORNICHE_DARK);
    assert_eq!(render(&theme.palette(false)), CORNICHE_LIGHT);
}

#[test]
fn the_file_carries_version_name_and_the_current_look_only() {
    for p in every_builtin() {
        let body = render(&p);
        let file = parse(&body);
        assert_eq!(file["version"].as_integer(), Some(1), "{}", p.name);
        assert_eq!(file["name"].as_str(), Some("Mandara"), "{}", p.name);
        let (this, other) = if p.is_dark { ("dark", "light") } else { ("light", "dark") };
        assert!(file.contains_key(this) && !file.contains_key(other), "{}: one table, named after the look", p.name);
        assert_eq!(file.len(), 3, "{}: nothing else at the top level", p.name);
        assert!(look(&file, &p).contains_key("selection") && look(&file, &p).contains_key("selection_text"), "{}: both or neither", p.name);
        assert!(body.len() < MAX_BYTES / 32, "{}: {} bytes is not far below 64 KiB", p.name, body.len());
        assert!(body.len() <= RENDER_CAPACITY && body.capacity() == RENDER_CAPACITY, "{}: one allocation of {RENDER_CAPACITY} bytes holds {}", p.name, body.len());
    }
}

#[test]
fn the_mapping_is_exact() {
    for p in every_builtin() {
        let file = parse(&render(&p));
        let t = look(&file, &p);
        let exact = [
            ("background", p.surface_base),
            ("accent", p.primary),
            ("chrome", p.surface_container),
            ("sidebar", p.surface_container_low),
            ("text_muted", p.on_surface_variant),
            ("border", p.outline),
            ("error", p.urgent_coral),
            ("warning", p.warning_amber),
            ("success", p.success_emerald),
            ("selection", p.primary_container),
        ];
        for (key, token) in exact {
            assert_eq!(hex(color(t, key)), hex(token), "{} {key}", p.name);
        }
        // The contrast guard keeps a pair that already reads untouched.
        for (key, token, ground) in [("text", p.on_surface, p.surface_base), ("accent_text", p.on_primary, p.primary), ("selection_text", p.on_surface, p.primary_container)] {
            if reads(token, ground) {
                assert_eq!(hex(color(t, key)), hex(token), "{} {key}", p.name);
            }
        }
        assert_eq!(t.len(), 14, "{}: thirteen colours and the terminal", p.name);
    }
}

#[test]
fn every_role_maps_to_its_palette_token_by_name() {
    // A palette whose every token is distinct shows a swapped role at once.
    let mut p = catalog::find("mandara-corniche").unwrap().palette(true);
    p.surface_base = Color::hex("#101010");
    p.surface_container = Color::hex("#202020");
    p.surface_container_low = Color::hex("#181818");
    p.on_surface = Color::hex("#f0f0f0");
    p.on_surface_variant = Color::hex("#c0c0c0");
    p.outline = Color::hex("#808080");
    p.primary = Color::hex("#a0c8ff");
    p.on_primary = Color::hex("#002040");
    p.primary_container = Color::hex("#304060");
    p.urgent_coral = Color::hex("#ff6060");
    p.warning_amber = Color::hex("#ffc040");
    p.success_emerald = Color::hex("#40d080");
    let file = parse(&render(&p));
    let t = look(&file, &p);
    let expected = [
        ("background", "#101010"),
        ("chrome", "#202020"),
        ("sidebar", "#181818"),
        ("text", "#f0f0f0"),
        ("text_muted", "#c0c0c0"),
        ("border", "#808080"),
        ("accent", "#a0c8ff"),
        ("accent_text", "#002040"),
        ("selection", "#304060"),
        ("selection_text", "#f0f0f0"),
        ("error", "#ff6060"),
        ("warning", "#ffc040"),
        ("success", "#40d080"),
    ];
    for (key, value) in expected {
        assert_eq!(t[key].as_str(), Some(value), "{key}");
    }
}

#[test]
fn the_terminal_has_the_sixteen_ansi_colours() {
    for p in every_builtin() {
        let file = parse(&render(&p));
        let terminal = look(&file, &p)["terminal"].as_array().unwrap();
        assert_eq!(terminal.len(), 16, "{}", p.name);
        for (i, (written, computed)) in terminal.iter().zip(ansi(&p)).enumerate() {
            assert_eq!(written.as_str(), Some(hex(computed).as_str()), "{} terminal[{i}]", p.name);
        }
    }
}

/// The written pairs, as a reader parses them.
fn assert_reads(p: &MandaraPalette, what: &str) {
    let file = parse(&render(p));
    let t = look(&file, p);
    let text = color(t, "text").contrast_ratio(color(t, "background"));
    let accent = color(t, "accent_text").contrast_ratio(color(t, "accent"));
    let selection = color(t, "selection_text").contrast_ratio(color(t, "selection"));
    assert!(text >= TEXT_CONTRAST, "{what}: text on background {text:.2}");
    assert!(accent >= TEXT_CONTRAST, "{what}: accent_text on accent {accent:.2}");
    assert!(selection >= TEXT_CONTRAST, "{what}: selection_text on selection {selection:.2}");
}

#[test]
fn every_preset_meets_the_contrast_targets_in_both_looks() {
    for p in every_builtin() {
        assert_reads(&p, &format!("{} dark={}", p.name, p.is_dark));
    }
}

#[test]
fn tuned_and_mid_tone_palettes_still_meet_the_contrast_targets() {
    let tunings = [
        PaletteAdjustments { lightness_shift: 0.15, ..Default::default() },
        PaletteAdjustments { lightness_shift: -0.15, ..Default::default() },
        PaletteAdjustments { chroma_scale: 1.8, hue_shift: 90.0, ..Default::default() },
        PaletteAdjustments { contrast: crate::palette::Contrast::High, ..Default::default() },
    ];
    for p in every_builtin() {
        for adj in &tunings {
            assert_reads(&p.adjusted(adj), &format!("{} dark={} {adj:?}", p.name, p.is_dark));
        }
    }
    // Text the palette made unreadable moves, as little as needed, and
    // the palette is left as it was.
    let mut p = catalog::find("mandara-corniche").unwrap().palette(true);
    p.primary = Color::hex("#777777");
    p.on_primary = Color::hex("#808080");
    p.on_surface = p.surface_base.lighten(0.05);
    p.primary_container = p.surface_base.lighten(0.08);
    let before = p.clone();
    assert_reads(&p, "mid-grey accent and dim text");
    assert_eq!(p, before, "the palette itself never changes");
    let roles = Roles::of(&p);
    assert_eq!(roles.accent, p.primary, "the accent is kept");
    assert_ne!(roles.accent_text, p.on_primary);
    assert_ne!(roles.text, p.on_surface);
    assert_eq!(roles.selection, p.primary_container, "the selection is kept");
    assert_ne!(roles.selection_text, p.on_surface);
}

/// The guard reaches the target on any ground, even for text drawn in the
/// ground's own colour: greys from black to white and saturated hues.
#[test]
fn the_contrast_guard_reaches_the_target_on_every_ground() {
    let mut grounds: Vec<Color> = (0..=100).map(|l| Color::oklch(l as f32 / 100.0, 0.0, 0.0)).collect();
    for hue in (0..360).step_by(30) {
        for l in (20..=90).step_by(5) {
            grounds.push(Color::oklch(l as f32 / 100.0, 0.12, hue as f32).gamut_mapped());
        }
    }
    for ground in grounds {
        for text in [ground, Color::hex("#000000"), Color::hex("#ffffff"), ground.lighten(0.1), ground.lighten(-0.1)] {
            let moved = readable(text, ground);
            assert!(reads(moved, ground), "{} on {}: {:.2}", hex(moved), hex(ground), written(moved).contrast_ratio(written(ground)));
        }
    }
}

fn runtime() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn corniche(dark: bool) -> MandaraPalette {
    catalog::find("mandara-corniche").unwrap().palette(dark)
}

#[test]
fn an_unset_or_relative_runtime_dir_writes_nothing() {
    assert_eq!(runtime_dir_from(None), None);
    assert_eq!(runtime_dir_from(Some("".into())), None);
    assert_eq!(runtime_dir_from(Some("relative/run".into())), None);
    assert_eq!(runtime_dir_from(Some("/run/user/1000".into())), Some(PathBuf::from("/run/user/1000")));
    assert_eq!(Publisher::new(None).publish(&corniche(true)).unwrap(), Outcome::NoRuntimeDir);
    assert_eq!(Publisher::new(None).withdraw().unwrap(), Outcome::NoRuntimeDir);
    // Set, but not a directory: nothing is written there or beside it.
    let dir = runtime();
    let file = dir.path().join("not-a-dir");
    std::fs::write(&file, "x").unwrap();
    let mut publisher = Publisher::new(Some(file.clone()));
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::NoRuntimeDir);
    let missing = dir.path().join("missing");
    assert_eq!(Publisher::new(Some(missing.clone())).publish(&corniche(true)).unwrap(), Outcome::NoRuntimeDir);
    assert!(!missing.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "x");
}

#[test]
fn the_file_is_private_and_nothing_is_left_beside_it() {
    let dir = runtime();
    let mut publisher = Publisher::new(Some(dir.path().into()));
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::Written);
    let target = dir.path().join(FILE_NAME);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), render(&corniche(true)));
    assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(publisher.publish(&corniche(false)).unwrap(), Outcome::Written);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), render(&corniche(false)));
    let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, [std::ffi::OsString::from(FILE_NAME)], "no temporary file left");
}

#[test]
fn readers_never_see_part_of_a_file() {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    let dir = runtime();
    let (dark, light) = (render(&corniche(true)), render(&corniche(false)));
    write_atomic(dir.path(), &dark).unwrap();
    let target = dir.path().join(FILE_NAME);
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let reads = std::sync::Arc::new(AtomicU32::new(0));
    let reader = {
        let (stop, reads, target, dark, light) = (stop.clone(), reads.clone(), target.clone(), dark.clone(), light.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let body = std::fs::read_to_string(&target).expect("the file is always in place");
                assert!(body == dark || body == light, "a reader saw part of a file: {} bytes", body.len());
                reads.fetch_add(1, Ordering::Relaxed);
            }
        })
    };
    // The reader is reading before the rewrites start…
    while reads.load(Ordering::Relaxed) == 0 && !reader.is_finished() {
        std::thread::yield_now();
    }
    // …and keeps reading while they run: at least 400 rewrites, and on
    // until 100 reads have overlapped them.
    let before = reads.load(Ordering::Relaxed);
    let mut rewrites = 0_u32;
    while rewrites < 400 || reads.load(Ordering::Relaxed) < before + 100 {
        // A reader that failed has stopped: report its failure at once.
        if reader.is_finished() {
            break;
        }
        write_atomic(dir.path(), if rewrites.is_multiple_of(2) { &light } else { &dark }).unwrap();
        rewrites += 1;
        assert!(rewrites < 1_000_000, "the reader stopped reading");
    }
    stop.store(true, Ordering::Relaxed);
    if let Err(panic) = reader.join() {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn a_symlink_or_folder_at_the_target_is_refused_and_left_alone() {
    let dir = runtime();
    let elsewhere = dir.path().join("elsewhere.toml");
    std::fs::write(&elsewhere, "personal").unwrap();
    let target = dir.path().join(FILE_NAME);
    symlink(&elsewhere, &target).unwrap();
    let mut publisher = Publisher::new(Some(dir.path().into()));
    assert!(publisher.publish(&corniche(true)).is_err());
    assert!(publisher.withdraw().is_err());
    assert!(std::fs::symlink_metadata(&target).unwrap().file_type().is_symlink(), "the link stays");
    assert_eq!(std::fs::read_link(&target).unwrap(), elsewhere);
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "personal", "nothing written through it");

    let dangling = runtime();
    symlink(dangling.path().join("missing"), dangling.path().join(FILE_NAME)).unwrap();
    assert!(Publisher::new(Some(dangling.path().into())).publish(&corniche(true)).is_err());
    assert!(!dangling.path().join("missing").exists());

    let folder = runtime();
    std::fs::create_dir(folder.path().join(FILE_NAME)).unwrap();
    assert!(Publisher::new(Some(folder.path().into())).publish(&corniche(true)).is_err());
    assert!(remove(folder.path()).is_err());
    assert!(folder.path().join(FILE_NAME).is_dir());
}

#[test]
fn unchanged_bytes_are_not_written_again() {
    let dir = runtime();
    let target = dir.path().join(FILE_NAME);
    let mut publisher = Publisher::new(Some(dir.path().into()));
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::Written);
    let inode = std::fs::metadata(&target).unwrap().ino();
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::Unchanged);
    assert_eq!(std::fs::metadata(&target).unwrap().ino(), inode, "the same file, not a new one");
    // A different palette is written.
    assert_eq!(publisher.publish(&corniche(false)).unwrap(), Outcome::Written);
    assert_ne!(std::fs::metadata(&target).unwrap().ino(), inode);
}

#[test]
fn a_new_shell_takes_the_file_over_even_with_the_same_bytes() {
    let dir = runtime();
    let target = dir.path().join(FILE_NAME);
    let mut earlier = Publisher::new(Some(dir.path().into()));
    assert_eq!(earlier.publish(&corniche(true)).unwrap(), Outcome::Written);
    let left = stamp(dir.path()).unwrap().unwrap();
    // The next shell writes its own file: the earlier shell's supervisor,
    // which removes only the file it saw that shell leave, keeps it.
    let mut next = Publisher::new(Some(dir.path().into()));
    assert_eq!(next.publish(&corniche(true)).unwrap(), Outcome::Written);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), render(&corniche(true)));
    assert_ne!(stamp(dir.path()).unwrap().unwrap(), left);
    assert_eq!(remove_if_unchanged(dir.path(), left).unwrap(), Outcome::Kept);
    assert!(target.is_file());
    assert_eq!(next.publish(&corniche(true)).unwrap(), Outcome::Unchanged, "then only changes are written");
}

#[test]
fn withdrawing_removes_the_file_and_the_next_publish_writes_it_again() {
    let dir = runtime();
    let target = dir.path().join(FILE_NAME);
    let mut publisher = Publisher::new(Some(dir.path().into()));
    publisher.publish(&corniche(true)).unwrap();
    assert!(target.is_file());
    assert_eq!(publisher.withdraw().unwrap(), Outcome::Removed);
    assert!(!target.exists());
    assert_eq!(publisher.withdraw().unwrap(), Outcome::Absent);
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::Written, "on again: written again");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), render(&corniche(true)));
}

#[test]
fn every_file_starts_with_the_version_and_name_lines() {
    assert_eq!(HEADER, format!("version = {VERSION}\nname = \"{NAME}\"\n"));
    for p in every_builtin() {
        assert!(render(&p).starts_with(HEADER));
    }
}

#[test]
fn only_mandaras_own_file_is_removed() {
    let dir = runtime();
    let target = dir.path().join(FILE_NAME);
    // Another program wrote the file since: it stays, byte for byte.
    for foreign in ["version = 1\nname = \"Another desktop\"\n\n[dark]\n", "version = 1\n", ""] {
        std::fs::write(&target, foreign).unwrap();
        assert!(remove(dir.path()).is_err(), "{foreign:?}");
        assert!(Publisher::new(Some(dir.path().into())).withdraw().is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), foreign);
    }
    // Mandara's file goes, even one an earlier run wrote.
    write_atomic(dir.path(), &render(&corniche(false))).unwrap();
    assert_eq!(remove(dir.path()).unwrap(), Outcome::Removed);
    assert!(!target.exists());
    assert_eq!(remove(dir.path()).unwrap(), Outcome::Absent);
}

#[test]
fn a_write_that_failed_after_the_rename_is_not_trusted() {
    let dir = runtime();
    let target = dir.path().join(FILE_NAME);
    let mut publisher = Publisher::new(Some(dir.path().into()));
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::Written);
    // The rename goes through, syncing the folder fails.
    FAIL_NEXT_FOLDER_SYNC.with(|fail| fail.set(true));
    assert!(publisher.publish(&corniche(false)).is_err_and(|e| !is_refusal(&e)));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), render(&corniche(false)), "the new bytes landed");
    // Back to the first palette: written again, not skipped as unchanged.
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::Written);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), render(&corniche(true)));
}

#[test]
fn the_same_palette_tried_again_is_written_and_synced_again() {
    let dir = runtime();
    let mut publisher = Publisher::new(Some(dir.path().into()));
    FAIL_NEXT_FOLDER_SYNC.with(|fail| fail.set(true));
    assert!(publisher.publish(&corniche(true)).is_err());
    // Tried again, the bytes are in place but the folder was never synced:
    // they are written and synced again (the sync fails again here).
    FAIL_NEXT_FOLDER_SYNC.with(|fail| fail.set(true));
    assert!(publisher.publish(&corniche(true)).is_err(), "written again, sync tried");
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::Written, "synced now");
    FAIL_NEXT_FOLDER_SYNC.with(|fail| fail.set(true));
    assert_eq!(publisher.publish(&corniche(true)).unwrap(), Outcome::Unchanged, "done: nothing more to write");
    FAIL_NEXT_FOLDER_SYNC.with(|fail| fail.set(false));
}

#[test]
fn a_runtime_folder_that_cannot_be_reached_is_a_failure_not_a_missing_folder() {
    let dir = runtime();
    // Missing, or not a folder: no runtime folder.
    let missing = dir.path().join("missing");
    assert_eq!(Publisher::new(Some(missing.clone())).publish(&corniche(true)).unwrap(), Outcome::NoRuntimeDir);
    assert_eq!(Publisher::new(Some(missing)).withdraw().unwrap(), Outcome::NoRuntimeDir);
    let plain = dir.path().join("plain");
    std::fs::write(&plain, "").unwrap();
    assert_eq!(Publisher::new(Some(plain.clone())).publish(&corniche(true)).unwrap(), Outcome::NoRuntimeDir);
    assert_eq!(Publisher::new(Some(plain.join("below"))).publish(&corniche(true)).unwrap(), Outcome::NoRuntimeDir);
    // A path that cannot be looked at (a loop of links here, whatever the
    // runner's privileges): an error, to be tried again.
    let looped = dir.path().join("looped");
    symlink(&looped, &looped).unwrap();
    assert!(Publisher::new(Some(looped.clone())).publish(&corniche(true)).is_err_and(|e| !is_refusal(&e)));
    assert!(Publisher::new(Some(looped)).withdraw().is_err_and(|e| !is_refusal(&e)));
}

#[test]
fn a_file_put_in_place_while_it_was_checked_is_not_removed() {
    let dir = runtime();
    let target = dir.path().join(FILE_NAME);
    write_atomic(dir.path(), &render(&corniche(true))).unwrap();
    // Another desktop renames its file over Mandara's between the header
    // check and the unlink.
    let theirs = "version = 1\nname = \"Another desktop\"\n";
    let staged = dir.path().join("theirs.toml");
    std::fs::write(&staged, theirs).unwrap();
    BEFORE_UNLINK.with(|hook| *hook.borrow_mut() = Some(Box::new(move |target: &Path| std::fs::rename(&staged, target).unwrap())));
    assert!(remove(dir.path()).is_err_and(|e| is_refusal(&e)));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), theirs, "theirs stays");
    // Without that, Mandara's own file goes.
    write_atomic(dir.path(), &render(&corniche(true))).unwrap();
    assert_eq!(remove(dir.path()).unwrap(), Outcome::Removed);
}

#[test]
fn an_oversized_body_is_refused() {
    let dir = runtime();
    assert!(write_atomic(dir.path(), &"#".repeat(MAX_BYTES + 1)).is_err_and(|e| is_refusal(&e)));
    assert!(!dir.path().join(FILE_NAME).exists());
}

#[test]
fn refusals_are_told_apart_from_failures() {
    let dir = runtime();
    let target = dir.path().join(FILE_NAME);
    std::fs::write(&target, "version = 1\nname = \"Another desktop\"\n").unwrap();
    assert!(remove(dir.path()).is_err_and(|e| is_refusal(&e)), "another desktop's file");
    std::fs::remove_file(&target).unwrap();
    symlink(dir.path().join("elsewhere"), &target).unwrap();
    assert!(write_atomic(dir.path(), "version = 1\n").is_err_and(|e| is_refusal(&e)), "a link");
    // The system's own errors are failures, even an InvalidInput.
    assert!(!is_refusal(&std::io::Error::from(std::io::ErrorKind::InvalidInput)));
    assert!(!is_refusal(&std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad argument")));
    assert!(!is_refusal(&std::io::Error::from_raw_os_error(libc::ENOSPC)));
}
