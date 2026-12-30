//! Mandara Studio — the live settings and design app (`org.mandara.studio`),
//! an `xdg_toplevel` running as its own process (`mandara studio`). Every
//! change is mirrored to the running shell over IPC, so it previews
//! instantly on the real shell, and Studio's own CPU / memory never count
//! against the shell's.

mod agent_catalog;
pub mod app;
pub mod maintenance;
pub mod perf;
pub mod registry;
pub mod text_field;
pub mod tokens;
pub mod ui_state;

use gpui::{App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowHandle, WindowKind, WindowOptions, point, px, size};
mod appearance;
mod latest;

pub use agent_catalog::settings_catalog as agent_settings_catalog;
pub use app::StudioView;
pub use perf::{QueryError, ShellInfo, ShellIpc, ShellLink, ShellQuery};

#[derive(Default)]
struct StudioWindow(Option<WindowHandle<StudioView>>);
impl gpui::Global for StudioWindow {}

/// A plugin modal to open: `plugins/<id>` (details) or
/// `plugins/<id>/settings`, as passed by `mandara studio plugins --plugin
/// <id> [--settings]`.
fn plugin_target(target: &str) -> Option<(String, app::plugin_modal::ModalView)> {
    let mut parts = target.split('/');
    let (_, id) = (parts.next().filter(|first| first.eq_ignore_ascii_case("plugins"))?, parts.next().filter(|id| !id.is_empty() && app::plugins_local::PluginsTab::parse(id).is_none())?);
    let view = if parts.next() == Some("settings") { app::plugin_modal::ModalView::Settings } else { app::plugin_modal::ModalView::Detail };
    Some((id.to_string(), view))
}

/// A plugin's whole Studio page: `plugin-page/<plugin id>/<page id>`, as
/// its sidebar row and the launcher open it.
fn plugin_page_target(target: &str) -> Option<(String, String)> {
    let mut parts = target.split('/');
    parts.next().filter(|first| first.eq_ignore_ascii_case("plugin-page"))?;
    let valid = |s: &&str| mandara_plugins::extension::valid_name(s);
    let (plugin, page) = (parts.next().filter(valid)?, parts.next().filter(valid)?);
    parts.next().is_none().then(|| (plugin.to_string(), page.to_string()))
}

/// A Plugins tab to show: `plugins/<discover|installed|updates|marketplace|local>` with an
/// optional Local-tab section to scroll to (`plugins/local/contract`), as
/// passed by `mandara studio plugins --tab local [--scroll contract]`;
/// `marketplace` alone is a shortcut for `plugins/marketplace`.
fn tab_target(target: &str) -> Option<(app::plugins_local::PluginsTab, Option<app::plugins_local::LocalSection>)> {
    use app::plugins_local::{LocalSection, PluginsTab};
    let mut parts = target.split('/');
    let first = parts.next()?;
    if let Some(tab) = PluginsTab::parse(first).filter(|t| *t == PluginsTab::Marketplace) {
        return Some((tab, None));
    }
    if !first.eq_ignore_ascii_case("plugins") {
        return None;
    }
    let tab = PluginsTab::parse(parts.next()?)?;
    Some((tab, parts.next().and_then(LocalSection::parse)))
}

/// An Applications tab to show: `applications/<installed|mandara|defaults|startup|launching>`,
/// as passed by `mandara studio applications --tab startup`.
fn apps_tab_target(target: &str) -> Option<app::apps_page::AppsTab> {
    let (section, tab) = target.split_once('/')?;
    (resolve_section(section) == Some(registry::Section::Applications)).then_some(())?;
    app::apps_page::AppsTab::parse(tab.split('/').next()?)
}

/// A Wallpaper tab to show: `wallpaper/<wallpaper|slideshow|effects|generator|online>`,
/// as passed by `mandara studio wallpaper --tab slideshow`. Without one the
/// page opens on the Wallpaper tab.
/// A Themes tab to open: `themes/components` (or `themes/looks`, or its
/// former page name, `looks`).
fn themes_tab_target(target: &str) -> Option<app::looks_page::ThemesTab> {
    if target.trim().eq_ignore_ascii_case("looks") {
        return Some(app::looks_page::ThemesTab::Looks);
    }
    let (section, tab) = target.split_once('/')?;
    (resolve_section(section) == Some(registry::Section::Themes)).then_some(())?;
    app::looks_page::ThemesTab::parse(tab.split('/').next()?)
}

fn wallpaper_tab_target(target: &str) -> Option<app::wallpaper_page::WallpaperTab> {
    let (section, tab) = target.split_once('/')?;
    (resolve_section(section) == Some(registry::Section::Wallpaper)).then_some(())?;
    app::wallpaper_page::WallpaperTab::parse(tab.split('/').next()?)
}

/// A Desktop tab to show: `desktop/<widgets|cards|context-menu>`.
fn desktop_tab_target(target: &str) -> Option<app::desktop_page::DesktopTab> {
    let (section, rest) = target.split_once('/')?;
    (resolve_section(section) == Some(registry::Section::Desktop)).then_some(())?;
    app::desktop_page::DesktopTab::parse(rest.split('/').next()?)
}

fn shortcuts_tab_target(target: &str) -> Option<app::ShortcutsTab> {
    let (section, tab) = target.split_once('/')?;
    (resolve_section(section) == Some(registry::Section::Shortcuts)).then_some(())?;
    app::ShortcutsTab::parse(tab.split('/').next()?)
}

