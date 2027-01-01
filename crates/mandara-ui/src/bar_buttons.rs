//! Bar buttons of your own (`[bar_buttons.<id>]`,
//! [`mandara_config::bar_buttons`]): each runs a program or opens a menu, and
//! sits on a bar or sidebar like a plugin's item.
//!
//! The settings are the only source: [`init`] gives the registry an item for
//! each button and follows the changes, in the shell and in Studio.

use std::rc::Rc;

use gpui::{App, Entity, FontWeight, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, px};
use mandara_config::ConfigStore;
use mandara_config::bar_buttons::{BarButton, BarButtons};
use mandara_plugins::{ClickHandler, PluginInstance, PluginManifest, PluginOrigin, PluginRegistry};

use crate::icons::any_icon;
use crate::plugins::{bar_chip, model_view};

/// The icon of a button that names none.
pub const DEFAULT_ICON: &str = "zap";
/// The name's size, and the longest it gets before an ellipsis.
const NAME_PX: f32 = 12.0;
const NAME_MAX_W_PX: f32 = 160.0;

/// Keeps the registry's own items equal to the settings' buttons.
pub(crate) fn init(config: &Entity<ConfigStore>, cx: &mut App) {
    // (Some tests have settings without plugins.)
    if !cx.has_global::<PluginRegistry>() {
        return;
    }
    let mut known = BarButtons::new();
    follow(&mut known, config, cx);
    cx.observe(config, move |config, cx| follow(&mut known, &config, cx)).detach();
}

fn follow(known: &mut BarButtons, config: &Entity<ConfigStore>, cx: &mut App) {
    if config.read(cx).get().bar_buttons == *known {
        return;
    }
    let next = config.read(cx).get().bar_buttons.clone();
    sync(known, &next, cx.global_mut::<PluginRegistry>());
    *known = next;
}

/// Brings `registry` from the buttons `before` to `after`. One that stays as
/// it was keeps its live views.
fn sync(before: &BarButtons, after: &BarButtons, registry: &mut PluginRegistry) {
    for id in before.keys().filter(|id| !after.contains_key(*id)) {
        registry.remove_own_item(id);
    }
    for (id, button) in after.iter().filter(|(id, button)| before.get(*id) != Some(button)) {
        let drawn = Rc::new(button.clone());
        registry.set_own_item(manifest(id, button), move |window, cx, _| instance(&drawn, window, cx));
    }
}

fn manifest(id: &str, button: &BarButton) -> PluginManifest {
    PluginManifest {
        // The name is the user's own: never looked up in the catalogs.
        origin: PluginOrigin::ThirdParty { path: Default::default() },
        author: String::new(),
        version: String::new(),
        ..PluginManifest::builtin(id, button.name.trim(), &button.command_line(), None)
    }
}

/// The icon `button` shows.
pub fn icon_of(button: &BarButton) -> &str {
    Some(button.icon.trim()).filter(|icon| !icon.is_empty()).unwrap_or(DEFAULT_ICON)
}

fn instance(button: &Rc<BarButton>, window: &mut gpui::Window, cx: &mut App) -> PluginInstance {
    let icon = SharedString::from(icon_of(button).to_owned());
    let name = button.show_name.then(|| SharedString::from(button.name.trim().to_owned())).filter(|name| !name.is_empty());
    let bar = model_view(
        None,
        move |p, _, cx| {
            let glyph = any_icon(&icon, crate::style::bar_icon(bar_chip::GLYPH_PX), p.on_surface);
            // A side bar has no room for words.
            match name.clone().filter(|_| !crate::bar::vertical(cx)) {
                Some(name) => bar_chip::text_row(bar_chip::GLYPH_GAP_PX)
                    .child(glyph)
                    .child(bar_chip::label(name, NAME_MAX_W_PX, p.on_surface).text_size(px(NAME_PX)).font_weight(FontWeight::MEDIUM))
                    .into_any_element(),
                None => div().child(glyph).into_any_element(),
            }
        },
        window,
        cx,
    );
    PluginInstance { bar: Some(bar), on_click: click(button), ..PluginInstance::empty() }
}

/// What a click does: the menu when there is one, else the program. A button
/// with neither takes no clicks.
fn click(button: &Rc<BarButton>) -> Option<ClickHandler> {
    if button.rows().next().is_some() {
        let button = button.clone();
        return Some(Rc::new(move |window, cx| crate::bar_menu::open_from_chip(button.rows().collect(), window, cx)));
    }
    let (program, args) = button.command.split_first()?;
    let (program, args) = (program.clone(), args.to_vec());
    (!program.trim().is_empty()).then(|| Rc::new(move |_: &mut gpui::Window, _: &mut App| crate::bar_menu::run_program(&program, &args)) as ClickHandler)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(name: &str, line: &str) -> BarButton {
        BarButton::program(name, "folder", line).unwrap()
    }

    #[test]
    fn the_registry_follows_the_buttons_and_lists_them_apart() {
        let mut registry = PluginRegistry::default();
        crate::plugins::register_builtin(&mut registry);
        let plugins = registry.manifests().count();
        let mut before = BarButtons::new();
        let mut after = BarButtons::from([("button-1".to_owned(), button("Files", "nautilus")), ("button-2".to_owned(), button("Editor", "zed"))]);
        sync(&before, &after, &mut registry);
        assert_eq!(registry.manifests().count(), plugins, "no plugin to list, switch or remove");
        assert_eq!(registry.placeable().count(), plugins + 2);
        assert!(registry.is_own_item("button-1") && registry.is_enabled("button-1", &Default::default()));
        assert_eq!(registry.manifest("button-1").unwrap().display_name(), "Files");

        // Only the changed one is built again.
        let stays = registry.get("button-2").unwrap().generation;
        let changes = registry.get("button-1").unwrap().generation;
        before = after.clone();
        after.insert("button-1".into(), button("Files", "nautilus --new-window"));
        sync(&before, &after, &mut registry);
        assert_eq!(registry.get("button-2").unwrap().generation, stays);
        assert_ne!(registry.get("button-1").unwrap().generation, changes);

        sync(&after, &BarButtons::new(), &mut registry);
        assert_eq!(registry.placeable().count(), plugins);
        assert!(registry.get("button-1").is_none());
    }

    #[test]
    fn a_plugin_keeps_its_id() {
        let mut registry = PluginRegistry::default();
        crate::plugins::register_builtin(&mut registry);
        let all = registry.placeable().count();
        sync(&BarButtons::new(), &BarButtons::from([("clock".to_owned(), button("Mine", "foot"))]), &mut registry);
        assert!(!registry.is_own_item("clock"));
        assert_eq!(registry.get("clock").unwrap().manifest.origin, PluginOrigin::Builtin);
        assert_eq!(registry.placeable().count(), all);
    }

    #[test]
    fn a_click_needs_something_to_do() {
        assert!(click(&Rc::new(button("Files", "nautilus"))).is_some());
        assert!(click(&Rc::new(BarButton { name: "Empty".into(), ..Default::default() })).is_none());
        let menu = BarButton { items: vec![mandara_config::bar_menu::BarMenuItem::builtin(mandara_config::bar_menu::BarMenuItemId::Launcher)], ..Default::default() };
        assert!(click(&Rc::new(menu)).is_some());
        assert_eq!(icon_of(&BarButton::default()), DEFAULT_ICON);
    }
}
