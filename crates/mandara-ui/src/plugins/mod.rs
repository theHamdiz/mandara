//! Shipped plugins. Each module registers a manifest, a builder for its bar
//! item / panel / sidebar card, and its documented commands.

// AI agents: follow the rules for plugin code in docs/performance.md.

pub mod app_installer;
mod at_rest;
pub mod app_permissions;
pub mod app_templates;
pub mod backups;
pub mod audio;
pub mod equalizer;
pub mod bluetooth;
pub mod bar_chip;
pub mod bar_visualizer;
pub mod clipboard;
pub mod clock;
pub mod keyboard;
pub mod language;
pub mod lifecycle;
pub mod plugin_view;
mod settings_cache;
pub mod compositor;
pub mod containers;
pub mod boot_look;
pub mod cursors;
pub mod icon_themes;
pub mod input_devices;
pub mod core_commands;
pub mod date_time;
pub mod default_apps;
pub mod displays;
pub mod drives;
pub mod power;
pub mod services;
pub mod updates;
pub mod external;
pub mod gpui_universe;
pub mod main_menu;
pub mod maintenance;
pub mod media;
pub(crate) mod render_image;
mod decode_queue;
pub mod mini_stats;
pub mod motion;
pub mod network;
pub mod notes;
pub mod notifications;
pub mod panel_fx;
pub mod pomodoro;
mod game_bar;
pub mod minesweeper;
pub mod number_slide;
pub mod picture_puzzle;
pub mod sudoku;
pub mod tiles;
pub mod performance;
pub mod privacy;
pub mod privacy_center;
pub mod profiles;
pub mod prayer;
pub mod processes;
pub mod quick_settings;
pub mod resources;
pub mod screenshot;
pub mod screen_time;
pub mod todo;
pub mod tray;
pub mod visualizer;
pub mod diagnostics;
pub mod dock;
pub mod wallpaper;
pub mod wallpaper_generator;
pub mod wallpaper_depth;
pub mod wallhaven;
pub mod weather;
pub mod session;
mod session_card;
pub mod shortcuts;
pub mod taskbar;
pub mod window;
pub mod window_switcher;
pub mod workspaces;
pub mod extras;
pub mod world_clock;
pub mod net_speed;
pub mod screen_pick;
pub mod color_picker;
pub mod authenticator;
pub mod sound_themes;
pub mod soundscapes;
pub mod hadith;
pub mod jannah;
pub mod quran;
pub mod radio;
/// Folded reading text for the Jannah, Qur'an and Hadith surfaces.
pub(crate) mod reading;
pub mod system_admin;
pub mod ports;
pub mod git_repos;
pub mod ci;
pub mod crashes;
pub mod tailscale;
pub mod local_ai;
pub mod typography;
pub mod uptime;
pub mod users;
pub mod share;
pub mod keybinds;
pub mod progress;
pub mod breaks;
pub mod presentation;
pub mod plugin_lang;
pub mod feeds;
pub mod reddit;
pub mod stash;
pub mod home_assistant;
pub mod phone_connect;
pub mod translator;
pub(crate) mod design_share;
mod integration;
pub mod adhan;

mod view;
pub use view::{FnView, domain_view, domain_view_observing, model_view, on_panel_open, on_panel_shown};

use gpui::{AnyView, App};
use mandara_plugins::PluginRegistry;

/// Re-renders `view` whenever `source` notifies — for live data kept outside
/// the hub (e.g. [`crate::hub::resources_entity`]) so only the views that
/// show it redraw on each sample. The subscription lives as long as `view`
/// (a dropped sidebar card leaves nothing behind).
pub fn follow<T: 'static>(view: &AnyView, source: &gpui::Entity<T>, cx: &mut App) {
    match view.clone().downcast::<FnView>() {
        Ok(view) => view.update(cx, |view, cx| view.observe_too(source, cx)),
        Err(view) => {
            // Not a closure view (none today): an app-level observer that
            // lives as long as `source`.
            let id = view.entity_id();
            cx.observe(source, move |_, cx| cx.notify(id)).detach();
        }
    }
}

/// Like [`follow`], but runs `f` on every notification and re-renders
/// `view` only when it returns `true` (a bar item that records samples
/// while its current look shows none of them).
pub fn follow_with<T: 'static>(view: &AnyView, source: &gpui::Entity<T>, f: impl FnMut(gpui::Entity<T>, &mut App) -> bool + 'static, cx: &mut App) {
    match view.clone().downcast::<FnView>() {
        Ok(view) => view.update(cx, |view, cx| view.observe_with(source, f, cx)),
        Err(view) => {
            let id = view.entity_id();
            let mut f = f;
            cx.observe(source, move |source, cx| {
                if f(source, cx) {
                    cx.notify(id);
                }
            })
            .detach();
        }
    }
}

