//! The font library in a running Mandara: installed fonts are usable at
//! once, removed ones let go of, and the fonts in use resolved again.
//!
//! The engine is `mandara_services::font_library`. Nothing here runs by
//! itself: [`reload`] follows an install or removal.

use gpui::App;
use mandara_config::{ShellConfig, TypographyConfig};
use mandara_i18n::tk;
use mandara_services::font_library::Store;

use crate::fonts::Fonts;

/// Which typography settings a process draws with (Studio has its own
/// interface font).
pub type Settings = fn(&ShellConfig) -> &TypographyConfig;

/// Makes the fonts this process can draw with match the library's folder.
/// The files are read on a background thread; only when something changed
/// are the fonts resolved again and the windows drawn anew. `done` runs
/// either way, with whether something changed.
pub fn reload(settings: Settings, done: impl FnOnce(bool, &mut App) + 'static, cx: &mut App) {
    let text = cx.text_system().clone();
    let work = cx.background_executor().spawn(async move {
        let store = Store::default();
        in_turn(
            || store.font_files(),
            |files| {
                // Fonts found through a linked folder were read under its
                // real path; the library's own paths replace them.
                let real = std::fs::canonicalize(store.root()).ok().filter(|real| real != store.root());
                let moved = real.is_some_and(|real| text.sync_font_files(&real, &[]).unwrap_or(false));
                text.sync_font_files(store.root(), &files).unwrap_or(false) || moved
            },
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
