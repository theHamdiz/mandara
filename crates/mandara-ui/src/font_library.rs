//! The font library in a running Mandara: installed fonts are usable at
//! once, removed ones let go of, and the fonts in use resolved again.
//!
//! The engine is `mandara_services::font_library`. Nothing here runs by
//! itself: [`reload`] follows an install or removal.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, TextSystem};
use mandara_config::{ShellConfig, TypographyConfig};
use mandara_i18n::tk;
use mandara_services::font_library::Store;

use crate::fonts::Fonts;

/// Which typography settings a process draws with (Studio has its own
/// interface font).
pub type Settings = fn(&ShellConfig) -> &TypographyConfig;

/// When this process last read the fonts in the folder.
static READ: Mutex<Option<SystemTime>> = Mutex::new(None);
/// Files are stamped with a clock that lags this much at most.
const CLOCK_LAG: Duration = Duration::from_millis(20);

/// Notes that the fonts were read just now (the process begins).
pub(crate) fn begin() {
    *READ.lock().unwrap_or_else(PoisonError::into_inner) = Some(SystemTime::now());
}

/// Whether the file at `path` was put there, or written to, before `at`.
fn older(path: &Path, at: SystemTime) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| {
        let changed = UNIX_EPOCH + Duration::new(meta.ctime().max(0) as u64, meta.ctime_nsec().max(0) as u32);
        changed + CLOCK_LAG < at
    })
}

/// Makes the fonts `text` knows match the ones in `store`, and answers
/// whether anything changed. `since` is when they were last read.
fn sync(text: &TextSystem, store: &Store, files: &[PathBuf], since: Option<SystemTime>) -> bool {
    let sync = |dir: &Path, files: &[PathBuf]| text.sync_font_files(dir, files).unwrap_or(false);
    // Fonts found through a linked folder were read under its real path;
    // the library's own paths replace them.
    let real = std::fs::canonicalize(store.root()).ok().filter(|real| real != store.root());
    let moved = real.is_some_and(|real| sync(&real, &[]));
    // Fonts are known by their path: one put in place of another has to be
    // let go of first.
    let replaced = since.is_some_and(|since| {
        let kept: Vec<PathBuf> = files.iter().filter(|file| older(file, since)).cloned().collect();
        kept.len() < files.len() && sync(store.root(), &kept)
    });
    sync(store.root(), files) || replaced || moved
}

/// Makes the fonts this process can draw with match the library's folder.
/// The files are read on a background thread; only when something changed
/// are the fonts resolved again and the windows drawn anew. `done` runs
/// either way, with whether something changed.
pub fn reload(settings: Settings, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut App) {
    let text = cx.text_system().clone();
    let work = cx.background_executor().spawn(async move {
        let store = Store::default();
        in_turn(
            || {
                let since = READ.lock().unwrap_or_else(PoisonError::into_inner).replace(SystemTime::now());
                (store.font_files(), since)
            },
            |(files, since)| sync(&text, &store, &files, since),
        )
    });
    cx.spawn(async move |cx| {
        let changed = work.await;
        cx.update(|cx| {
            if changed {
                let config = crate::state::config(cx).read(cx).snapshot();
                let settings = settings(&config);
                cx.set_global(Fonts::resolve(settings, cx));
                crate::fonts::sync_fallbacks(&settings.arabic_font, cx);
                cx.refresh_windows();
            }
            done(changed, cx);
        });
    })
    .detach();
}

/// Looks at the folder and uses what was found as one step, so of two calls
/// at the same time the one that looked last also has the last word.
fn in_turn<T, R>(look: impl FnOnce() -> T, use_it: impl FnOnce(T) -> R) -> R {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    use_it(look())
}

/// The settings that name a family, with what each is for.
fn roles(t: &TypographyConfig) -> [(&str, &'static str); 10] {
    [
        (&t.ui_font, tk("Interface font")),
        (&t.display_font, tk("Display font")),
        (&t.arabic_font, tk("Arabic font")),
        (&t.mono_font, tk("Monospace font")),
        (&t.bar_font, tk("Bar")),
        (&t.panels_font, tk("Panels")),
        (&t.studio_font, tk("Studio")),
        (&t.widgets_font, tk("Desktop widgets")),
        (&t.lock_font, tk("Lock screen")),
        (&t.lock_clock_font, tk("Lock screen clock")),
    ]
}

/// What the families `names` are used for in Mandara's own settings.
pub fn uses(config: &ShellConfig, names: &[String]) -> Vec<&'static str> {
    roles(&config.typography).into_iter().filter(|(family, _)| names.iter().any(|name| name.eq_ignore_ascii_case(family.trim()))).map(|(_, role)| role).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_look_at_the_folder_wins() {
        use std::sync::mpsc::channel;
        use std::time::Duration;
        let used = std::sync::Mutex::new(Vec::new());
        let (looking, looks) = channel();
        std::thread::scope(|threads| {
            threads.spawn(|| {
                in_turn(
                    || {
                        looking.send(()).unwrap();
                        std::thread::sleep(Duration::from_millis(100));
                        "before"
                    },
                    |found| used.lock().unwrap().push(found),
                );
            });
            looks.recv().unwrap();
            in_turn(|| "after", |found| used.lock().unwrap().push(found));
        });
        assert_eq!(*used.lock().unwrap(), ["before", "after"]);
    }

    /// Another font put in place of one, under the same name, is used at
    /// once; fonts nobody touched are left alone.
    #[test]
    fn a_font_replaced_in_place_is_read_again() {
        const FONT: &[u8] = include_bytes!("../../../vendor/gpui_wgpu/test_data/NotoSansDevanagari-Regular.ttf");
        let (noto, nota) = (utf16("Noto"), utf16("Nota"));
        let other: Vec<u8> = {
            let mut bytes = FONT.to_vec();
            for at in 0..bytes.len() - noto.len() {
                if bytes[at..].starts_with(&noto) {
                    bytes[at..at + noto.len()].copy_from_slice(&nota);
                }
            }
            bytes
        };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("library"));
        let file = store.root().join("mine/font.ttf");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, FONT).unwrap();
        let text = TextSystem::new(std::sync::Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts("none")));
        let has = |name: &str| text.all_font_names().iter().any(|n| n.starts_with(name));
        assert!(sync(&text, &store, &store.font_files(), None));
        assert!(has("Noto") && !has("Nota"));
        std::thread::sleep(CLOCK_LAG * 2);
        let read = SystemTime::now();
        assert!(!sync(&text, &store, &store.font_files(), Some(read)), "nothing changed");
        // The way a file manager replaces a file.
        let new = dir.path().join("new.ttf");
        std::fs::write(&new, other).unwrap();
        std::fs::rename(&new, &file).unwrap();
        assert!(sync(&text, &store, &store.font_files(), Some(read)));
        assert!(has("Nota") && !has("Noto"));
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_be_bytes).collect()
    }

    #[test]
    fn a_family_in_use_is_named_by_its_roles() {
        let mut config = ShellConfig::default();
        config.typography.ui_font = "Cairo".into();
        config.typography.lock_font = " cairo ".into();
        assert_eq!(uses(&config, &["CAIRO".into()]), ["Interface font", "Lock screen"]);
        assert!(uses(&config, &["Amiri".into(), String::new()]).iter().all(|role| !["Interface font", "Lock screen"].contains(role)));
        // Unset roles follow another font; an empty name isn't a use.
        assert!(uses(&ShellConfig::default(), &["Amiri".into()]).is_empty());
    }
}
