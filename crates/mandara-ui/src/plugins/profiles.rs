//! Profiles & backups: a first-party plugin, on by default. It owns Studio
//! → Profiles & Backups (recent changes with Undo, saved profiles, export
//! and import, page resets and the support report) and the `profile
//! list|save|apply|delete` commands.
//!
//! The bar item opens a menu of the saved profiles. Switched off or removed, `profile …`
//! is refused, Studio stops keeping its list of recent changes and lets go
//! of the settings copies it held for Undo, and the page offers the plugin.
//! Saved profiles stay on disk. Recovery never depends on the plugin:
//! "Reset a page" stays on the page under the offer, and `config
//! export|import|reset` belong to the core, so settings can always be backed
//! up and put back from a terminal.

// Rules for AI agents, and for people, who change this plugin. Each is a
// mistake that was made and fixed in Mandara's plugins; see "Rules for plugin
// code" in docs/performance.md. Do not remove or shorten this block.
//
// 1. Redraw only for what is shown. Use `model_view`, or `domain_view` with
//    exactly the domains read here, plus `follow` / `follow_with` for other
//    entities. Add no view that redraws on every change in the shell.
// 2. Never call `cx.refresh_windows()` or `window.refresh()` for one view:
//    notify that view alone, and only when something visible changed.
// 3. Per frame, never copy settings, state or lists, and never parse, sort or
//    format again: borrow, or keep the result by the key that changes it.
// 4. Never redraw a whole view to move a small part: use `paint_live`. Use
//    `redraw_in` only for the next visible step, never a new timer per frame.
// 5. Nothing goes on unseen: timers, polls, threads, sound taps and decoded
//    pictures end with the panel, the plugin, the lock screen or dark screens.
// 6. Files, processes, the network and parsing stay off the UI thread, and
//    read no more than is shown.
// 7. Measure release builds before and after. Never give up speed for memory,
//    never lose an update, and add no other memory allocator.

use std::rc::Rc;

use gpui::{
    AnyElement, App, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Styled, Window, div, px,
};
use mandara_config::PluginsConfig;
use mandara_config::bar_menu::{BarMenuItem, BarMenuItemId};
use mandara_i18n::{t, tk};
use mandara_plugins::{PluginInstance, PluginManifest, PluginRegistry, Zone};
use mandara_theme::MandaraPalette;

use super::model_view;
use crate::bidi::Bidi as _;
use crate::fonts::tabular_nums;
use crate::icons::icon;

pub const ID: &str = "profiles";

/// Chip icon size.
const ICON_PX: f32 = 14.0;
/// Gap between the icon and the preset name.
const GAP_PX: f32 = 6.0;
/// Label size.
const LABEL_PX: f32 = 12.0;

fn profile_names() -> Vec<String> {
    thread_local! {
        static CACHE: std::cell::RefCell<(Option<std::time::SystemTime>, Vec<String>)> = const { std::cell::RefCell::new((None, Vec::new())) };
    }
    let dir = mandara_config::profiles::profiles_dir();
    let stamp = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
    CACHE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.0 != stamp {
            slot.1 = mandara_config::profiles::list()
                .into_iter()
                .map(|p| p.name)
                .collect();
            slot.0 = stamp;
        }
        slot.1.clone()
    })
}

/// The profile applied last, wherever it was applied: the chip's label. Read
/// again only when the settings have changed, not for each frame.
fn applied(cx: &App) -> Option<String> {
    thread_local! {
        static LAST: std::cell::RefCell<(std::sync::Weak<mandara_config::ShellConfig>, Option<String>)> = const { std::cell::RefCell::new((std::sync::Weak::new(), None)) };
    }
    let now = std::sync::Arc::downgrade(&crate::state::config(cx).read(cx).snapshot());
    LAST.with(|last| {
        let mut last = last.borrow_mut();
        if !last.0.ptr_eq(&now) {
            *last = (now, mandara_config::profiles::applied());
        }
        last.1.clone()
    })
}

