//! The font library in a running Mandara: installed fonts are usable at
//! once, removed ones let go of, and the fonts in use resolved again.
//!
//! The engine is `mandara_services::font_library`. Nothing here runs by
//! itself: [`reload`] follows an install or removal.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, Global, TextSystem};
use mandara_config::{ShellConfig, TypographyConfig};
use mandara_i18n::tk;
use mandara_services::font_library::Store;

use crate::fonts::Fonts;

/// Which typography settings a process draws with (Studio has its own
/// interface font).
pub type Settings = fn(&ShellConfig) -> std::borrow::Cow<'_, TypographyConfig>;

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

/// Runs blocking `work` on a thread of its own, which is gone again after
/// it, and answers with its result: the shared threads of the app are for
/// short work only. No answer comes when the thread can't be started.
pub fn on_thread<T: Send + 'static>(name: &str, work: impl FnOnce() -> T + Send + 'static) -> async_channel::Receiver<T> {
    let (tx, rx) = async_channel::bounded(1);
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(move || {
        let _ = tx.try_send(work());
    }) {
        tracing::warn!("{name}: {e}");
    }
    rx
}

type Look = Arc<dyn Fn() -> bool + Send + Sync>;
type Done = Box<dyn FnOnce(bool, &mut App)>;

/// Those who want the folder looked at. One look is under way at a time,
/// and one more serves everyone who asked since it began.
#[derive(Default)]
struct Looks {
    looking: bool,
    asked: Vec<Done>,
}

impl Global for Looks {}

/// Makes the fonts this process can draw with match the library's folder.
/// The files are read on a thread of their own; only when something changed
/// are the fonts resolved again and the windows drawn anew. `done` runs
/// either way, with whether something changed.
pub fn reload(settings: Settings, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut App) {
    let text = cx.text_system().clone();
    let look = move || {
        let store = Store::default();
        let since = READ.lock().unwrap_or_else(PoisonError::into_inner).replace(SystemTime::now());
        sync(&text, &store, &store.font_files(), since)
    };
    let changed = move |cx: &mut App| {
        let config = crate::state::config(cx).read(cx).snapshot();
        let settings = settings(&config);
        cx.set_global(Fonts::resolve(&settings, cx));
        cx.refresh_windows();
    };
    in_turn(Arc::new(look), changed, Box::new(done), cx);
}

/// Has `look` run once more after now, then `changed` if it says so, then
/// `done`.
fn in_turn(look: Look, changed: impl Fn(&mut App) + 'static, done: Done, cx: &mut App) {
    let looks = cx.default_global::<Looks>();
    looks.asked.push(done);
    if std::mem::replace(&mut looks.looking, true) {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            let asked = cx.update(|cx| {
                let looks = cx.default_global::<Looks>();
                looks.looking = !looks.asked.is_empty();
                std::mem::take(&mut looks.asked)
            });
            if asked.is_empty() {
                return;
            }
            let look = look.clone();
            let news = on_thread("mandara-fonts-sync", move || look()).recv().await.unwrap_or(false);
            cx.update(|cx| {
                if news {
                    changed(cx);
                }
                for done in asked {
                    done(news, cx);
                }
            });
        }
    })
    .detach();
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
    let mut out: Vec<&'static str> = roles(&config.typography)
        .into_iter()
        .filter(|(family, _)| names.iter().any(|name| name.eq_ignore_ascii_case(family.trim())))
        .map(|(_, role)| role)
        .collect();
    if config.typography.fallback_fonts.iter().any(|family| {
        let trimmed = family.trim();
        !trimmed.is_empty() && names.iter().any(|name| name.eq_ignore_ascii_case(trimmed))
    }) {
        out.push(tk("Fallback fonts"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However many ask while the folder is looked at, one more look serves
    /// them all, and it begins after they asked.
    #[test]
    fn looks_at_the_folder_are_shared_and_never_too_old() {
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cx = gpui::TestAppContext::single();
        cx.executor().allow_parking();
        let folder = Arc::new(AtomicUsize::new(0));
        let (looks, (begun, begins)) = (Arc::new(AtomicUsize::new(0)), std::sync::mpsc::channel());
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (seen, wait) = (Arc::new(Mutex::new(Vec::new())), Mutex::new(wait));
        let look: Look = Arc::new({
            let (folder, looks, seen) = (folder.clone(), looks.clone(), seen.clone());
            move || {
                looks.fetch_add(1, Ordering::SeqCst);
                seen.lock().unwrap().push(folder.load(Ordering::SeqCst));
                begun.send(()).unwrap();
                wait.lock().unwrap().recv().unwrap();
                true
            }
        });
        let (answered, changes) = (Rc::new(RefCell::new(Vec::new())), Rc::new(RefCell::new(0)));
        let ask = |who: usize| {
            let (answered, changes, looks) = (answered.clone(), changes.clone(), looks.clone());
            let done = Box::new(move |_, _: &mut App| answered.borrow_mut().push((who, looks.load(Ordering::SeqCst))));
            cx.update(|cx| in_turn(look.clone(), move |_| *changes.borrow_mut() += 1, done, cx));
        };
        let until = |count: usize| {
            let start = std::time::Instant::now();
            while answered.borrow().len() < count {
                assert!(start.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(1));
                cx.run_until_parked();
            }
        };
        ask(0);
        cx.run_until_parked();
        begins.recv().unwrap();
        folder.store(7, Ordering::SeqCst);
        for who in 1..50 {
            ask(who);
        }
        go.send(()).unwrap();
        until(1);
        go.send(()).unwrap();
        until(50);
        assert_eq!(*seen.lock().unwrap(), [0, 7]);
        assert_eq!(answered.borrow()[0], (0, 1));
        assert!(answered.borrow()[1..].iter().all(|(_, looks)| *looks == 2));
        assert_eq!(*changes.borrow(), 2);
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