/// A Typography tab to show: `typography/<fonts|library>`.
fn typography_tab_target(target: &str) -> Option<app::TypographyTab> {
    let (section, tab) = target.split_once('/')?;
    (resolve_section(section) == Some(registry::Section::Typography)).then_some(())?;
    app::TypographyTab::parse(tab.split('/').next()?)
}

/// A desktop widget to select: `desktop/widgets/<id>`, `desktop/<id>` or
/// the former `desktop-widgets/<id>`, as an empty widget's "Set up in
/// Studio" button asks.
fn desktop_widget_target(target: &str) -> Option<String> {
    use app::desktop_page::DesktopTab;
    let (section, rest) = target.split_once('/')?;
    (resolve_section(section) == Some(registry::Section::Desktop)).then_some(())?;
    let id = match rest.split_once('/') {
        Some((tab, id)) if DesktopTab::parse(tab) == Some(DesktopTab::Widgets) => id,
        Some(_) => return None,
        None if DesktopTab::parse(rest).is_some() => return None,
        None => rest,
    };
    let id = id.trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// Former page names and their existing title prefixes select the same
/// destination within Bars, preserving command-line shortcuts.
fn former_bars_tab(name: &str) -> Option<registry::bars::BarsTab> {
    use registry::bars::BarsTab;
    let name = name.to_lowercase().replace('-', " ");
    let name = name.trim();
    if name.is_empty() { return None; }
    if "bar".starts_with(name) || name == mandara_i18n::t("Bar").to_lowercase().replace('-', " ") { Some(BarsTab::Items) }
    else if "sidebars & hover".starts_with(name) || matches!(name, "sidebar" | "sidebars") || name == mandara_i18n::t("Sidebars & hover").to_lowercase().replace('-', " ") { Some(BarsTab::Sidebars) }
    else { None }
}

/// An explicit `bars/<tab>` wins over a former page's default destination.
/// Missing or unknown tabs fall back to that legacy destination, then Bar;
/// resolving the page here never renames a configuration section.
fn bars_tab_target(target: &str) -> Option<registry::bars::BarsTab> {
    let mut parts = target.split('/');
    let section = parts.next()?;
    (resolve_section(section) == Some(registry::Section::Bars)).then_some(())?;
    parts.next().and_then(registry::bars::BarsTab::parse).or_else(|| former_bars_tab(section)).or(Some(Default::default()))
}

/// A tab of a page whose tabs are data ([`registry::section_tabs`]):
/// `dock/appearance`, `launcher/search`, `notifications/history`…
fn section_tab_target(target: &str) -> Option<&'static registry::section_tabs::SectionTab> {
    let (section, tab) = target.split_once('/')?;
    registry::section_tabs::parse(resolve_section(section)?, tab.split('/').next()?)
}

/// The section of Sidebars a route scrolls to: `bars/sidebars/<side-bar|
/// sidebar>`, a former tab (`bars/side-bars`, `bars/sidebar`, `bars/cards`…)
/// or the former Sidebar page (`sidebar`), which showed the panel.
fn bars_part_target(target: &str) -> Option<registry::bars::SidebarsPart> {
    use registry::bars::{BarsTab, SidebarsPart};
    (bars_tab_target(target)? == BarsTab::Sidebars).then_some(())?;
    let mut parts = target.split('/').skip(1);
    match parts.next().map(str::trim).filter(|tab| !tab.is_empty()) {
        Some(tab) if BarsTab::parse(tab) == Some(BarsTab::Sidebars) && !tab.eq_ignore_ascii_case(BarsTab::Sidebars.slug()) =>
        {
            SidebarsPart::parse(tab)
        }
        Some(_) => parts.next().and_then(SidebarsPart::parse),
        None => Some(SidebarsPart::Panel),
    }
}

/// The sidebar tab a route opens for editing: `bars/sidebars/sidebar/<id>`,
/// as a tab's right-click Edit asks.
fn sidebar_tab_target(target: &str) -> Option<String> {
    use registry::bars::{BarsTab, SidebarsPart};
    let mut parts = target.splitn(4, '/');
    (resolve_section(parts.next()?) == Some(registry::Section::Bars)).then_some(())?;
    (BarsTab::parse(parts.next()?) == Some(BarsTab::Sidebars) && SidebarsPart::parse(parts.next()?) == Some(SidebarsPart::Panel)).then_some(())?;
    parts.next().map(str::trim).filter(|id| !id.is_empty()).map(str::to_string)
}

/// Names of pages merged into another one, still accepted on the command
/// line (`mandara studio appearance` opens Themes).
const FORMER_SECTIONS: &[(&str, registry::Section)] = &[
    ("shortcuts", registry::Section::Shortcuts),
    ("greeter", registry::Section::LoginScreen),
    ("login-screen", registry::Section::LoginScreen),
    ("login screen", registry::Section::LoginScreen),
    ("lock-screen", registry::Section::LockScreen),
    ("lock screen", registry::Section::LockScreen),
    ("appearance", registry::Section::Themes),
    ("looks", registry::Section::Themes),
    ("cursor", registry::Section::Themes),
    ("cursors", registry::Section::Themes),
    ("icons", registry::Section::Themes),
    ("icon-themes", registry::Section::Themes),
    // Desktop widgets became Desktop (its Widgets tab).
    ("desktop-widgets", registry::Section::Desktop),
    ("desktop widgets", registry::Section::Desktop),
    ("switcher", registry::Section::WindowSwitcher),
    ("osd", registry::Section::Osd),
];