fn view(p: &MandaraPalette, _window: &mut Window, cx: &mut App) -> AnyElement {
    let label = applied(cx).unwrap_or_else(|| t("Presets").to_string());
    div()
        .id("profiles-bar")
        .row()
        .items_center()
        .gap(px(GAP_PX))
        .font_features(tabular_nums())
        .child(icon("layers", ICON_PX, p.on_surface))
        .child(
            div()
                .text_size(px(LABEL_PX))
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
        .into_any_element()
}

/// The menu a click opens: every saved profile, then the page that saves
/// and edits them.
fn menu_rows(names: Vec<String>) -> Vec<BarMenuItem> {
    let page = BarMenuItem {
        icon: "sliders".into(),
        ..BarMenuItem::builtin(BarMenuItemId::Profiles)
    };
    names
        .into_iter()
        .map(|profile| BarMenuItem {
            profile,
            ..BarMenuItem::builtin(BarMenuItemId::Profiles)
        })
        .chain([page])
        .collect()
}

/// Applies the saved profile `name` to the settings.
pub(crate) fn apply(name: &str, cx: &mut App) {
    let Some(profile) = mandara_config::profiles::find(name) else {
        return;
    };
    let cfg = crate::state::config(cx).read(cx).snapshot();
    if let Ok(next) = mandara_config::profiles::apply(&cfg, &profile) {
        mandara_config::profiles::note_applied(&profile.name);
        crate::state::update_config(cx, |c| *c = next);
    }
}

pub fn register(r: &mut PluginRegistry) {
    r.register(
        PluginManifest::builtin(
            ID,
            tk("Profiles & backups"),
            tk("Undo recent changes, switch between saved setups, export and import"),
            Some(Zone::Right),
        ),
        |window, cx, _| PluginInstance {
            bar: Some(model_view(None, view, window, cx)),
            on_click: Some(Rc::new(|window, cx| {
                crate::bar_menu::open_from_chip(menu_rows(profile_names()), window, cx);
            })),
            ..PluginInstance::empty()
        },
    );
}

/// Whether the plugin is on in `plugins`, readable where the registry
/// isn't. It ships switched on, so only switching it off or removing it
/// turns it off.
pub fn on(plugins: &PluginsConfig) -> bool {
    !plugins.disabled.iter().any(|d| d == ID) && !plugins.is_removed(ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> PluginRegistry {
        let mut r = PluginRegistry::default();
        super::super::register_builtin(&mut r);
        r
    }

    #[test]
    fn the_menu_lists_every_profile_then_the_page() {
        let rows = menu_rows(vec!["Work".into(), "Night".into()]);
        let profiles: Vec<&str> = rows.iter().map(|r| r.profile.as_str()).collect();
        assert_eq!(profiles, ["Work", "Night", ""], "the last row opens Studio");
        assert!(rows.iter().all(|r| r.enabled && r.id == BarMenuItemId::Profiles));
        assert_eq!(menu_rows(Vec::new()).len(), 1, "nothing saved yet: only the page");
    }

    #[test]
    fn on_until_switched_off_or_removed() {
        let mut plugins = PluginsConfig::default();
        assert!(on(&plugins));
        plugins.disabled.push(ID.into());
        assert!(!on(&plugins));
        plugins.disabled.clear();
        plugins.removed.push(ID.into());
        assert!(!on(&plugins));
    }

    #[test]
    fn the_plugin_owns_profiles_but_never_backup_or_reset() {
        let r = registry();
        assert!(r.is_enabled(ID, &PluginsConfig::default()));
        let owner = |path: &str| {
            r.commands
                .all()
                .iter()
                .find(|c| c.path == path)
                .map(|c| c.owner.clone())
                .unwrap_or_else(|| panic!("{path} is registered"))
        };
        for path in [
            "profile list",
            "profile save",
            "profile apply",
            "profile delete",
        ] {
            assert_eq!(owner(path), ID, "{path} is refused while the plugin is off");
        }
        for path in ["config export", "config import", "config reset"] {
            let owner = owner(path);
            assert!(
                r.manifest(&owner).is_none(),
                "{path} keeps working with the plugin off ({owner} has no switch)"
            );
        }
    }

    /// Applying a profile or importing settings never switches the plugin
    /// off (which would also drop Studio's Undo history, the apply's own
    /// included) or brings back a removed one: that stays the person's call.
    #[test]
    fn profiles_and_imports_never_switch_it_off_or_on() {
        use mandara_config::profiles::{self, ExportOptions, ProfileScope};
        let mut theirs = mandara_config::ShellConfig::default();
        mandara_plugins::lifecycle::remove(&mut theirs, ID, "Profiles & backups").unwrap();
        let (text, _) = profiles::export_text(&theirs, ExportOptions::default()).unwrap();
        let full = profiles::snapshot(&theirs, "Theirs", "", ProfileScope::Full, "").unwrap();
        let mine = mandara_config::ShellConfig::default();
        assert!(on(&profiles::apply(&mine, &full).unwrap().plugins));
        assert!(on(&profiles::import_text(&text, &mine).unwrap().plugins));
        // Removed here, settings that never removed it keep it removed.
        let mine = theirs;
        let clean = profiles::snapshot(
            &mandara_config::ShellConfig::default(),
            "Clean",
            "",
            ProfileScope::Full,
            "",
        )
        .unwrap();
        let (text, _) = profiles::export_text(
            &mandara_config::ShellConfig::default(),
            ExportOptions::default(),
        )
        .unwrap();
        for next in [
            profiles::apply(&mine, &clean).unwrap(),
            profiles::import_text(&text, &mine).unwrap(),
        ] {
            assert!(!on(&next.plugins) && next.plugins.is_removed(ID));
        }
    }

    #[test]
    fn switching_it_off_or_removing_it_changes_nothing_else() {
        let before = mandara_config::ShellConfig::default();
        let mut cfg = before.clone();
        mandara_plugins::lifecycle::set_enabled(&mut cfg, ID, "Profiles & backups", false, None)
            .unwrap();
        assert!(!on(&cfg.plugins));
        let rest = |c: &mandara_config::ShellConfig| mandara_config::ShellConfig {
            plugins: before.plugins.clone(),
            ..c.clone()
        };
        assert!(rest(&cfg) == before);
        mandara_plugins::lifecycle::remove(&mut cfg, ID, "Profiles & backups").unwrap();
        assert!(!on(&cfg.plugins));
        assert!(rest(&cfg) == before);
    }

    #[test]
    fn the_bar_item_is_placed_on_the_right() {
        let r = registry();
        assert_eq!(r.manifest(ID).and_then(|m| m.zone), Some(Zone::Right));
    }
}
