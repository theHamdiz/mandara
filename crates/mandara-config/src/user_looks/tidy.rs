//! Plain names again for the copies of copies earlier versions made.
//!
//! Up to 0.69 a change to one of your own Looks, made after Studio was
//! closed and opened again (or before a switch from the command line),
//! went into a new Look named after it: "Harbor · Custom", then "Harbor ·
//! Custom · Custom", and so on, their files alike. A change now stays in
//! the Look ([`super::keep_changes_in`]), and [`tidy_in`] puts the names
//! right once ([`DONE_FILE`]), when the shell first starts:
//!
//! * "Harbor · Custom · Custom" becomes "Harbor 2" (the next free number,
//!   the oldest copy first, so the highest is the latest); a copy of a
//!   built-in Look keeps its one "· Custom". The file is named to match.
//! * Two that hold exactly the same become one. Any difference keeps both.
//! * A name you gave stays.
//! * Every file it touches is first copied to `looks/before-cleanup/`. One
//!   that changes meanwhile (an open Studio saves into it) stays, and the
//!   next start sees to it.
//! * [`RENAMED_FILE`] remembers each old id, so the active Look, a saved
//!   profile or a command that names one still finds it
//!   ([`current_id_in`]).

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context as _, Result};

use super::{MAX_FILE_BYTES, MAX_NAME_CHARS, UserLook, arranged_rtl, parse_arranged, same_delta, save_in, taken_ids_in, unique_id};
use crate::looks;

/// In the folder of your Looks: "old id" → "id it has now" (TOML).
const RENAMED_FILE: &str = ".renamed";
/// In the folder of your Looks: the files as they were.
const BACKUP_DIR: &str = "before-cleanup";
/// In the folder of your Looks: the names were put right, so whatever a Look
/// is called from now on is a name you gave it.
const DONE_FILE: &str = ".tidied";
/// Most of [`RENAMED_FILE`] that is read.
const RENAMED_MAX_BYTES: u64 = 64 * 1024;
const SEPARATOR: &str = " · ";
const CUSTOM: &str = "Custom";