/// Whether a command-line target opens Themes on its Cursors tab
/// (`themes/cursors`, the older `themes/cursor`, or the moved `cursor` /
/// `input/cursor`).
fn cursor_target(target: &str) -> bool {
    let t = target.to_lowercase();
    matches!(t.as_str(), "cursor" | "cursors" | "themes/cursor" | "themes/cursors" | "input/cursor" | "appearance/cursor")
}

/// Whether a command-line target opens Themes on its Icons tab (`icons`,
/// `icon-themes`; `themes/icons` is a tab link).
fn icons_target(target: &str) -> bool {
    let t = target.to_lowercase();
    matches!(t.as_str(), "icons" | "icon-themes" | "appearance/icons")
}

/// The section a command-line name opens: the English title (any case, or
/// with dashes for spaces: `login-screen`), its translation, a former page
/// name ([`FORMER_SECTIONS`]) or a title prefix (`sidebar`);
/// `plugins/<id>[/settings]` opens Plugins.
pub fn resolve_section(target: &str) -> Option<registry::Section> {
    let name = target.split('/').next().unwrap_or_default().to_lowercase();
    if name.is_empty() {
        return None;
    }
    if let Some((_, section)) = FORMER_SECTIONS.iter().find(|(former, _)| *former == name) {
        return Some(*section);
    }
    if mandara_i18n::tr("Login screen").to_lowercase() == name { return Some(registry::Section::LoginScreen); }
    if former_bars_tab(&name).is_some() { return Some(registry::Section::Bars); }
    let all = registry::Section::ALL;
    all.into_iter()
        .find(|s| {
            s.title().to_lowercase() == name || s.title().to_lowercase().replace(' ', "-") == name || s.label().to_lowercase() == name
        })
        .or_else(|| {
            all.into_iter().find(|s| s.title().to_lowercase().starts_with(&name))
        })
}

fn auth_tab_target(target: &str) -> Option<app::auth_page::AuthTab> {
    let (section, tab) = target.split_once('/')?;
    (resolve_section(section) == Some(registry::Section::LoginScreen)).then_some(())?;
    app::auth_page::AuthTab::parse(tab)
}

/// Opens Studio on a section (by English title, case-insensitive, or its
/// translation) — or on a plugin's modal (`plugins/<id>[/settings]`) — or
/// focuses it.
pub fn open_at(section: Option<&str>, cx: &mut App) {
    let plugin = section.and_then(plugin_target);
    let plugin_page = section.and_then(plugin_page_target);
    let tab = section.and_then(tab_target);
    let apps_tab = section.and_then(apps_tab_target);
    let wallpaper_tab = section.and_then(wallpaper_tab_target);
    let themes_tab = section.and_then(themes_tab_target);
    let bars_tab = section.and_then(bars_tab_target);
    let section_tab = section.and_then(section_tab_target);
    let bars_part = section.and_then(bars_part_target);
    let sidebar_tab = section.and_then(sidebar_tab_target);
    let desktop_widget = section.and_then(desktop_widget_target);
    let desktop_tab = section.and_then(desktop_tab_target);
    let shortcuts_tab = section.and_then(shortcuts_tab_target);
    let typography_tab = section.and_then(typography_tab_target);
    let auth_tab = section.and_then(auth_tab_target);
    // `power/<part>` scrolls the Idle tab to that part.
    let power_part = section.and_then(|t| t.strip_prefix("power/")).map(str::to_string);
    let cursor = section.is_some_and(cursor_target);
    let icon_themes = section.is_some_and(icons_target);
    // `search/<text>` opens the results for that text.
    let search = section.and_then(|t| t.strip_prefix("search/")).filter(|q| !q.trim().is_empty()).map(str::to_string);
    let section = match (&search, &tab) {
        _ if plugin_page.is_some() => None,
        (Some(_), _) => None,
        (None, Some(_)) => Some(registry::Section::Plugins),
        (None, None) => section.and_then(resolve_section),
    };
    let show = move |view: &mut StudioView, window: &mut gpui::Window, cx: &mut gpui::Context<StudioView>| {
        if let Some(s) = section {
            view.show(s, cx);
        }
        if let Some(tab) = auth_tab { view.show_auth_tab(tab, cx); }
        if let Some((tab, scroll)) = tab {
            view.show_plugins_tab(tab, scroll, cx);
        }
        if let Some(tab) = apps_tab {
            view.show_apps_tab(tab, cx);
        }
        if let Some(tab) = wallpaper_tab {
            view.show_wallpaper_tab(tab, cx);
        }
        if let Some(tab) = themes_tab {
            view.show_themes_tab(tab, cx);
        }
        if let Some(tab) = bars_tab {
            view.show_bars_tab(tab, cx);
        }
        if let Some(tab) = section_tab {
            view.show_section_tab(tab, cx);
        }
        if let Some(tab) = desktop_tab {
            view.show_desktop_tab(tab, cx);
        }
        if let Some(tab) = shortcuts_tab { view.show_shortcuts_tab(tab, cx); }
        if let Some(tab) = typography_tab { view.show_typography_tab(tab, cx); }
        if let Some(part) = bars_part {
            view.show_sidebars_part(part, cx);
        }
        if let Some(id) = &sidebar_tab {
            view.edit_sidebar_tab(id, cx);
        }
        if let Some(id) = &desktop_widget {
            view.show_desktop_widget(id, cx);
        }
        if let Some((id, which)) = &plugin {
            view.open_plugin(id, *which, window, cx);
        }
        if let Some(part) = &power_part {
            view.show_power_part(part, cx);
        }
        if cursor {
            view.show_cursor_section(cx);
        }
        if icon_themes {
            view.show_themes_tab(app::looks_page::ThemesTab::Icons, cx);
        }
        if let Some(q) = &search {
            view.show_search(q, cx);
        }
        if let Some((plugin, page)) = &plugin_page {
            view.show_plugin_page(plugin, page, cx);
        }
    };
    if let Some(handle) = cx.try_global::<StudioWindow>().and_then(|w| w.0)
        && handle
            .update(cx, |view, window, cx| {
                show(view, window, cx);
                window.activate_window();
            })
            .is_ok()
    {
        return;
    }
    if let Some(handle) = open_window(cx) {
        let _ = handle.update(cx, |view, window, cx| show(view, window, cx));
    }
}

