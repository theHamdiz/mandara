//! Mandara service actors. Actors run as tasks on one shared runtime
//! ([`runtime`]) over shared D-Bus connections (dedicated threads remain
//! only for blocking client libraries: PulseAudio, Wayland clipboard, audio
//! output), and talk to the UI exclusively through channels. Commands may
//! carry a reply channel so CLI callers receive structured results.

#[cfg(test)]
mod test_process;

pub mod accounts;
pub mod actor;
pub mod adhan;
pub mod app_install;
pub mod app_permissions;
pub mod app_scope;
pub mod app_themes;
pub mod app_uninstall;
pub mod leaving;
pub mod appearance;
pub mod audio;
pub mod authenticator;
pub mod backlight;
pub mod backups;
pub mod bluetooth;
pub mod boot;
pub mod bounded_tar;
pub mod breaks;
pub mod bt_agent;
pub mod calendar;
pub mod camera;
pub mod ci;
pub mod clipboard;
pub mod color_picker;
pub mod command_agent;
pub mod commons;
pub mod companion_run;
pub mod compositor_config;
pub mod config_save;
pub mod containers;
pub mod crashes;
pub mod credentials;
pub mod cursors;
pub mod ddc;
pub mod depth_model;
pub mod desktop_feeds;
pub mod desktop_notify;
pub mod drives;
pub mod editor;
pub mod equalizer;
pub mod fd_limit;
pub mod feeds;
pub mod file_chooser;
pub mod fit;
mod file_claim;
pub mod file_engine;
pub mod file_manager;
pub mod font_library;
pub mod font_sync;
#[cfg(any(test, target_os = "freebsd"))]
pub mod freebsd;
pub mod gamma;
pub mod git_repos;
mod gsettings;
pub mod hadith;
pub mod home_assistant;
pub mod hooks;
pub mod icons;
pub mod idle;
pub mod jannah;
pub mod keepassxc;
pub mod keybinds;
pub mod keyring_prompt;
pub mod leds;
pub mod local_ai;
pub mod location;
pub mod logind;
pub mod lyrics;
pub mod marketplace;
pub mod memory;
pub mod models;
pub mod mountinfo;
pub mod mpris;
pub mod net_speed;
pub mod network;
pub mod night_light;
pub mod nm_admin;
pub mod nm_agent;
pub mod notifications;
pub mod notify_policy;
pub mod ocr;
pub mod offline;
pub mod outputs;
pub mod phone_connect;
mod pipe;
pub mod plasma_brightness;
pub mod plasma_lock;
pub mod plasma_osd;
pub mod plugin_files;
pub mod plugin_net;
pub mod plugin_pictures;
pub mod polkit;
pub mod ports;
pub mod power;
pub mod prayer;
pub mod presentation;
pub mod privacy;
mod private_fs;
pub mod processes;
pub mod progress;
pub mod quran;
pub mod radio;
pub mod reaper;
pub mod recording;
pub mod reddit;
pub mod renderer_worker;
pub mod runtime;
pub mod screencopy;
pub mod screenshot;
pub mod self_update;
pub mod session;
pub mod shell_line;
pub mod share;
pub mod shelf;
pub mod shortcuts;
pub mod sleep;
pub mod sound_themes;
pub mod sounds;
pub mod soundscapes;
pub mod spectrum;
pub mod stash_fetch;
pub mod steam_libraries;
pub mod studio_feed;
pub mod system_events;
pub mod system_fonts;
pub mod system_theme;
pub mod systemd;
pub mod sysupdate;
pub mod tailscale;
pub mod theme_pkg;
pub mod timedate;
pub mod toplevels;
pub mod translator;
pub mod tray;
pub mod updates;
pub mod video_convert;
pub mod uptime;
pub mod vpointer;
pub mod vt;
pub mod wallgen;
pub mod wallhaven;
pub mod weather;
pub mod web_api;
pub mod window_capture;
pub mod world_clock;

pub use actor::ServiceHandle;
pub use mandara_install::http;
pub use audio::{AudioCommand, AudioService, AudioState, spawn_audio_service};
pub use bluetooth::{BluetoothCommand, BluetoothService, BluetoothState, spawn_bluetooth_service};
pub use clipboard::{
    ClipEntry, ClipboardCommand, ClipboardService, ClipboardState, spawn_clipboard_service,
};
pub use mpris::{MediaCommand, MediaService, MediaState, PlaybackStatus, spawn_media_service};
pub use network::{NetworkCommand, NetworkService, NetworkState, spawn_network_service};
pub use notifications::{
    Notification, NotificationCommand, NotificationService, NotificationsState, Urgency,
    spawn_notification_service,
};
pub use session::SessionAction;
pub use weather::{
    Condition, WeatherCommand, WeatherQuery, WeatherService, WeatherState, spawn_weather_service,
};