/// A Look's name without the "· Custom" endings, and each ending's number
/// (1 when it has none), the first one first.
fn endings(name: &str) -> (String, Vec<u32>) {
    let full = name.chars().count() + SEPARATOR.chars().count() > MAX_NAME_CHARS;
    let mut parts: Vec<&str> = name.trim_end_matches([' ', '·']).split(SEPARATOR).collect();
    let number = |part: &str| match part.strip_prefix(CUSTOM)? {
        "" => Some(1),
        rest => rest.strip_prefix(' ')?.parse::<u32>().ok(),
    };
    let mut numbers = Vec::new();
    // The longest names were cut, so their last ending may be a piece of one.
    if full && parts.len() > 2 && parts.last().is_some_and(|p| *p != CUSTOM && CUSTOM.starts_with(p)) {
        parts.pop();
        numbers.push(1);
    }
    while parts.len() > 1 {
        let Some(n) = parts.last().and_then(|p| number(p)) else { break };
        parts.pop();
        numbers.push(n);
    }
    numbers.reverse();
    (parts.join(SEPARATOR), numbers)
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Whether the two hold exactly the same.
fn same_look(a: &UserLook, b: &UserLook) -> bool {
    a.parent == b.parent && a.author == b.author && a.wallpaper_colors == b.wallpaper_colors && same_delta(&a.delta(), &b.delta())
}

fn renamed_in(dir: &Path) -> BTreeMap<String, String> {
    crate::store::read_to_string_capped(&dir.join(RENAMED_FILE), RENAMED_MAX_BYTES)
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

/// The id the Look `id` has now, when it was renamed since.
pub(super) fn current_id_in(dir: &Path, id: &str) -> Option<String> {
    renamed_in(dir).remove(id)
}

/// Every id a Look had before.
pub(super) fn old_ids_in(dir: &Path) -> impl Iterator<Item = String> {
    renamed_in(dir).into_keys()
}

/// Every Look in `dir` with its file's text, by name: all of them, not only
/// the first [`super::MAX_LOOKS`] a gallery shows. A file that is no Look is
/// left out; one that can't be read now is an error, as it may be a copy.
fn read_all(dir: &Path) -> Result<Vec<(UserLook, String)>> {
    let reading = || format!("reading {}", dir.display());
    let entries = match std::fs::read_dir(dir) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(reading)?,
    };
    let mut all = Vec::new();
    for entry in entries {
        let path = entry.with_context(reading)?.path();
        if path.extension().is_none_or(|x| x != "toml") || !path.is_file() {
            continue;
        }
        let text = match crate::store::read_to_string_capped(&path, MAX_FILE_BYTES as u64) {
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => continue,
            text => text.with_context(|| format!("reading {}", path.display()))?,
        };
        if let Ok(look) = parse_arranged(&text, || arranged_rtl(dir))
            && path.file_stem().is_some_and(|stem| stem == look.id.as_str())
        {
            all.push((look, text));
        }
    }
    all.sort_by_key(|(look, _)| look.name.to_lowercase());
    Ok(all)
}

/// Keeps `text`, the file of `id`, in [`BACKUP_DIR`].
fn back_up(dir: &Path, id: &str, text: &str) -> Result<()> {
    let to = dir.join(BACKUP_DIR).join(format!("{id}.toml"));
    if to.exists() {
        return Ok(());
    }
    crate::write_atomic(&to, text.as_bytes())
}

/// Takes the file of `id` away if it still holds `text`. It is moved aside
/// first and read there, so what another program saves into it at any moment
/// stays. Returns whether the file is gone.
fn take_away(dir: &Path, id: &str, text: &str) -> Result<bool> {
    let from = dir.join(format!("{id}.toml"));
    let aside = dir.join(BACKUP_DIR).join(format!("{id}.moved"));
    std::fs::rename(&from, &aside).with_context(|| format!("moving {}", from.display()))?;
    if std::fs::read(&aside).is_ok_and(|now| now == text.as_bytes()) {
        std::fs::remove_file(&aside).with_context(|| format!("removing {}", aside.display()))?;
        return Ok(!from.exists());
    }
    // Back where it was, unless a yet newer one is there already.
    match std::fs::hard_link(&aside, &from) {
        Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => {
            std::fs::rename(&aside, &from).with_context(|| format!("moving {} back", from.display()))?;
        }
        _ => std::fs::remove_file(&aside).with_context(|| format!("removing {}", aside.display()))?,
    }
    Ok(false)
}

/// Gives the nested copies in `dir` plain names (see the module docs).
/// Returns each id that changed with its new one. Runs once: later starts
/// only see that it was done.
pub fn tidy_in(dir: &Path) -> Result<Vec<(String, String)>> {
    let done = dir.join(DONE_FILE);
    if done.exists() {
        return Ok(Vec::new());
    }
    let (moved, complete) = name_plainly(dir)?;
    if !complete {
        return Ok(moved);
    }
    // A folder that can't be written (a managed one) just gets another look
    // at the next start.
    if let Err(err) = crate::write_atomic(&done, b"") {
        tracing::debug!("looks: {} wasn't written: {err:#}", done.display());
    }
    Ok(moved)
}

/// Whether the file of `look` was named after a copy: "sea-custom", also
/// when the Look was renamed since, or the name's beginning when it was too
/// long to hold its ending.
fn named_as_copy(look: &UserLook) -> bool {
    let number = |rest: &str| rest.is_empty() || rest.strip_prefix('-').is_some_and(|n| n.parse::<u32>().is_ok());
    look.id.contains("-custom") || (!endings(&look.name).1.is_empty() && look.id.strip_prefix(&unique_id(&look.name, &[])).is_some_and(number))
}

/// The ids that changed, and whether every copy was seen to.
fn name_plainly(dir: &Path) -> Result<(Vec<(String, String)>, bool)> {
    let mut texts = BTreeMap::new();
    let all: Vec<UserLook> = read_all(dir)?
        .into_iter()
        .map(|(look, text)| {
            if named_as_copy(&look) {
                texts.insert(look.id.clone(), text);
            }
            look
        })
        .collect();
    if texts.is_empty() {
        return Ok((Vec::new(), true));
    }
    let named: Vec<(UserLook, String, Vec<u32>)> = all
        .into_iter()
        .map(|look| {
            let (base, numbers) = endings(&look.name);
            (look, base, numbers)
        })
        .collect();
    // Written down by a cleanup that was stopped halfway: it had chosen the
    // copies, and the plain Looks they lead to are its own, not yours.
    let mut renamed = renamed_in(dir);
    let yours = |base: &str| {
        let own = |id: &String| renamed.values().any(|now| now == id);
        named.iter().any(|(look, _, numbers)| numbers.is_empty() && same_name(&look.name, base) && !own(&look.id))
    };
    let builtin = |base: &str| looks::LOOKS.iter().any(|l| same_name(l.name, base));
    let nested = |(look, base, numbers): &(UserLook, String, Vec<u32>)| {
        texts.contains_key(&look.id) && (renamed.contains_key(&look.id) || numbers.len() > 1 || (numbers.len() == 1 && !builtin(base) && yours(base)) || look.id.contains("-custom-custom"))
    };
    let (mut todo, settled): (Vec<_>, Vec<_>) = named.iter().cloned().partition(|entry| nested(entry));
    if todo.is_empty() {
        return Ok((Vec::new(), true));
    }
    todo.sort_by(|a, b| (a.2.len(), &a.2, &a.0.created).cmp(&(b.2.len(), &b.2, &b.0.created)));
    let mut settled: Vec<(UserLook, String)> = settled.into_iter().map(|(look, base, _)| (look, base)).collect();
    // The names you gave are taken before any copy gets one.
    let kept_names: Vec<String> = todo.iter().filter(|(_, _, numbers)| numbers.is_empty()).map(|(look, ..)| look.name.clone()).collect();
    let mut ids = taken_ids_in(dir);
    let (mut moved, mut plain_looks) = (Vec::new(), Vec::new());
    for (old, base, numbers) in todo {
        let text = texts.get(&old.id).with_context(|| format!("{} isn't a copy's id", old.id))?;
        back_up(dir, &old.id, text)?;
        let twin = settled.iter().find(|(look, family)| {
            let already = renamed.get(&old.id) == Some(&look.id);
            (already || (!numbers.is_empty() && same_name(family, &base))) && same_look(look, &old)
        });
        if let Some((twin, _)) = twin {
            moved.push((old.id.clone(), twin.id.clone()));
            continue;
        }
        let mut look = old.clone();
        if !numbers.is_empty() {
            let taken = |name: &str| settled.iter().any(|(l, _)| same_name(&l.name, name)) || kept_names.iter().any(|n| same_name(n, name)) || builtin(name);
            let plain = if builtin(&base) { format!("{base}{SEPARATOR}{CUSTOM}") } else { base.clone() };
            look.name = std::iter::once(plain.clone()).chain((2..).map(|n| format!("{plain} {n}"))).find(|name| !taken(name)).unwrap_or(plain);
        }
        ids.retain(|id| *id != old.id);
        look.id = unique_id(&look.name, &ids);
        // The old file stays until the end, so its name isn't free yet.
        ids.extend([old.id.clone(), look.id.clone()]);
        if look.id != old.id {
            moved.push((old.id, look.id.clone()));
        }
        plain_looks.push(look.clone());
        settled.push((look, base));
    }
    // First where each goes, then the new files, and only then do the old
    // ones go: a stop in between loses none, and the next start finishes
    // the job with the same names.
    for (old, new) in &moved {
        renamed.values_mut().filter(|now| *now == old).for_each(|now| now.clone_from(new));
        renamed.insert(old.clone(), new.clone());
    }
    renamed.retain(|old, new| old != new);
    crate::write_atomic(&dir.join(RENAMED_FILE), toml::to_string(&renamed).context("writing the renamed looks")?.as_bytes())?;
    for look in &plain_looks {
        save_in(dir, look)?;
    }
    let mut complete = true;
    for (old, _) in &moved {
        if !take_away(dir, old, &texts[old])? {
            tracing::info!("looks: {old} changed while it was given a plain name; it stays until the next start");
            complete = false;
        }
    }
    Ok((moved, complete))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ShellConfig;
    use crate::looks::LookOptions;
    use crate::user_looks::{MAX_LOOKS, delete_in, delta_over, export_text_in, find_in, list_in, rename_in};

    fn look(name: &str, id: &str, parent: &str, radius: f32) -> UserLook {
        let parent = looks::find(parent).unwrap();
        let mut c = parent.apply(&ShellConfig::default(), LookOptions::default());
        c.style.radius_scale = radius;
        let mut look = UserLook::child(parent, delta_over(parent, &c), &[], "2026-12-28");
        (look.name, look.id) = (name.into(), id.into());
        look
    }

    #[test]
    fn endings_come_off_a_name() {
        let of = |name: &str| endings(name);
        assert_eq!(of("Harbor"), ("Harbor".into(), vec![]));
        assert_eq!(of("Custom"), ("Custom".into(), vec![]));
        assert_eq!(of("Harbor · Custom"), ("Harbor".into(), vec![1]));
        assert_eq!(of("Harbor · Custom 2 · Custom"), ("Harbor".into(), vec![2, 1]));
        assert_eq!(of("Sea · Side"), ("Sea · Side".into(), vec![]));
        assert_eq!(of("Sea · Customs"), ("Sea · Customs".into(), vec![]));
        // Names were cut at their longest, also in the middle of an ending.
        for pad in 0..9 {
            let base = format!("Evening{}", "x".repeat(pad));
            let name: String = format!("{base}{}", " · Custom".repeat(12)).chars().take(MAX_NAME_CHARS).collect();
            assert_eq!(endings(&name).0, base, "{name}");
        }
    }

    /// The copies one Look grew, as a real folder held them.
    #[test]
    fn nested_copies_get_plain_names_and_nothing_is_lost() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let files = [
            look("Harbor", "corniche-dusk-custom", "corniche-dusk", 0.5),
            look("Harbor · Custom", "harbor-custom", "corniche-dusk", 0.6),
            look("Harbor · Custom · Custom", "harbor-custom-custom", "corniche-dusk", 0.7),
            // Holds the same as the one before it.
            look("Harbor · Custom · Custom · Custom", "harbor-custom-custom-custom", "corniche-dusk", 0.7),
            look("Harbor · Custom · Custom · Custom · Custom", "harbor-custom-custom-custom-custom", "corniche-dusk", 0.8),
            look("Garden", "garden-custom-custom", "raml-line", 0.9),
            look("Phosphor · Custom", "phosphor-custom", "phosphor", 0.4),
            look("Zen · Custom · Custom", "zen-custom-custom", "zen", 0.4),
            look("Mine · Custom", "mine-custom", "zen", 0.3),
        ];
        for f in &files {
            save_in(dir, f).unwrap();
        }
        let before = std::fs::read(dir.join("harbor-custom.toml")).unwrap();
        tidy_in(dir).unwrap();
        let names: Vec<(String, String)> = list_in(dir).into_iter().map(|l| (l.name, l.id)).collect();
        let expected = [
            ("Garden", "garden"),
            ("Harbor", "corniche-dusk-custom"),
            ("Harbor 2", "harbor-2"),
            ("Harbor 3", "harbor-3"),
            ("Harbor 4", "harbor-4"),
            // Named by you: only one ending, and no Look "Mine" it copies.
            ("Mine · Custom", "mine-custom"),
            ("Phosphor · Custom", "phosphor-custom"),
            ("Zen · Custom", "zen-custom"),
        ];
        assert_eq!(names, expected.map(|(n, i)| (n.to_string(), i.to_string())));
        // Each old id leads to the Look that holds the same.
        for old in &files {
            let now = current_id_in(dir, &old.id).unwrap_or_else(|| old.id.clone());
            let now = find_in(dir, &now).unwrap_or_else(|| panic!("{} is lost", old.id));
            assert!(same_look(&now, old), "{} is not {}", now.id, old.id);
        }
        assert_eq!(std::fs::read(dir.join(BACKUP_DIR).join("harbor-custom.toml")).unwrap(), before);
        // Once is enough.
        assert_eq!(tidy_in(dir).unwrap(), Vec::new());
    }

    /// Stopped at any point (here: the old files are back beside the new
    /// ones, some or all of them): the next start ends with the same Looks.
    #[test]
    fn a_cleanup_that_was_stopped_is_finished() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let olds = [
            look("Evening", "evening", "zen", 0.6),
            look("Evening · Custom", "evening-custom", "zen", 0.7),
            look("Evening · Custom · Custom", "evening-custom-custom", "zen", 0.8),
        ];
        olds.iter().for_each(|l| drop(save_in(dir, l).unwrap()));
        let moved = tidy_in(dir).unwrap();
        assert_eq!(moved.len(), 2);
        let names = || list_in(dir).into_iter().map(|l| (l.name.clone(), l.id.clone(), l.to_text().unwrap())).collect::<Vec<_>>();
        let finished = names();
        assert_eq!(finished.iter().map(|(name, ..)| name.as_str()).collect::<Vec<_>>(), ["Evening", "Evening 2", "Evening 3"]);
        for back in [&olds[1..2], &olds[2..], &olds[1..]] {
            for gone in ["", "evening-3"] {
                std::fs::remove_file(dir.join(DONE_FILE)).unwrap();
                back.iter().for_each(|l| drop(save_in(dir, l).unwrap()));
                // The new file of the last one wasn't written yet.
                if back.last().unwrap().id == "evening-custom-custom" && !gone.is_empty() {
                    delete_in(dir, gone).unwrap();
                }
                tidy_in(dir).unwrap();
                assert_eq!(names(), finished);
            }
        }
    }

    /// The plain copy it wrote isn't taken for a Look you named, which would
    /// make a copy of the one it left alone.
    #[test]
    fn a_stopped_cleanup_ends_as_one_that_was_not() {
        let olds = [look("Mine · Custom", "mine-custom", "zen", 0.6), look("Mine · Custom · Custom", "mine-custom-custom", "zen", 0.7)];
        // One that holds the same as the Look you named joins it.
        let same = [look("Mine", "mine", "zen", 0.6), olds[0].clone(), olds[1].clone()];
        for (files, expected) in [(&olds[..], &["mine", "mine-custom"][..]), (&same[..], &["mine", "mine-2"])] {
            let root = tempfile::tempdir().unwrap();
            let dir = root.path();
            files.iter().for_each(|l| drop(save_in(dir, l).unwrap()));
            tidy_in(dir).unwrap();
            let ids = || list_in(dir).into_iter().map(|l| (l.id, l.name)).collect::<Vec<_>>();
            let finished = ids();
            assert_eq!(finished.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), expected);
            std::fs::remove_file(dir.join(DONE_FILE)).unwrap();
            for old in &olds {
                if !dir.join(format!("{}.toml", old.id)).exists() {
                    save_in(dir, old).unwrap();
                }
            }
            tidy_in(dir).unwrap();
            assert_eq!(ids(), finished);
        }
    }

    /// A long name leaves no room for "-custom" in the file's name.
    #[test]
    fn copies_with_a_long_name_are_found() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let base = "Evening".repeat(6) + "ab";
        let mut ids: Vec<String> = Vec::new();
        for (n, ending) in ["", " · Custom", " · Custom · Custom"].into_iter().enumerate() {
            let name = format!("{base}{ending}");
            let id = unique_id(&name, &ids);
            assert!(!id.contains("-custom"), "{id}");
            save_in(dir, &look(&name, &id, "zen", 0.5 + n as f32 / 10.0)).unwrap();
            ids.push(id);
        }
        tidy_in(dir).unwrap();
        let names: Vec<String> = list_in(dir).into_iter().map(|l| l.name).collect();
        assert_eq!(names, [base.clone(), format!("{base} 2"), format!("{base} 3")]);
        // One you called so yourself keeps its name.
        let other = tempfile::tempdir().unwrap();
        save_in(other.path(), &look("Sea", "sea", "zen", 0.5)).unwrap();
        save_in(other.path(), &look("Sea · Custom", "my-evening", "zen", 0.6)).unwrap();
        assert_eq!(tidy_in(other.path()).unwrap(), Vec::new());
    }

    /// The same for a copy you had named yourself.
    #[test]
    fn a_stopped_cleanup_knows_the_look_you_named() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let garden = look("Garden", "garden-custom-custom", "zen", 0.6);
        save_in(dir, &garden).unwrap();
        tidy_in(dir).unwrap();
        // Stopped after the new file, before the old one went.
        std::fs::remove_file(dir.join(DONE_FILE)).unwrap();
        save_in(dir, &garden).unwrap();
        tidy_in(dir).unwrap();
        assert_eq!(list_in(dir).iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["garden"]);
        assert_eq!(current_id_in(dir, &garden.id).as_deref(), Some("garden"));
    }

    /// Every look command and a profile know a Look by its id before, and no
    /// new Look gets that id.
    #[test]
    fn an_old_id_stays_with_its_look() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        for (name, id, radius) in [("Sea", "sea", 0.5), ("Sea · Custom", "sea-custom", 0.6)] {
            save_in(dir, &look(name, id, "zen", radius)).unwrap();
        }
        assert_eq!(tidy_in(dir).unwrap(), [("sea-custom".to_string(), "sea-2".to_string())]);
        assert_eq!(find_in(dir, "sea-custom").unwrap().id, "sea-2");
        assert!(export_text_in(dir, "sea-custom", "").unwrap().contains("sea-2"));
        assert_eq!(rename_in(dir, "sea-custom", "Shore").unwrap().id, "sea-2");
        assert_eq!(unique_id("Sea · Custom", &taken_ids_in(dir)), "sea-custom-2");
        delete_in(dir, "sea-2").unwrap();
        assert!(find_in(dir, "sea-custom").is_none());
        assert_eq!(unique_id("Sea · Custom", &taken_ids_in(dir)), "sea-custom-2");
    }

    #[test]
    fn more_looks_than_a_gallery_shows_are_all_named() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let mine = look("Dune", "dune", "zen", 0.5);
        for n in 0..=MAX_LOOKS {
            save_in(dir, &UserLook { name: format!("Dune {n}"), id: format!("dune-{n}"), ..mine.clone() }).unwrap();
        }
        save_in(dir, &mine).unwrap();
        save_in(dir, &look("Dune · Custom · Custom", "dune-custom-custom", "zen", 0.7)).unwrap();
        assert_eq!(tidy_in(dir).unwrap().len(), 1);
        assert!(!dir.join("dune-custom-custom.toml").exists());
    }

    /// An open Studio saves into a copy while it is being renamed.
    #[test]
    fn a_change_made_meanwhile_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        std::fs::create_dir(dir.join(BACKUP_DIR)).unwrap();
        let old = look("Sea · Custom", "sea-custom", "zen", 0.5);
        save_in(dir, &old).unwrap();
        let read = std::fs::read_to_string(dir.join("sea-custom.toml")).unwrap();
        let changed = look("Sea · Custom", "sea-custom", "zen", 0.9);
        save_in(dir, &changed).unwrap();
        assert!(!take_away(dir, "sea-custom", &read).unwrap());
        assert_eq!(find_in(dir, "sea-custom"), Some(changed.clone()));
        let read = std::fs::read_to_string(dir.join("sea-custom.toml")).unwrap();
        assert!(take_away(dir, "sea-custom", &read).unwrap());
        assert_eq!(std::fs::read_dir(dir.join(BACKUP_DIR)).unwrap().count(), 0, "nothing is left aside");
        // The next start gives the changed one a name of its own.
        save_in(dir, &look("Sea", "sea", "zen", 0.4)).unwrap();
        crate::write_atomic(&dir.join(RENAMED_FILE), b"sea-custom = \"sea-2\"\n").unwrap();
        save_in(dir, &UserLook { name: "Sea 2".into(), id: "sea-2".into(), ..old }).unwrap();
        save_in(dir, &changed).unwrap();
        tidy_in(dir).unwrap();
        assert_eq!(list_in(dir).iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Sea", "Sea 2", "Sea 3"]);
        assert!(same_look(&find_in(dir, "sea-custom").unwrap(), &changed));
    }

    /// Afterwards the names are yours, whatever they are.
    #[test]
    fn a_name_you_give_later_stays() {
        let root = tempfile::tempdir().unwrap();
        let dir = &root.path().join("looks");
        assert_eq!(tidy_in(dir).unwrap(), Vec::new());
        save_in(dir, &look("Harbor", "harbor", "zen", 0.5)).unwrap();
        save_in(dir, &look("Harbor · Custom", "harbor-custom", "zen", 0.6)).unwrap();
        assert_eq!(tidy_in(dir).unwrap(), Vec::new());
        assert_eq!(list_in(dir).len(), 2);
        assert_eq!(list_in(dir)[1].name, "Harbor · Custom");
    }

    #[test]
    fn a_folder_without_copies_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        save_in(root.path(), &look("Zen · Custom", "zen-custom", "zen", 0.7)).unwrap();
        assert_eq!(tidy_in(root.path()).unwrap(), Vec::new());
        assert!(!root.path().join(BACKUP_DIR).exists() && !root.path().join(RENAMED_FILE).exists());
    }
}