/// Opens Studio, or focuses it when already open.
pub fn open(cx: &mut App) {
    open_at(None, cx);
}

/// Default window size.
pub(crate) const DEFAULT_W_PX: f32 = 1120.0;
const DEFAULT_H_PX: f32 = 780.0;
/// Smallest window (the icon rail and stacked rows still fit).
const MIN_W_PX: f32 = 460.0;
const MIN_H_PX: f32 = 420.0;

/// A valid test override suppresses normal size persistence.
fn size_override(value: &str) -> Option<[f32; 2]> {
    let (width, height) = value.split_once('x')?;
    ui_state::valid_size([width.parse().ok()?, height.parse().ok()?])
}

fn restore_size(saved: Option<[f32; 2]>, override_size: Option<[f32; 2]>) -> gpui::Size<gpui::Pixels> {
    override_size.or_else(|| saved.and_then(ui_state::valid_size))
        .map(|[w, h]| size(px(w.max(MIN_W_PX)), px(h.max(MIN_H_PX))))
        .unwrap_or(size(px(DEFAULT_W_PX), px(DEFAULT_H_PX)))
}

fn window_options(saved: Option<[f32; 2]>, override_size: Option<[f32; 2]>) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions { title: Some(mandara_i18n::t("Mandara Studio").into()), appears_transparent: true, traffic_light_position: None }),
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: point(px(0.0), px(0.0)), size: restore_size(saved, override_size) })),
        focus: true,
        show: true,
        kind: WindowKind::Normal,
        app_id: Some(mandara_core::STUDIO_APP_ID.to_string()),
        window_min_size: Some(size(px(MIN_W_PX), px(MIN_H_PX))),
        window_decorations: Some(gpui::WindowDecorations::Client),
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        // Full frame rate while unfocused too: the live previews (login
        // screen, springs) are often watched beside another window. Studio
        // only redraws while something animates, so idle cost is unchanged.
        inactive_frame_interval: None,
        ..Default::default()
    }
}

pub(crate) fn client_controls(decorations: gpui::Decorations, compositor: Option<mandara_config::compositor::Target>) -> bool {
    // Tiling compositors can negotiate server decorations for borders
    // alone. KWin's server decoration also supplies window buttons.
    !matches!((decorations, compositor), (gpui::Decorations::Server, Some(mandara_config::compositor::Target::KWin)))
}

/// Lets go of what only a window that is seen needs.
pub(crate) fn follow_visibility(window: &mut gpui::Window, cx: &mut gpui::Context<StudioView>) {
    cx.observe_window_visibility(window, |view: &mut StudioView, _, window, cx| {
        view.on_screen(window.is_visible());
        view.market_visibility(window.is_visible());
        if !window.is_visible() {
            // Nothing draws a hidden window, so no page can do it.
            view.hide_font_library(cx);
        }
        cx.notify();
    })
    .detach();
}

fn open_window(cx: &mut App) -> Option<WindowHandle<StudioView>> {
    let saved = cx.try_global::<ui_state::UiState>().and_then(|s| s.window_size);
    let override_size = std::env::var("MANDARA_STUDIO_SIZE").ok().as_deref().and_then(size_override);
    let mut options = window_options(saved, override_size);
    if let Some(display) = cx.primary_display()
        && let Some(WindowBounds::Windowed(bounds)) = options.window_bounds.as_mut() {
            let available = display.bounds().size;
            bounds.size.width = bounds.size.width.min(available.width.max(px(MIN_W_PX)));
            bounds.size.height = bounds.size.height.min(available.height.max(px(MIN_H_PX)));
    }
    match cx.open_window(options, |window, cx| cx.new(|cx| {
        follow_visibility(window, cx);
        cx.observe_window_bounds(window, move |view: &mut StudioView, window, cx| {
            let bounds = window.window_bounds().get_bounds();
            let size = ui_state::valid_size([bounds.size.width.into(), bounds.size.height.into()]);
            if size.is_some() && view.ui.window_size != size && override_size.is_none() {
                view.ui.window_size = size;
                cx.set_global(view.ui.clone());
                ui_state::save(&view.ui);
            }
        }).detach();
        StudioView::new(cx)
    })) {
        Ok(handle) => {
            cx.set_global(StudioWindow(Some(handle)));
            Some(handle)
        }
        Err(err) => {
            tracing::error!("opening Mandara Studio: {err:#}");
            None
        }
    }
}