/// Registers every shipped plugin and the core shell commands.
pub fn register_builtin(registry: &mut PluginRegistry) {
    core_commands::register(registry);
    bar_chip::register(registry);
    crate::sidebar_tabs::register(registry);
    diagnostics::register(registry);
    compositor::register(registry);
    session::register(registry);
    crate::lock::register(registry);
    crate::powerctl::register(registry);
    crate::polkit::register(registry);
    crate::keyring_prompt::register(registry);
    crate::keepassxc_prompt::register(registry);
    workspaces::register(registry);
    feeds::register(registry);
    reddit::register(registry);
    stash::register(registry);
    home_assistant::register(registry);
    phone_connect::register(registry);
    translator::register(registry);
    window::register(registry);
    taskbar::register(registry);
    clock::register(registry);
    crate::calendar::register(registry);
    crate::location::register(registry);
    crate::timezone::register(registry);
    keyboard::register(registry);
    language::register(registry);
    media::register(registry);
    prayer::register(registry);
    resources::register(registry);
    mini_stats::register(registry);
    bar_visualizer::register(registry);
    processes::register(registry);
    drives::register(registry);
    containers::register(registry);
    services::register(registry);
    power::register(registry);
    updates::register(registry);
    network::register(registry);
    bluetooth::register(registry);
    system_admin::register(registry);
    cursors::register(registry);
    icon_themes::register(registry);
    boot_look::register(registry);
    sound_themes::register(registry);
    crate::bt_pairing::register(registry);
    crate::nm_secrets::register(registry);
    audio::register(registry);
    equalizer::register(registry);
    quick_settings::register(registry);
    screenshot::register(registry);
    clipboard::register(registry);
    main_menu::register(registry);
    notifications::register(registry);
    privacy::register(registry);
    privacy_center::register(registry);
    performance::register(registry);
    maintenance::register(registry);
    typography::register(registry);
    motion::register(registry);
    app_templates::register(registry);
    date_time::register(registry);
    shortcuts::register(registry);
    profiles::register(registry);
    users::register(registry);
    input_devices::register(registry);
    default_apps::register(registry);
    app_permissions::register(registry);
    backups::register(registry);
    crate::alerts::register(registry);
    todo::register(registry);
    notes::register(registry);
    pomodoro::register(registry);
    sudoku::register(registry);
    tiles::register(registry);
    picture_puzzle::register(registry);
    number_slide::register(registry);
    minesweeper::register(registry);
    weather::register(registry);
    wallpaper::register(registry);
    wallpaper_generator::register(registry);
    wallpaper_depth::register(registry);
    wallhaven::register(registry);
    crate::slideshow::register(registry);
    crate::desktop_edit::register(registry);
    crate::desktop_plugins::register(registry);
    tray::register(registry);
    world_clock::register(registry);
    net_speed::register(registry);
    color_picker::register(registry);
    authenticator::register(registry);
    soundscapes::register(registry);
    radio::register(registry);
    tailscale::register(registry);
    local_ai::register(registry);
    uptime::register(registry);
    share::register(registry);
    jannah::register(registry);
    hadith::register(registry);
    quran::register(registry);
    crate::osd::register(registry);
    crate::corners::register(registry);
    crate::hover_panels::register(registry);
    crate::night_light::register(registry);
    displays::register(registry);
    // Launcher personalization and window commands (Mandara workflow).
    crate::launcher_ext::register(registry);
    gpui_universe::register(registry);
    crate::windows::register(registry);
    window_switcher::register(registry);
    dock::register(registry);
    app_installer::register(registry);
    screen_time::register(registry);
    ports::register(registry);
    git_repos::register(registry);
    ci::register(registry);
    crashes::register(registry);
    keybinds::register(registry);
    progress::register(registry);
    breaks::register(registry);
    presentation::register(registry);
    // Third-party / development plugins from the plugin directories.
    external::register(registry);
}

pub fn hub_network(cx: &App) -> Option<mandara_services::NetworkService> {
    crate::hub::hub(cx).read(cx).network_service.clone()
}

pub fn hub_bluetooth(cx: &App) -> Option<mandara_services::BluetoothService> {
    crate::hub::hub(cx).read(cx).bluetooth_service.clone()
}

/// JSON helper for command results.
pub fn json(value: impl serde::Serialize) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
}