/// Quits once the last window is closed, what `left_to_do` gives then is
/// done and fonts being installed had a moment to end, unless a window is
/// open again by that time.
fn quit_when_closed<F: Future<Output = ()> + 'static>(left_to_do: impl Fn() -> Option<F> + 'static, cx: &mut App) {
    // Else GPUI quits with the last window, whatever still runs.
    cx.set_quit_mode(gpui::QuitMode::Explicit);
    cx.on_window_closed(move |cx, _| {
        if !cx.windows().is_empty() {
            return;
        }
        let end = |cx: &mut App| app::close_fonts(|cx| if cx.windows().is_empty() { cx.quit() }, cx);
        let Some(work) = left_to_do() else { return end(cx) };
        cx.spawn(async move |cx| {
            work.await;
            cx.update(|cx| {
                if cx.windows().is_empty() {
                    end(cx);
                }
            });
        })
        .detach();
    })
    .detach();
}

/// Opens the Studio window and quits the process once it closes.
pub fn run(section: Option<&str>, state: ui_state::UiState, cx: &mut App) {
    cx.set_global(state);
    cx.set_global(StudioWindow::default());
    mandara_ui::state::init_studio_language(cx);
    // Studio's own cards, corners and springs follow the Look & feel
    // settings live, like the shell's.
    mandara_ui::style::init_studio(cx);
    appearance::init(cx);
    mandara_ui::style::follow_system_motion(cx);
    // Links Studio opens (plugin pages, docs) use the browser picked in
    // Applications, like the shell's.
    mandara_ui::plugins::system_admin::init_openers(cx);
    // A display test this process runs ends with it: closing Studio
    // mid-countdown must not make an untested mode stick (the monitor
    // might not show it), so it is undone first.
    quit_when_closed(|| mandara_services::outputs::unfinished().then(mandara_services::outputs::finish), cx);
    // Customizing an applied Look keeps it as a look of yours.
    app::looks_yours_watch(cx);
    open_at(section, cx);
}

#[cfg(test)]
mod tests {
    /// What is left to do outlives the window (a display test being undone).
    #[test]
    fn studio_ends_only_once_what_is_left_to_do_is_done() {
        use std::{cell::Cell, rc::Rc, time::Duration};
        const UNDOING_TAKES: Duration = Duration::from_millis(50);
        let done = Rc::new(Cell::new(false));
        let seen = done.clone();
        gpui_platform::headless().run(move |cx| {
            let timer = cx.background_executor().clone();
            super::quit_when_closed(
                move || {
                    let (timer, done) = (timer.clone(), done.clone());
                    Some(async move {
                        timer.timer(UNDOING_TAKES).await;
                        done.set(true);
                    })
                },
                cx,
            );
            let window = cx.open_window(gpui::WindowOptions::default(), |_, cx| gpui::AppContext::new(cx, |_| gpui::Empty)).unwrap();
            cx.spawn(async move |cx| window.update(cx, |_, window, _| window.remove_window()).unwrap()).detach();
        });
        assert!(seen.get());
    }

    #[test]
    fn auth_page_accepts_new_tabs_and_old_page_links() {
        use registry::Section;
        use app::auth_page::AuthTab;
        assert_eq!(resolve_section("login-screen"), Some(Section::LoginScreen));
        assert_eq!(resolve_section("lock-screen"), Some(Section::LockScreen));
        assert_eq!(resolve_section("greeter"), Some(Section::LoginScreen));
        assert_eq!(auth_tab_target("greeter/lock"), Some(AuthTab::Lock));
        assert_eq!(auth_tab_target("greeter/login"), Some(AuthTab::Login));
        assert_eq!(auth_tab_target("themes/lock"), None);
        assert_eq!(auth_tab_target("greeter/unknown"), None);
    }

    #[test]
    fn plugin_page_links_name_a_plugin_and_one_of_its_pages() {
        assert_eq!(super::plugin_page_target("plugin-page/moon-phase/sky"), Some(("moon-phase".into(), "sky".into())));
        for bad in ["plugin-page/moon-phase", "plugin-page//sky", "plugin-page/Moon/sky", "plugin-page/moon/../x", "plugin-page/moon/sky/extra", "plugins/moon/sky", "plugin-page"] {
            assert_eq!(super::plugin_page_target(bad), None, "{bad}");
        }
        // Not a section: Studio's own pages never change.
        assert_eq!(registry::Section::ALL.len(), 34, "plugin pages are never a Section");
    }

    #[test]
    fn shortcut_links_select_only_the_shortcuts_page_tabs() {
        use crate::app::ShortcutsTab;
        assert_eq!(super::shortcuts_tab_target("shortcuts/compositor"), Some(ShortcutsTab::Compositor));
        assert_eq!(super::shortcuts_tab_target("keyboard-shortcuts/compositor"), Some(ShortcutsTab::Compositor));
        assert_eq!(super::shortcuts_tab_target("shortcuts/mandara"), Some(ShortcutsTab::Mandara));
        assert_eq!(super::shortcuts_tab_target("shortcuts/shell"), Some(ShortcutsTab::Mandara));
        assert_eq!(super::shortcuts_tab_target("themes/compositor"), None);
        assert_eq!(super::shortcuts_tab_target("shortcuts/unknown"), None);
        assert_eq!(super::typography_tab_target("typography/library"), Some(crate::app::TypographyTab::Library));
        assert_eq!(super::typography_tab_target("typography/fonts"), Some(crate::app::TypographyTab::InUse));
        assert_eq!(super::typography_tab_target("typography"), None);
        assert_eq!(super::typography_tab_target("themes/library"), None);
    }

    #[test]
    fn themes_deep_links_open_their_tab() {
        use super::app::looks_page::ThemesTab;
        use super::themes_tab_target;
        assert_eq!(themes_tab_target("themes/components"), Some(ThemesTab::Components));
        assert_eq!(themes_tab_target("Themes/presets"), Some(ThemesTab::Components));
        assert_eq!(themes_tab_target("appearance/components"), Some(ThemesTab::Components), "a former page name still leads there");
        assert_eq!(themes_tab_target("themes/colors"), Some(ThemesTab::Colors));
        for target in ["looks", "themes/looks", "Themes/look-maker"] {
            assert_eq!(themes_tab_target(target), Some(ThemesTab::Looks));
        }
        assert_eq!(themes_tab_target("themes/boot"), Some(ThemesTab::Boot));
        assert_eq!(themes_tab_target("themes/plymouth"), Some(ThemesTab::Boot));
        assert_eq!(themes_tab_target("themes/grub"), Some(ThemesTab::Boot));
        assert_eq!(themes_tab_target("themes"), None, "the page alone keeps its first tab");
        assert_eq!(themes_tab_target("wallpaper/components"), None);
        for tab in ThemesTab::ALL {
            assert_eq!(ThemesTab::parse(tab.slug()), Some(tab));
        }
        // The cursor and icon galleries have their own tabs; older cursor
        // links land there too.
        assert_eq!(themes_tab_target("themes/cursors"), Some(ThemesTab::Cursors));
        assert_eq!(themes_tab_target("themes/cursor"), Some(ThemesTab::Cursors));
        assert_eq!(themes_tab_target("themes/icons"), Some(ThemesTab::Icons));
        assert_eq!(themes_tab_target("themes/icon-themes"), Some(ThemesTab::Icons));
        assert!(super::cursor_target("themes/cursor"));
        assert_eq!(ThemesTab::parse("cursor"), Some(ThemesTab::Cursors));
        // The sound themes tab.
        assert_eq!(themes_tab_target("themes/sounds"), Some(ThemesTab::Sounds));
        assert_eq!(themes_tab_target("themes/sound-themes"), Some(ThemesTab::Sounds));
    }

    use super::*;
    use registry::Section;

    #[test]
    fn bars_routes_preserve_former_pages_and_explicit_tabs() {
        use registry::bars::BarsTab;
        for target in ["bar", "Bar", "sidebar", "sidebars", "sidebars & hover", "sidebars-&-hover"] {
            assert_eq!(resolve_section(target), Some(Section::Bars), "{target}");
        }
        assert_eq!(bars_tab_target("bars"), Some(BarsTab::Items));
        assert_eq!(bars_tab_target("bar"), Some(BarsTab::Items));
        assert_eq!(bars_tab_target("sidebar"), Some(BarsTab::Sidebars));
        assert_eq!(bars_tab_target("Sidebar/hover"), Some(BarsTab::Edges));
        assert_eq!(bars_tab_target("bar/side-bars"), Some(BarsTab::Sidebars));
        for tab in BarsTab::ALL { assert_eq!(bars_tab_target(&format!("bars/{}", tab.slug())), Some(tab)); }
        assert_eq!(bars_tab_target("wallpaper/edges"), None);
        for lang in mandara_i18n::Lang::ALL {
            mandara_i18n::with_language(Some(lang), || {
                let name = mandara_i18n::t("Sidebars & hover");
                assert_eq!(resolve_section(name), Some(Section::Bars), "{lang:?}: {name}");
                assert_eq!(bars_tab_target(name), Some(BarsTab::Sidebars));
            });
        }
    }

    #[test]
    fn tabs_of_the_desktop_pages_have_links() {
        use registry::section_tabs::SECTION_TABS;
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            for tab in &SECTION_TABS {
                assert_eq!(section_tab_target(&format!("{}/{}", tab.section.label(), tab.slug)), Some(tab));
            }
            let slug = |target| section_tab_target(target).map(|t| t.slug);
            assert_eq!(slug("dock/look"), Some("appearance"));
            assert_eq!(slug("window-switcher/screen-time"), Some("screen-time"));
            assert_eq!(slug("switcher/windows"), Some("switcher"));
            assert_eq!(slug("osd/indicators"), Some("indicators"));
            assert_eq!(slug("notifications/dnd"), Some("do-not-disturb"));
            for other in ["dock", "dock/unknown", "bars/items", "themes/looks"] {
                assert_eq!(slug(other), None, "{other}");
            }
        });
    }

    #[test]
    fn the_former_side_bars_and_sidebar_routes_reach_their_section_of_sidebars() {
        use registry::bars::{BarsTab, SidebarsPart::{Panel, SideBar}};
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            for (target, part) in [
                ("bars/side-bars", Some(SideBar)),
                ("bars/side_bars", Some(SideBar)),
                ("Bars/SIDE-BARS", Some(SideBar)),
                ("bar/side-bars", Some(SideBar)),
                ("bars/sidebar", Some(Panel)),
                ("bars/cards", Some(Panel)),
                ("bars/tabs", Some(Panel)),
                ("sidebar", Some(Panel)),
                ("sidebar/", Some(Panel)),
                ("sidebars", Some(Panel)),
                ("bars/sidebars/side-bar", Some(SideBar)),
                ("bars/sidebars/sidebar", Some(Panel)),
                ("bars/sidebars/panel", Some(Panel)),
                ("bars/sidebars", None),
                ("bars/sidebars/unknown", None),
            ] {
                assert_eq!(bars_tab_target(target), Some(BarsTab::Sidebars), "{target}");
                assert_eq!(bars_part_target(target), part, "{target}");
            }
            for target in ["bars", "bars/bar", "bars/edges", "Sidebar/hover", "wallpaper/sidebar"] {
                assert_eq!(bars_part_target(target), None, "{target}");
            }
        });
    }

    #[test]
    fn a_sidebar_tabs_edit_action_opens_that_tab() {
        use registry::bars::SidebarsPart;
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            let target = mandara_ui::sidebar_tabs::studio_target("games-2");
            assert_eq!(sidebar_tab_target(&target).as_deref(), Some("games-2"));
            assert_eq!(bars_part_target(&target), Some(SidebarsPart::Panel));
            for other in ["bars/sidebars/sidebar", "bars/sidebars/sidebar/", "bars/sidebars/side-bar/x", "bars/bar/sidebar/x", "wallpaper/sidebars/sidebar/x"] {
                assert_eq!(sidebar_tab_target(other), None, "{other}");
            }
        });
    }

    #[test]
    fn a_desktop_widget_target_selects_that_widget() {
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            // The former page's links keep working.
            assert_eq!(desktop_widget_target("desktop-widgets/github-1").as_deref(), Some("github-1"));
            assert_eq!(resolve_section("desktop-widgets/github-1"), Some(Section::Desktop));
            assert_eq!(resolve_section("desktop-widgets"), Some(Section::Desktop));
            assert_eq!(resolve_section("Desktop widgets"), Some(Section::Desktop));
            assert_eq!(desktop_widget_target("desktop-widgets"), None);
            assert_eq!(desktop_widget_target("desktop-widgets/"), None);
            assert_eq!(desktop_widget_target("plugins/github-1"), None);
            // The new ones.
            assert_eq!(desktop_widget_target("desktop/widgets/github-1").as_deref(), Some("github-1"));
            assert_eq!(desktop_widget_target("desktop/clock-2").as_deref(), Some("clock-2"));
            assert_eq!(desktop_widget_target("desktop/widgets"), None, "a tab, not a widget");
            assert_eq!(desktop_widget_target("desktop/context-menu"), None);
            assert_eq!(desktop_widget_target("desktop/cards/x"), None);
        });
    }

    #[test]
    fn desktop_deep_links_open_their_tabs() {
        use app::desktop_page::DesktopTab;
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            assert_eq!(resolve_section("desktop"), Some(Section::Desktop));
            for (link, tab) in [("desktop/widgets", DesktopTab::Widgets), ("desktop/cards", DesktopTab::Cards), ("desktop/context-menu", DesktopTab::ContextMenu), ("Desktop/Context-Menu", DesktopTab::ContextMenu), ("desktop-widgets/cards", DesktopTab::Cards), ("desktop/widgets/clock-1", DesktopTab::Widgets)] {
                assert_eq!(resolve_section(link), Some(Section::Desktop), "{link}");
                assert_eq!(desktop_tab_target(link), Some(tab), "{link}");
            }
            assert_eq!(desktop_tab_target("desktop"), None, "the page's own default");
            assert_eq!(desktop_tab_target("desktop/clock-1"), None);
            assert_eq!(desktop_tab_target("wallpaper/context-menu"), None);
            // The Desktop group of the sidebar is not a page.
            assert_ne!(resolve_section("desktop"), Some(Section::Bars));
        });
    }

    #[test]
    fn former_page_prefixes_keep_their_original_bars_destination() {
        use registry::bars::BarsTab;
        mandara_i18n::with_language(Some(mandara_i18n::Lang::En), || {
            for prefix in ["b", "ba", "bar"] {
                assert_eq!(resolve_section(prefix), Some(Section::Bars));
                assert_eq!(bars_tab_target(prefix), Some(BarsTab::Items));
            }
            for prefix in ["s", "si", "side", "sidebar", "sidebars & h"] {
                assert_eq!(resolve_section(prefix), Some(Section::Bars));
                assert_eq!(bars_tab_target(prefix), Some(BarsTab::Sidebars));
            }
            assert_eq!(resolve_section("bluetooth"), None);
            assert_eq!(resolve_section("network"), Some(Section::Network));
            assert_eq!(resolve_section("keyboard"), Some(Section::Shortcuts));
        });
    }

    #[test]
    fn studio_requests_its_own_titlebar_and_honors_server_decorations() {
        assert_eq!(window_options(None, None).window_decorations, Some(gpui::WindowDecorations::Client));
        use mandara_config::compositor::Target::{KWin, Mango};
        assert!(client_controls(gpui::Decorations::Client { tiling: Default::default() }, Some(KWin)));
        assert!(!client_controls(gpui::Decorations::Server, Some(KWin)));
        assert!(client_controls(gpui::Decorations::Server, Some(Mango)));
        assert!(client_controls(gpui::Decorations::Server, None));
    }

    #[test]
    fn saved_window_size_is_restored_with_a_valid_test_override_and_minimum_bounds() {
        for invalid in ["", "NaNx600", "800xinf", "0x600", "not-a-size"] {
            assert!(size_override(invalid).is_none(), "{invalid} must keep normal resize persistence enabled");
        }
        let saved = Some([1300.0, 900.0]);
        assert_eq!(restore_size(saved, None), size(px(1300.0), px(900.0)));
        assert_eq!(restore_size(saved, size_override("800x600")), size(px(800.0), px(600.0)));
        assert_eq!(restore_size(saved, size_override("NaNx600")), size(px(1300.0), px(900.0)));
        assert_eq!(restore_size(Some([1.0, 1.0]), None), size(px(MIN_W_PX), px(MIN_H_PX)));
        assert_eq!(restore_size(None, None), size(px(DEFAULT_W_PX), px(DEFAULT_H_PX)));
    }

    /// Every Studio entry of the launcher opens the section it names, and
    /// every section is reachable from the launcher.
    #[test]
    fn launcher_studio_entries_resolve() {
        let mut reached = Vec::new();
        for (slug, title, icon, _) in mandara_ui::overlays::STUDIO_SECTIONS {
            let section = resolve_section(slug).unwrap_or_else(|| panic!("launcher Studio entry `{slug}` opens no section"));
            assert_eq!(section.title(), *title, "launcher entry `{slug}` is titled {title:?} but opens {:?}", section.title());
            assert_eq!(section.icon(), *icon, "launcher entry `{slug}` and the sidebar use different icons");
            reached.push(section);
        }
        for s in registry::nav_order() {
            assert!(reached.contains(&s), "Studio section {:?} has no launcher entry", s.title());
        }
        // The launcher lists sections in sidebar order.
        assert!(reached.iter().copied().eq(registry::nav_order()), "launcher Studio entries aren't in sidebar order");
    }

    #[test]
    fn plugin_deep_links_parse() {
        assert_eq!(resolve_section("plugins/weather/settings"), Some(Section::Plugins));
        assert_eq!(plugin_target("plugins/weather/settings").map(|(id, v)| (id, v == app::plugin_modal::ModalView::Settings)), Some(("weather".into(), true)));
        assert_eq!(plugin_target("plugins/weather").map(|(id, v)| (id, v == app::plugin_modal::ModalView::Detail)), Some(("weather".into(), true)));
        assert_eq!(resolve_section("Login-Screen"), Some(Section::LoginScreen));
        assert_eq!(resolve_section("templates"), Some(Section::Templates));
        assert_eq!(resolve_section(""), None);
        assert_eq!(resolve_section("appearance"), Some(Section::Themes), "the merged Appearance page still opens");
    }

    #[test]
    fn cursor_deep_links_open_themes() {
        for target in ["themes/cursor", "cursor", "Cursors", "input/cursor"] {
            assert!(cursor_target(target), "{target}");
        }
        assert_eq!(resolve_section("cursor"), Some(registry::Section::Themes));
        assert_eq!(resolve_section("themes/cursor"), Some(registry::Section::Themes));
        assert!(!cursor_target("themes") && !cursor_target("input"));
        for target in ["icons", "Icon-Themes"] {
            assert!(icons_target(target), "{target}");
            assert_eq!(resolve_section(target), Some(registry::Section::Themes));
        }
        assert!(!icons_target("themes"));
    }

    #[test]
    fn power_deep_links_open_the_power_page_only() {
        assert_eq!(resolve_section("power/hooks"), Some(Section::Power));
        assert!(plugin_target("power/hooks").is_none(), "power parts aren't plugin ids");
        // The names from before the page had tabs: a tab, or a part of Idle.
        for (name, tab) in [("status", "idle"), ("timeouts", "idle"), ("idle", "idle"), ("commands", "idle"), ("battery", "battery"), ("menu", "session-menu"), ("hooks", "hooks")] {
            assert_eq!(section_tab_target(&format!("power/{name}")).map(|t| t.slug), Some(tab), "{name}");
        }
        for part in app::power_page::PARTS {
            assert_eq!(section_tab_target(&format!("power/{part}")).map(|t| t.slug), Some("idle"), "{part}");
        }
    }

    #[test]
    fn plugin_tab_deep_links_parse() {
        use app::plugins_local::{LocalSection, PluginsTab};
        assert_eq!(tab_target("plugins/local"), Some((PluginsTab::Local, None)));
        assert_eq!(tab_target("plugins/local/contract"), Some((PluginsTab::Local, Some(LocalSection::Contract))));
        assert_eq!(tab_target("plugins/marketplace"), Some((PluginsTab::Marketplace, None)));
        assert_eq!(tab_target("marketplace"), Some((PluginsTab::Marketplace, None)));
        assert_eq!(tab_target("plugins/discover"), Some((PluginsTab::Discover, None)));
        assert_eq!(tab_target("plugins/updates"), Some((PluginsTab::Updates, None)));
        assert_eq!(tab_target("plugins/installed"), Some((PluginsTab::Installed, None)));
        assert!(plugin_target("plugins/updates").is_none() && plugin_target("plugins/discover").is_none(), "tab names aren't plugin ids");
        use app::apps_page::AppsTab;
        assert_eq!(apps_tab_target("applications/startup"), Some(AppsTab::Startup));
        assert_eq!(apps_tab_target("applications/mandara"), Some(AppsTab::Mandara));
        assert_eq!(apps_tab_target("Applications/installed"), Some(AppsTab::Installed));
        assert_eq!(apps_tab_target("plugins/startup"), None);
        assert_eq!(tab_target("applications/installed"), None);
        assert_eq!(tab_target("plugins/weather"), None);
        assert_eq!(tab_target("themes"), None);
        assert!(plugin_target("plugins/local").is_none(), "tab names aren't plugin ids");
    }
}
