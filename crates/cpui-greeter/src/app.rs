//! Login screen rendered by CPUI.
//!
//! Demo mode is the default and never touches a real daemon. Live mode needs
//! both `MANDARA_GREETER_LIVE=1` and a greetd socket; it discovers real users
//! and sessions and drives the same `Conversation` over the real socket.

use std::{collections::HashMap, io, path::{Path, PathBuf}};
use chrono::{Local, Locale};

use cpui::{App, Bitmap, Color, FontWeight, IconName, Rect as CpuiRect, Sizing, Style, Ui};
use mandara_i18n::t;

use crate::greetd::{Conversation, Notes, Step, Transport};
use crate::power::{PowerAction, PowerController};
use crate::sessions as session_source;
use crate::theme;
use crate::transport::{self, GreeterTransport};
use crate::users as user_source;

/// The portion of Mandara Login's shared configuration that CPUI can render
/// with its native controls today. Keeping this conversion separate makes the
/// growing visual port deterministic and testable.
#[derive(Clone, Debug, PartialEq)]
struct Presentation {
    card_width: f32,
    vertical_gap: f32,
    avatar_size: f32,
    show_user_name: bool,
    backdrop_dim: f32,
    high_contrast: bool,
    backdrop_vignette: f32,
    backdrop_grain: f32,
    backdrop_orb_intensity: f32,
    backdrop_overlay: crate::config::Overlay,
    card_enabled: bool,
    card_padding: f32,
    card_radius: f32,
    card_border: f32,
    card_fill: Option<Color>,
    card_opacity: f32,
    card_border_color: Option<Color>,
    card_style: crate::config::CardStyle,
    session_inside: bool,
    session_style: crate::config::SessionStyle,
    password_width: f32,
    password_large: bool,
    password_placeholder: String,
    password_submit: crate::config::SubmitButton,
    password_reveal_toggle: bool,
    backdrop_solid: Option<Color>,
    backdrop_tint: Option<Color>,
    clock_size: f32,
    clock_face: crate::config::ClockFace,
    clock_stacked: bool,
    clock_weight: u16,
    clock_opacity: f32,
    clock_tint: bool,
    date_size: f32,
    date_weight: u16,
    date_opacity: f32,
    date_format: String,
    clock_24h: bool,
    clock_seconds: bool,
    power_suspend: bool,
    power_reboot: bool,
    power_poweroff: bool,
    power_labels: bool,
    power_style: crate::config::PowerStyle,
    power_size: f32,
    keyboard_layout: String,
    banner: Option<String>,
    banner_size: f32,
    show_banner: bool,
    show_logo: bool,
    show_clock: bool,
    show_date: bool,
    show_user: bool,
    show_users: bool,
    show_password: bool,
    show_session: bool,
    show_keyboard: bool,
    show_power: bool,
    show_themes: bool,
}

impl Presentation {
    fn from_config(config: &crate::config::GreeterConfig) -> Self {
        let card_width = if config.card.enabled { config.card.width } else { config.password.width };
        let card_opacity = if config.card.opacity.is_finite() { config.card.opacity.clamp(0.0, 1.0) } else { 1.0 };
        Self {
            card_width: card_width.clamp(160.0, 720.0),
            vertical_gap: (config.card.padding * 0.55).clamp(8.0, 28.0),
            avatar_size: config.user.avatar_size.clamp(32.0, 320.0),
            show_user_name: config.user.show_name,
            backdrop_dim: config.background.dim.clamp(0.0, 1.0),
            high_contrast: config.accessibility.high_contrast,
            backdrop_vignette: config.background.vignette.clamp(0.0, 1.0),
            backdrop_grain: config.background.grain.clamp(0.0, 1.0),
            backdrop_orb_intensity: if config.background.orbs {
                config.background.orb_intensity.clamp(0.0, 1.0)
            } else {
                0.0
            },
            backdrop_overlay: config.background.overlay,
            card_enabled: config.card.enabled,
            card_padding: config.card.padding.clamp(0.0, 96.0),
            card_radius: config.card.radius.clamp(0.0, 96.0),
            card_border: config.card.border.clamp(0.0, 8.0),
            card_fill: hex_color(&config.card.fill, card_opacity),
            card_opacity,
            card_border_color: hex_color(&config.card.border_color, 1.0),
            card_style: config.card.style,
            session_inside: config.card.session_inside,
            session_style: config.session.style,
            password_width: config.password.width.clamp(160.0, 720.0),
            password_large: config.password.height >= 52.0,
            password_placeholder: password_placeholder(&config.password.placeholder),
            password_submit: config.password.submit,
            password_reveal_toggle: config.password.reveal_toggle,
            backdrop_solid: hex_color(&config.background.solid, 1.0),
            backdrop_tint: hex_color(&config.background.tint, config.background.tint_strength),
            clock_size: config.clock.size.clamp(24.0, 420.0),
            clock_face: config.clock.face,
            clock_stacked: config.clock.stacked,
            clock_weight: config.clock.weight.clamp(100, 900),
            clock_opacity: config.clock.opacity.clamp(0.0, 1.0),
            clock_tint: config.clock.tint,
            date_size: config.date.size.clamp(8.0, 120.0),
            date_weight: config.date.weight.clamp(100, 900),
            date_opacity: config.date.opacity.clamp(0.0, 1.0),
            date_format: date_pattern(&config.date.format),
            clock_24h: config.clock.format_24h,
            clock_seconds: config.clock.seconds,
            power_suspend: config.power.suspend,
            power_reboot: config.power.reboot,
            power_poweroff: config.power.poweroff,
            power_labels: config.power.labels,
            power_style: config.power.style,
            power_size: config.power.size.clamp(24.0, 72.0),
            keyboard_layout: keyboard_label(&config.keyboard),
            banner: (!config.banner.text.trim().is_empty()).then(|| config.banner.text.trim().to_string()),
            banner_size: config.banner.size.clamp(8.0, 72.0),
            show_banner: config.placement(crate::config::Element::Banner).visible,
            show_logo: config.placement(crate::config::Element::Logo).visible,
            show_clock: config.placement(crate::config::Element::Clock).visible,
            show_date: config.placement(crate::config::Element::Date).visible,
            show_user: config.placement(crate::config::Element::User).visible,
            show_users: config.placement(crate::config::Element::Users).visible,
            show_password: config.placement(crate::config::Element::Password).visible,
            show_session: config.placement(crate::config::Element::Session).visible,
            show_keyboard: config.placement(crate::config::Element::Keyboard).visible,
            show_power: config.placement(crate::config::Element::Power).visible,
            show_themes: config.placement(crate::config::Element::Themes).visible,
        }
    }

    fn power_enabled(&self, action: PowerAction) -> bool {
        match action {
            PowerAction::Suspend => self.power_suspend,
            PowerAction::Reboot => self.power_reboot,
            PowerAction::PowerOff => self.power_poweroff,
        }
    }
}

/// A session control belongs to the card only when there is a visible card
/// to contain it.  With cards disabled, all greeter controls remain centered
/// on the backdrop even though the configuration default is `true`.
fn session_in_card(presentation: &Presentation) -> bool {
    presentation.card_enabled
        && presentation.session_inside
        && presentation.show_session
        && presentation.card_style != crate::config::CardStyle::Horizon
}

/// The inexpensive CPUI-native interpretation of the shared card styles.
///
/// These tokens deliberately model the visual hierarchy rather than trying to
/// replicate GPUI's animated decorations: HUD is a sharp framed panel, Bezel
/// gets an outer rim and depth, and Horizon leaves the controls on the
/// backdrop line with no panel at all.
#[derive(Copy, Clone, Debug, PartialEq)]
struct CardAppearance {
    draws_panel: bool,
    padding: f32,
    radius: f32,
    border_width: f32,
    ring_width: f32,
    shadow_blur: f32,
    accent_frame: bool,
}

fn card_appearance(presentation: &Presentation) -> CardAppearance {
    let enabled = presentation.card_enabled;
    match presentation.card_style {
        crate::config::CardStyle::Plain => CardAppearance {
            draws_panel: enabled,
            padding: presentation.card_padding,
            radius: presentation.card_radius,
            border_width: presentation.card_border,
            ring_width: 0.0,
            shadow_blur: 0.0,
            accent_frame: false,
        },
        crate::config::CardStyle::Hud => CardAppearance {
            draws_panel: enabled,
            padding: presentation.card_padding,
            radius: presentation.card_radius.min(2.0),
            border_width: presentation.card_border.max(1.0),
            ring_width: if enabled { 3.0 } else { 0.0 },
            shadow_blur: if enabled { 20.0 } else { 0.0 },
            accent_frame: true,
        },
        crate::config::CardStyle::Bezel => CardAppearance {
            draws_panel: enabled,
            padding: (presentation.card_padding + 7.0).min(96.0),
            radius: presentation.card_radius.max(16.0),
            border_width: presentation.card_border.max(1.0),
            ring_width: if enabled { 6.0 } else { 0.0 },
            shadow_blur: if enabled { 38.0 } else { 0.0 },
            accent_frame: false,
        },
        crate::config::CardStyle::Horizon => CardAppearance {
            draws_panel: false,
            padding: 0.0,
            radius: 0.0,
            border_width: 0.0,
            ring_width: 0.0,
            shadow_blur: 0.0,
            accent_frame: false,
        },
    }
}

/// Sizes in the shared greeter configuration use a 1920 px wide reference.
/// Keep the full composition at that size and above, while preserving enough
/// room for real credentials on common 1280–1366 px laptop outputs.
fn presentation_scale(output_width: f32) -> f32 {
    if !output_width.is_finite() {
        return 1.0;
    }
    let share = ((output_width - 1_280.0) / 640.0).clamp(0.0, 1.0);
    0.62 + 0.38 * share
}

/// GPUI applies large-text accessibility to the whole login composition, not
/// merely its inherited font defaults. Keep CPUI's explicit card, clock,
/// avatar, and control geometry aligned with that behavior.
fn accessibility_scale(config: &crate::config::GreeterConfig) -> f32 {
    if config.accessibility.large_text { 1.2 } else { 1.0 }
}

/// GPUI deepens the backdrop in high-contrast mode so text stays readable
/// even when a user-selected wallpaper or translucent card is in use.
fn effective_backdrop_dim(presentation: &Presentation) -> f32 {
    (presentation.backdrop_dim + if presentation.high_contrast { 0.25 } else { 0.0 }).clamp(0.0, 1.0)
}

/// A few wlroots headless paths have reported a 16:9 surface at exactly
/// twice its expected height while exposing the correct 16:9 output.  Keep
/// the centered login composition on the visible half in that one malformed
/// shape, without changing normal landscape or portrait outputs.
fn composition_height(width: f32, height: f32) -> f32 {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return height;
    }
    let widescreen_height = width * 9.0 / 16.0;
    if (height - widescreen_height * 2.0).abs() <= 1.0 { widescreen_height } else { height }
}

/// Resolves the configured keyboard indicator once during startup.  CPUI
/// receives no compositor keyboard-layout object, so use the same safe
/// system fallbacks as the GPUI greeter without opening a session bus.
fn keyboard_label(config: &crate::config::KeyboardConfig) -> String {
    let environment = std::env::var("XKB_DEFAULT_LAYOUT").ok();
    let x11 = std::fs::read_to_string("/etc/X11/xorg.conf.d/00-keyboard.conf").ok();
    let vconsole = std::fs::read_to_string("/etc/vconsole.conf").ok();
    keyboard_label_from_sources(config, environment.as_deref(), x11.as_deref(), vconsole.as_deref())
}

fn keyboard_label_from_sources(
    config: &crate::config::KeyboardConfig,
    environment: Option<&str>,
    x11: Option<&str>,
    vconsole: Option<&str>,
) -> String {
    let configured = config.layout.trim();
    if !configured.is_empty() {
        return configured.to_uppercase();
    }
    let x11 = x11.and_then(|contents| {
        contents
            .lines()
            .find(|line| line.contains("XkbLayout"))
            .and_then(|line| line.split('"').nth(3))
    });
    let vconsole = vconsole.and_then(|contents| {
        contents
            .lines()
            .find_map(|line| line.strip_prefix("KEYMAP=").map(|value| value.trim_matches('"')))
    });
    environment
        .or(x11)
        .or(vconsole)
        .map(|layout| layout.split(',').next().unwrap_or("").trim().to_uppercase())
        .filter(|layout| !layout.is_empty())
        .unwrap_or_else(|| "US".into())
}

fn date_pattern(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() { t("%A, %-d %B").to_string() } else { value.to_string() }
}

/// Splits a time into the tall numeric lines used by the shared stacked
/// clock setting.  The period suffix remains attached to the last line,
/// preserving a 12-hour clock's meaning.
fn clock_lines(value: &str, stacked: bool) -> Vec<String> {
    if !stacked {
        return vec![value.to_string()];
    }
    value.split(':').map(str::to_string).collect()
}

fn clock_holds_date(face: crate::config::ClockFace) -> bool {
    matches!(face, crate::config::ClockFace::Ruler | crate::config::ClockFace::Halo)
}

/// The same valid configured schemes as GPUI's compact one-click switcher.
/// An empty or invalid list receives Mandara's curated fallback choices.
fn theme_choices(config: &crate::config::GreeterConfig) -> Vec<String> {
    const DEFAULTS: [&str; 5] = [
        "night-citrine",
        "montaza-twilight",
        "mandara-corniche",
        "mandara-obsidian",
        "catppuccin",
    ];
    let listed = config
        .theme
        .switcher
        .iter()
        .filter(|name| mandara_theme::catalog::find(name).is_some())
        .cloned()
        .collect::<Vec<_>>();
    if !listed.is_empty() {
        return listed;
    }
    DEFAULTS
        .iter()
        .filter(|name| mandara_theme::catalog::find(name).is_some())
        .map(|name| (*name).to_string())
        .collect()
}

fn remembered_theme(
    config: &crate::config::GreeterConfig,
    state: &session_source::GreeterState,
) -> Option<String> {
    config
        .placement(crate::config::Element::Themes)
        .visible
        .then(|| state.theme.clone())
        .flatten()
        .filter(|name| theme_choices(config).contains(name))
}

fn localized_date(now: chrono::DateTime<Local>, pattern: &str) -> String {
    let locale = Locale::try_from(mandara_i18n::language().posix()).unwrap_or(Locale::en_US);
    now.format_localized(pattern, locale).to_string()
}

fn password_placeholder(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() { t("Enter password").to_string() } else { value.to_string() }
}

fn submit_requested(password_submitted: bool, button_clicked: bool) -> bool {
    password_submitted || button_clicked
}

fn password_input(
    ui: &mut Ui<'_>,
    password: &mut String,
    placeholder: &str,
    width: f32,
    large: bool,
    masked: bool,
    autofocus: bool,
) -> bool {
    let input = ui.text_input(password).placeholder(placeholder).w(width);
    let input = if autofocus { input.autofocus() } else { input };
    let input = if masked { input.password() } else { input };
    if large { input.large().submitted() } else { input.submitted() }
}

fn session_picker(
    ui: &mut Ui<'_>,
    selected_session: &mut usize,
    session_data: &[(String, Vec<String>, Vec<String>)],
    width: f32,
    style: crate::config::SessionStyle,
) {
    let sessions = session_data
        .iter()
        .enumerate()
        .map(|(index, (name, _, _))| (index, name.clone()))
        .collect::<Vec<_>>();
    ui.field(t("Session")).children(|ui| {
        let select = ui.select(selected_session, &sessions);
        match style {
            crate::config::SessionStyle::Field => {
                select.w(width).large();
            }
            crate::config::SessionStyle::Pill => {
                drop(select);
            }
            crate::config::SessionStyle::Chip => {
                select.small();
            }
        }
    });
}

fn power_icon(action: PowerAction) -> IconName {
    match action {
        PowerAction::Suspend => IconName::Moon,
        PowerAction::Reboot => IconName::Refresh,
        PowerAction::PowerOff => IconName::Power,
    }
}

fn hex_color(value: &str, alpha: f32) -> Option<Color> {
    let value = value.trim().strip_prefix('#').unwrap_or(value.trim());
    if value.len() != 6 { return None; }
    let rgb = u32::from_str_radix(value, 16).ok()?;
    Some(Color {
        r: ((rgb >> 16) & 0xff) as f32 / 255.0,
        g: ((rgb >> 8) & 0xff) as f32 / 255.0,
        b: (rgb & 0xff) as f32 / 255.0,
        a: alpha.clamp(0.0, 1.0),
    })
}

#[derive(Clone)]
pub struct User {
    pub name: String,
    pub label: String,
    avatar: Option<Bitmap>,
}

/// Applies the shared account-list policy before the CPUI form sees an
/// account. When no listed account remains, a manual username is required;
/// this matches the GPUI greeter's fallback instead of failing before PAM can
/// authenticate a valid, unlisted account.
fn configured_users(mut users: Vec<User>, config: &crate::config::UserConfig, state: &session_source::GreeterState) -> (Vec<User>, bool) {
    users.retain(|user| !config.hidden.iter().any(|hidden| hidden == &user.name));
    match config.list {
        crate::config::UserList::All => {}
        crate::config::UserList::LastUser => {
            if let Some(last) = &state.last_user {
                users.retain(|user| &user.name == last);
            }
        }
        crate::config::UserList::Manual => users.clear(),
    }
    let manual = config.list == crate::config::UserList::Manual || users.is_empty();
    (users, manual)
}

/// An unanswered PAM prompt. Secret prompts are shown as a password field;
/// visible prompts (for example, an OTP) are shown as ordinary text.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AuthPrompt {
    secret: bool,
    message: String,
}

/// Advances one login conversation turn and remembers a prompt that needs a
/// second user response. Keeping this independent of CPUI lets its state
/// transition be tested against a scripted greetd transport.
fn advance_authentication<T: Transport>(
    conversation: &mut Conversation<T>,
    username: &str,
    answer: String,
    prompt: &mut Option<AuthPrompt>,
) -> (Step, Notes) {
    let result = if prompt.take().is_some() {
        conversation.respond(Some(answer))
    } else {
        conversation.begin(username, Some(answer))
    };
    if let Step::Prompt { secret, message } = &result.0 {
        *prompt = Some(AuthPrompt { secret: *secret, message: message.clone() });
    }
    result
}

#[derive(Clone)]
struct LoadedBackdrop {
    bitmap: Bitmap,
    /// Leading Material colour, sampled once from the original decoded still.
    seed: Option<mandara_theme::Color>,
}

pub struct GreeterApp {
    pub demo: bool,
    pub users: Vec<User>,
    pub selected: usize,
    /// Set when the configured policy needs a login name typed explicitly.
    manual_username: Option<String>,
    allow_manual_user: bool,
    pub password: String,
    password_revealed: bool,
    /// (label, command, environment) for each selectable session.
    pub session_data: Vec<(String, Vec<String>, Vec<String>)>,
    /// Stable desktop-entry IDs corresponding to [`Self::session_data`].
    session_ids: Vec<String>,
    pub selected_session: usize,
    pub status: String,
    pub conversation: Option<Conversation<GreeterTransport>>,
    pub power: PowerController,
    config: crate::config::GreeterConfig,
    /// Ownership-validated wallpapers shared by each login account's
    /// Mandara session. They are never read from the account's home.
    wallpapers: HashMap<String, PathBuf>,
    presentation: Presentation,
    state: session_source::GreeterState,
    state_path: PathBuf,
    default_session: usize,
    prompt: Option<AuthPrompt>,
    backdrop: Option<LoadedBackdrop>,
    /// Static RGBA layers matching the original backdrop controls. They are
    /// created once, so the greeter does not keep the iGPU awake for effects.
    orb_overlay: Option<Bitmap>,
    /// The dense holographic field used only by `background.overlay = "prism"`.
    overlay_layer: Option<Bitmap>,
    grain_overlay: Option<Bitmap>,
    /// The configured brand mark, decoded once while the greeter starts.
    logo: Option<Bitmap>,
    clock_waker_started: bool,
    theme_applied: bool,
    configured_theme: cpui::Theme,
}

impl Default for GreeterApp {
    fn default() -> Self {
        // Demo fixtures are clearly labelled in the UI; they are never shown
        // as real accounts or a real login.
        let mut config = crate::config::GreeterConfig::load(true);
        let state_path = session_source::state_path(true);
        let state = session_source::GreeterState::load(&state_path);
        if let Some(theme) = remembered_theme(&config, &state) {
            config.theme.preset = theme;
        }
        let backdrop = load_backdrop(&config, true);
        let presentation = Presentation::from_config(&config);
        let configured_theme = theme::theme_for_config_seed(&config, backdrop.as_ref().and_then(|backdrop| backdrop.seed));
        Self {
            demo: true,
            users: vec![User { name: "demo".into(), label: "Demo user".into(), avatar: None }],
            selected: 0,
            manual_username: None,
            allow_manual_user: false,
            password: String::new(),
            password_revealed: false,
            session_data: vec![
                ("Mandara".into(), vec!["true".into()], vec![]),
                ("Niri".into(), vec!["true".into()], vec![]),
                ("Labwc".into(), vec!["true".into()], vec![]),
            ],
            session_ids: vec!["mandara".into(), "niri".into(), "labwc".into()],
            selected_session: 0,
            status: String::new(),
            conversation: None,
            power: PowerController::system(true),
            config: config.clone(),
            wallpapers: HashMap::new(),
            orb_overlay: orb_overlay(&configured_theme, presentation.backdrop_orb_intensity),
            overlay_layer: backdrop_overlay(&configured_theme, presentation.backdrop_overlay),
            grain_overlay: grain_overlay(presentation.backdrop_grain),
            logo: load_logo(&config, &configured_theme),
            presentation,
            state,
            state_path,
            default_session: 0,
            backdrop,
            clock_waker_started: false,
            theme_applied: false,
            configured_theme,
            prompt: None,
        }
    }
}

impl GreeterApp {
    /// Real users, real sessions and the real greetd socket. Both env checks
    /// are required; a preview must never authenticate against the system.
    pub fn live() -> io::Result<Self> {
        let mut config = crate::config::GreeterConfig::load(false);
        let state_path = session_source::state_path(false);
        let state = session_source::GreeterState::load(&state_path);
        if let Some(theme) = remembered_theme(&config, &state) {
            config.theme.preset = theme;
        }
        let transport = transport::from_env(true)?;
        let discovered = user_source::list_users();
        let wallpapers = shared_wallpapers(
            &discovered,
            config.background.user_wallpaper,
            Path::new(mandara_config::paths::LOGIN_WALLPAPER_DIR),
        );
        let discovered: Vec<User> = discovered
            .into_iter()
            .map(|user| {
                let avatar = user_source::load_avatar(&user, config.user.avatar_size as u32);
                User { name: user.name, label: user.display, avatar }
            })
            .collect();
        let sessions: Vec<session_source::Session> = session_source::list_sessions(mandara_i18n::language().code())
            .into_iter()
            .filter(|session| config.session.x11 || session.kind != session_source::SessionKind::X11)
            .collect();
        let (users, manual_username) = configured_users(discovered, &config.user, &state);
        let default_session = session_source::default_session_index(&sessions, &config.session.default);
        let session_ids = sessions.iter().map(|session| session.id.clone()).collect::<Vec<_>>();
        let selected = state.last_user.as_ref().and_then(|name| users.iter().position(|user| &user.name == name)).unwrap_or(0);
        let selected_session = users
            .get(selected)
            .map(|user| state.session_index_for(&user.name, &session_ids, default_session))
            .unwrap_or(default_session);
        let selected_wallpaper = users.get(selected).and_then(|user| wallpapers.get(&user.name)).cloned();
        let backdrop = load_backdrop_with_preferred(&config, false, selected_wallpaper.as_deref());
        let presentation = Presentation::from_config(&config);
        let configured_theme = theme::theme_for_config_seed(&config, backdrop.as_ref().and_then(|backdrop| backdrop.seed));
        let session_data: Vec<(String, Vec<String>, Vec<String>)> = sessions
            .into_iter()
            .map(|session| {
                let name = session.name.clone();
                (name, session.command(), session.env())
            })
            .collect();
        if session_data.is_empty() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no login sessions found"));
        }
        Ok(Self {
            demo: false,
            session_data,
            session_ids,
            selected_session,
            users,
            selected,
            manual_username: manual_username.then(String::new),
            allow_manual_user: config.user.list == crate::config::UserList::LastUser,
            password: String::new(),
            password_revealed: false,
            status: String::new(),
            conversation: Some(Conversation::new(transport)),
            power: PowerController::system(false),
            config: config.clone(),
            wallpapers,
            orb_overlay: orb_overlay(&configured_theme, presentation.backdrop_orb_intensity),
            overlay_layer: backdrop_overlay(&configured_theme, presentation.backdrop_overlay),
            grain_overlay: grain_overlay(presentation.backdrop_grain),
            logo: load_logo(&config, &configured_theme),
            presentation,
            state,
            state_path,
            default_session,
            backdrop,
            clock_waker_started: false,
            theme_applied: false,
            configured_theme,
            prompt: None,
        })
    }

    /// Cycles the optional, administrator-configured palette list and keeps
    /// the choice in the greeter-owned state file, just like the GPUI
    /// switcher.  The config itself remains read-only.
    fn next_theme(&mut self) {
        let choices = theme_choices(&self.config);
        let next = choices
            .iter()
            .position(|name| *name == self.config.theme.preset)
            .map_or(0, |index| (index + 1) % choices.len().max(1));
        let Some(preset) = choices.get(next).cloned() else {
            return;
        };

        self.config.theme.preset = preset.clone();
        self.state.theme = Some(preset);
        if let Err(error) = self.state.save(&self.state_path) {
            tracing::warn!(%error, path = %self.state_path.display(), "could not save greeter theme selection");
        }
        self.refresh_configured_theme();
    }

    fn reset_for_selected_user(&mut self) {
        self.selected_session = self.users.get(self.selected).map_or(self.default_session, |user| {
            self.state.session_index_for(&user.name, &self.session_ids, self.default_session)
        });
        self.refresh_backdrop_for_selected_user();
        self.reset_authentication();
    }

    fn use_manual_username(&mut self) {
        self.manual_username = Some(String::new());
        self.selected_session = self.default_session;
        self.refresh_backdrop_for_selected_user();
        self.reset_authentication();
    }

    fn reset_authentication(&mut self) {
        crate::greetd::wipe(&mut self.password);
        self.password_revealed = false;
        self.prompt = None;
        self.status.clear();
        if let Some(conversation) = &mut self.conversation {
            conversation.cancel();
        }
    }

    fn take_password_answer(&mut self) -> String {
        self.password_revealed = false;
        std::mem::take(&mut self.password)
    }

    fn login_name(&self) -> String {
        match self.manual_username.as_deref() {
            Some(name) => name.trim().to_string(),
            None => self.users.get(self.selected).map_or_else(String::new, |user| user.name.clone()),
        }
    }

    fn save_successful_selection(&mut self) -> io::Result<()> {
        let user = self.login_name();
        if user.is_empty() {
            return Ok(());
        }
        let Some(session) = self.session_ids.get(self.selected_session) else { return Ok(()) };
        self.state.last_user = Some(user.clone());
        self.state.sessions.insert(user, session.clone());
        self.state.save(&self.state_path)
    }

    fn refresh_backdrop_for_selected_user(&mut self) {
        let wallpaper = self
            .manual_username
            .is_none()
            .then(|| self.users.get(self.selected))
            .flatten()
            .and_then(|user| self.wallpapers.get(&user.name))
            .cloned();
        self.backdrop = load_backdrop_with_preferred(&self.config, self.demo, wallpaper.as_deref());
        self.refresh_configured_theme();
    }

    fn refresh_configured_theme(&mut self) {
        self.configured_theme = theme::theme_for_config_seed(&self.config, self.backdrop.as_ref().and_then(|backdrop| backdrop.seed));
        self.orb_overlay = orb_overlay(&self.configured_theme, self.presentation.backdrop_orb_intensity);
        self.overlay_layer = backdrop_overlay(&self.configured_theme, self.presentation.backdrop_overlay);
        self.logo = load_logo(&self.config, &self.configured_theme);
        self.theme_applied = false;
    }
}

impl App for GreeterApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let _ = ui.set_language(mandara_i18n::language().code());
        if !self.theme_applied {
            ui.set_theme(self.configured_theme);
            self.theme_applied = true;
        }
        if !self.clock_waker_started {
            let waker = ui.waker();
            let interval = if self.presentation.clock_seconds {
                std::time::Duration::from_secs(1)
            } else {
                std::time::Duration::from_secs(60)
            };
            std::thread::spawn(move || loop {
                std::thread::sleep(interval);
                waker.wake();
            });
            self.clock_waker_started = true;
        }
        let scale = presentation_scale(ui.available_width()) * accessibility_scale(&self.config);
        let (window_width, window_height) = ui.window_size();
        let composition_height = composition_height(window_width, window_height);
        ui.stack().fill().children(|ui| {
            if let Some(backdrop) = &self.backdrop {
                ui.image(&backdrop.bitmap).size(Sizing::FILL, Sizing::FILL);
            } else {
                let solid = self.presentation.backdrop_solid.unwrap_or(ui.theme().background);
                ui.canvas(Sizing::FILL, Sizing::FILL).paint(move |p| {
                    let (width, height) = p.size();
                    p.rect(CpuiRect::new(0.0, 0.0, width, height), solid);
                });
            }
            if let Some(orbs) = &self.orb_overlay {
                ui.image(orbs).size(Sizing::FILL, Sizing::FILL);
            }
            ui.canvas(Sizing::FILL, Sizing::FILL).paint(|p| {
                let (width, height) = p.size();
                if let Some(tint) = self.presentation.backdrop_tint {
                    p.rect(CpuiRect::new(0.0, 0.0, width, height), tint);
                }
                let mut veil = p.theme().shadow;
                veil.a = effective_backdrop_dim(&self.presentation);
                p.rect(CpuiRect::new(0.0, 0.0, width, height), veil);
                let vignette = self.presentation.backdrop_vignette;
                if vignette > 0.0 {
                    const BANDS: usize = 6;
                    let top_height = height * 0.42;
                    let bottom_height = height * 0.45;
                    for index in 0..BANDS {
                        let share = (index as f32 + 0.5) / BANDS as f32;
                        let top_alpha = vignette_alpha(vignette, share, true);
                        p.rect(
                            CpuiRect::new(0.0, index as f32 * top_height / BANDS as f32, width, top_height / BANDS as f32),
                            Color { r: 0.0, g: 0.0, b: 0.0, a: top_alpha },
                        );
                        let bottom_alpha = vignette_alpha(vignette, share, false);
                        p.rect(
                            CpuiRect::new(
                                0.0,
                                height - bottom_height + index as f32 * bottom_height / BANDS as f32,
                                width,
                                bottom_height / BANDS as f32,
                            ),
                            Color { r: 0.0, g: 0.0, b: 0.0, a: bottom_alpha },
                        );
                    }
                }
                paint_canvas_overlay(p, self.presentation.backdrop_overlay);
            });
            if let Some(overlay) = &self.overlay_layer {
                ui.image(overlay).size(Sizing::FILL, Sizing::FILL);
            }
            if let Some(grain) = &self.grain_overlay {
                ui.image(grain).size(Sizing::FILL, Sizing::FILL);
            }
            let gap = self.presentation.vertical_gap * scale;
            let card_width = self.presentation.card_width * scale;
            let card_appearance = card_appearance(&self.presentation);
            let card_padding = card_appearance.padding * scale;
            let card_radius = card_appearance.radius * scale;
            let card_border = card_appearance.border_width * scale;
            let password_width = self.presentation.password_width * scale;
            let avatar_size = self.presentation.avatar_size * scale;
            let power_size = self.presentation.power_size * scale;
            ui.column().w_fill().h(composition_height).center().gap(gap).children(|ui| {
            if self.presentation.show_banner
                && let Some(banner) = &self.presentation.banner
            {
                ui.row().center().children(|ui| {
                    ui.text(banner).text_size(self.presentation.banner_size * scale).muted();
                });
            }
            if self.presentation.show_logo
                && let Some(logo) = &self.logo
            {
                ui.row().center().children(|ui| {
                    let (width, height) = logo.size();
                    ui.image(logo).size(width as f32 * scale, height as f32 * scale);
                });
            }
            let now = Local::now();
            let clock_format = match (self.presentation.clock_24h, self.presentation.clock_seconds) {
                (true, true) => "%H:%M:%S",
                (true, false) => "%H:%M",
                (false, true) => "%I:%M:%S %p",
                (false, false) => "%I:%M %p",
            };
            let mut clock_color = if self.presentation.clock_tint {
                ui.theme().accent
            } else {
                ui.theme().foreground
            };
            clock_color.a = self.presentation.clock_opacity;
            let mut date_color = ui.theme().muted_foreground;
            date_color.a = self.presentation.date_opacity;
            let clock = now.format(clock_format).to_string();
            let clock_lines = clock_lines(&clock, self.presentation.clock_stacked);
            let date = localized_date(now, &self.presentation.date_format);
            let clock_weight = FontWeight(self.presentation.clock_weight);
            let date_weight = FontWeight(self.presentation.date_weight);
            if self.presentation.show_clock {
                match self.presentation.clock_face {
                    crate::config::ClockFace::Digits => {
                        ui.column().center().gap(0).children(|ui| {
                            for line in &clock_lines {
                                ui.text(line)
                                    .text_size(self.presentation.clock_size * scale)
                                    .text_color(clock_color)
                                    .font_weight(clock_weight);
                            }
                        });
                    }
                    crate::config::ClockFace::Ruler => {
                        let ruler_height = (self.presentation.clock_size * scale * if self.presentation.clock_stacked { 2.1 } else { 1.35 })
                            .clamp(72.0 * scale, 260.0 * scale);
                        let mut ruler_color = ui.theme().border_strong;
                        ruler_color.a = (self.presentation.clock_opacity * 0.8).clamp(0.0, 1.0);
                        ui.row().center().gap(16.0 * scale).children(|ui| {
                            ui.column().items_end().gap(3.0 * scale).children(|ui| {
                                for marker in ["00", "06", "12", "18", "24"] {
                                    ui.text(marker).text_size((self.presentation.date_size * 0.58 * scale).max(8.0)).text_color(date_color).mono();
                                }
                            });
                            ui.container(
                                Style::column()
                                    .w((2.0 * scale).max(1.0))
                                    .h(ruler_height)
                                    .bg(ruler_color)
                                    .rounded((1.0 * scale).max(1.0)),
                            );
                            ui.column().items_start().gap(0).children(|ui| {
                                for line in &clock_lines {
                                    ui.text(line)
                                        .text_size(self.presentation.clock_size * scale)
                                        .text_color(clock_color)
                                        .font_weight(clock_weight)
                                        .mono();
                                }
                                if self.presentation.show_date {
                                    ui.text(&date)
                                        .text_size(self.presentation.date_size * scale)
                                        .text_color(date_color)
                                        .font_weight(date_weight);
                                }
                            });
                        });
                    }
                    crate::config::ClockFace::Halo => {
                        let diameter = (self.presentation.clock_size * scale * 2.15).clamp(132.0 * scale, 440.0 * scale);
                        let accent = ui.theme().accent;
                        let mut surface = ui.theme().surface;
                        surface.a = 0.30;
                        ui.container(
                            Style::column()
                                .w(diameter)
                                .h(diameter)
                                .center()
                                .gap(5.0 * scale)
                                .bg(surface)
                                .border((1.0 * scale).max(1.0), color_alpha(accent, 0.56))
                                .rounded(diameter / 2.0)
                                .ring((4.0 * scale).max(1.0), color_alpha(accent, 0.17))
                                .shadow(26.0 * scale, 0.0, color_alpha(accent, 0.25)),
                        )
                        .children(|ui| {
                            for line in &clock_lines {
                                ui.text(line)
                                    .text_size(self.presentation.clock_size * scale)
                                    .text_color(clock_color)
                                    .font_weight(clock_weight);
                            }
                            if self.presentation.show_date {
                                ui.text(&date)
                                    .text_size(self.presentation.date_size * scale)
                                    .text_color(date_color)
                                    .font_weight(date_weight);
                            }
                        });
                    }
                    crate::config::ClockFace::Vast => {
                        let vast_size = (self.presentation.clock_size * scale * 2.2).clamp(108.0 * scale, 520.0 * scale);
                        let mut vast_color = clock_color;
                        vast_color.a *= 0.34;
                        ui.row().center().children(|ui| {
                            ui.text(&clock)
                                .text_size(vast_size)
                                .text_color(vast_color)
                                .font_weight(clock_weight);
                        });
                    }
                }
            }
            if self.presentation.show_date && !clock_holds_date(self.presentation.clock_face) {
                ui.row().center().children(|ui| {
                    ui.text(&date)
                        .text_size(self.presentation.date_size * scale)
                        .text_color(date_color)
                        .font_weight(date_weight);
                });
            }
            let session_inside = session_in_card(&self.presentation);
            let mut surface = self.presentation.card_fill.unwrap_or(ui.theme().surface);
            let mut border = self.presentation.card_border_color.unwrap_or(ui.theme().border);
            if !card_appearance.draws_panel {
                surface.a = 0.0;
                border.a = 0.0;
            } else {
                if self.presentation.card_fill.is_none() {
                    surface = match self.presentation.card_style {
                        crate::config::CardStyle::Hud => mix_color(ui.theme().background, ui.theme().surface, 0.36),
                        crate::config::CardStyle::Bezel => mix_color(ui.theme().surface, ui.theme().background, 0.28),
                        crate::config::CardStyle::Plain | crate::config::CardStyle::Horizon => surface,
                    };
                    surface.a = self.presentation.card_opacity;
                }
                if self.presentation.card_border_color.is_none() {
                    border = match self.presentation.card_style {
                        crate::config::CardStyle::Hud => color_alpha(ui.theme().accent, 0.7),
                        crate::config::CardStyle::Bezel => color_alpha(ui.theme().foreground, 0.24),
                        crate::config::CardStyle::Plain | crate::config::CardStyle::Horizon => border,
                    };
                }
            }
            if self.presentation.high_contrast && card_appearance.draws_panel {
                surface.a = 1.0;
                border = ui.theme().foreground;
            }
            let mut card_style = Style::column()
                .w(card_width)
                .p(card_padding)
                .gap(gap)
                .items_center()
                .bg(surface)
                .border(card_border, border)
                .rounded(card_radius);
            if card_appearance.ring_width > 0.0 {
                let ring_color = if card_appearance.accent_frame {
                    color_alpha(ui.theme().accent, 0.26)
                } else {
                    color_alpha(ui.theme().foreground, 0.11)
                };
                card_style = card_style.ring(card_appearance.ring_width * scale, ring_color);
            }
            if card_appearance.shadow_blur > 0.0 {
                let shadow = if card_appearance.accent_frame {
                    color_alpha(ui.theme().accent, 0.17)
                } else {
                    color_alpha(ui.theme().shadow, 0.46)
                };
                card_style = card_style.shadow(card_appearance.shadow_blur * scale, 10.0 * scale, shadow);
            }
            ui.container(card_style).children(|ui| {
                // Match the GPUI greeter's login hierarchy: the selected
                // person is the visual focus, with Mandara Login kept as the
                // quiet product label rather than the card's only heading.
                if self.presentation.show_user {
                    let selected_user = self.manual_username.is_none().then(|| self.users.get(self.selected)).flatten();
                    if let Some(user) = selected_user {
                        ui.row().center().children(|ui| {
                            let avatar = ui.avatar(&user.label).size(avatar_size);
                            if let Some(image) = &user.avatar { avatar.image(image); }
                        });
                    }
                    let heading = if self.presentation.show_user_name {
                        selected_user.map_or_else(|| t("Mandara Login").to_string(), |user| user.label.clone())
                    } else {
                        t("Mandara Login").to_string()
                    };
                    ui.row().center().children(|ui| {
                        ui.title(heading);
                    });
                    if self.presentation.show_user_name
                        && let Some(user) = selected_user
                        && user.name != user.label
                    {
                        ui.row().center().children(|ui| {
                            ui.text(user.name.clone()).muted();
                        });
                    }
                }
                if self.demo {
                    ui.container(Style::column().w(password_width)).children(|ui| {
                        ui.alert(t("Demo: no password is checked and no session is started."));
                    });
                }
                let action_label = if self.prompt.is_some() { t("Continue").to_string() } else { t("Sign in").to_string() };
                let mut inline_submit_clicked = false;
                let password_submitted = if self.presentation.show_password {
                    ui.container(Style::column().w(password_width)).children(|ui| {
                    if self.prompt.is_none() && self.presentation.show_users {
                        if let Some(username) = &mut self.manual_username {
                            ui.field(t("Username")).children(|ui| {
                                ui.text_input(username).placeholder(t("Username")).w(password_width).autofocus();
                            });
                            if self.allow_manual_user && !self.users.is_empty()
                                && ui.button(t("Use listed account")).clicked()
                            {
                                self.manual_username = None;
                                self.reset_for_selected_user();
                            }
                        } else {
                            let options = self
                                .users
                                .iter()
                                .enumerate()
                                .map(|(index, user)| (index, user.label.clone()))
                                .collect::<Vec<_>>();
                            let selected_user = self.selected;
                            ui.field(t("User")).children(|ui| {
                                ui.select(&mut self.selected, &options).w(password_width);
                            });
                            if self.selected != selected_user {
                                self.reset_for_selected_user();
                            }
                            if self.allow_manual_user && ui.button(t("Other user")).clicked() {
                                self.use_manual_username();
                            }
                        }
                    }
                    let prompt = self.prompt.clone();
                    let prompt_label = prompt.as_ref().map_or_else(|| t("Password").to_string(), |prompt| prompt.message.clone());
                    let input_placeholder = prompt.as_ref().map_or_else(
                        || self.presentation.password_placeholder.clone(),
                        |prompt| prompt.message.trim_end_matches(':').to_string(),
                    );
                    let password_autofocus = self.manual_username.is_none() || prompt.is_some();
                    let submitted = ui.field(prompt_label).children(|ui| {
                        let secret = prompt.as_ref().is_none_or(|prompt| prompt.secret);
                        let inline_submit = matches!(
                            self.presentation.password_submit,
                            crate::config::SubmitButton::Inside | crate::config::SubmitButton::Beside
                        );
                        let reveal_visible = secret && self.presentation.password_reveal_toggle;
                        if inline_submit || reveal_visible {
                            ui.row().gap(8).children(|ui| {
                                let submit_visible = inline_submit
                                    && (self.presentation.password_submit == crate::config::SubmitButton::Beside
                                        || !self.password.is_empty());
                                let control_count = usize::from(reveal_visible) + usize::from(submit_visible);
                                let submitted = password_input(
                                    ui,
                                    &mut self.password,
                                    &input_placeholder,
                                    (password_width - 52.0 * scale * control_count as f32).max(100.0 * scale),
                                    self.presentation.password_large,
                                    secret && !self.password_revealed,
                                    password_autofocus,
                                );
                                if reveal_visible {
                                    let label = if self.password_revealed {
                                        t("Hide password").to_string()
                                    } else {
                                        t("Show password").to_string()
                                    };
                                    let icon = if self.password_revealed { IconName::EyeOff } else { IconName::Eye };
                                    if ui.button(label.clone()).icon(icon).icon_only().tooltip(label).clicked() {
                                        self.password_revealed = !self.password_revealed;
                                    }
                                }
                                if submit_visible {
                                    let button = ui
                                        .button(action_label.clone())
                                        .primary()
                                        .icon(IconName::ChevronRight)
                                        .icon_only()
                                        .tooltip(action_label.clone());
                                    inline_submit_clicked = if self.presentation.password_submit == crate::config::SubmitButton::Inside {
                                        button.small().clicked()
                                    } else {
                                        button.clicked()
                                    };
                                }
                                submitted
                            })
                        } else {
                            password_input(
                                ui,
                                &mut self.password,
                                &input_placeholder,
                                password_width,
                                self.presentation.password_large,
                                secret,
                                password_autofocus,
                            )
                        }
                    });
                    if session_inside {
                        session_picker(
                            ui,
                            &mut self.selected_session,
                            &self.session_data,
                            password_width,
                            self.presentation.session_style,
                        );
                    }
                    submitted
                    })
                } else {
                    false
                };
                let sign_in_clicked = if self.presentation.show_password {
                    match self.presentation.password_submit {
                        crate::config::SubmitButton::Inside | crate::config::SubmitButton::Beside => inline_submit_clicked,
                        crate::config::SubmitButton::Hidden => false,
                        crate::config::SubmitButton::Pill => ui.row().center().children(|ui| {
                            ui.button(action_label).primary().w(password_width).clicked()
                        }),
                    }
                } else {
                    false
                };
                if submit_requested(password_submitted, sign_in_clicked) {
                    let user = self.login_name();
                    if user.is_empty() {
                        self.status = t("Enter a user name").to_string();
                        return;
                    }
                    let mut conversation = match self.conversation.take() {
                        Some(conversation) => conversation,
                        None => match transport::from_env(!self.demo) {
                            Ok(transport) => Conversation::new(transport),
                            Err(error) => {
                                self.status = error.to_string();
                                return;
                            }
                        },
                    };
                    let answer = self.take_password_answer();
                    let (step, notes) = advance_authentication(&mut conversation, &user, answer, &mut self.prompt);
                    let mut status = notes.info;
                    status.extend(notes.errors);
                    self.status = match step {
                        Step::Authenticated if self.demo => t("Demo: credentials accepted; no session started.").to_string(),
                        Step::Authenticated => {
                            let (_, command, env) = self.session_data.get(self.selected_session).cloned().unwrap_or_default();
                            match conversation.start(crate::handoff::wrap_command(&command), env) {
                                Ok(()) => match self.save_successful_selection() {
                                    Ok(()) => t("Session start accepted; the handoff helper will exec it.").to_string(),
                                    Err(error) => format!("{}: {error}", t("Session was accepted, but the selection could not be saved")),
                                },
                                Err(error) => format!("{}: {error}", t("Session start failed")),
                            }
                        }
                        Step::Denied(message) => format!("{}: {message}", t("Login denied")),
                        Step::Prompt { .. } => status.join("\n"),
                        Step::Failed(message) => format!("{}: {message}", t("Login failed")),
                    };
                    self.conversation = Some(conversation);
                }
                if self.presentation.show_keyboard || self.presentation.show_power {
                    ui.row().center().gap(8).children(|ui| {
                    if self.presentation.show_keyboard {
                        let keyboard_icon_size = (power_size * 0.35).clamp(12.0, 18.0);
                        let keyboard_color = ui.theme().muted_foreground;
                        ui.icon(IconName::Keyboard).size(keyboard_icon_size).text_color(keyboard_color);
                        ui.text(self.presentation.keyboard_layout.clone()).muted();
                    }
                    for action in PowerAction::ALL.into_iter().filter(|action| {
                        self.presentation.show_power && self.presentation.power_enabled(*action)
                    }) {
                        let label = action.label();
                        let mut button = ui.button(label.clone()).icon(power_icon(action));
                        button = match self.presentation.power_style {
                            crate::config::PowerStyle::Soft => button,
                            crate::config::PowerStyle::Outlined => button.outline(),
                            crate::config::PowerStyle::Tonal => button.primary(),
                        };
                        button = if power_size <= 38.0 {
                            button.small()
                        } else if power_size >= 48.0 {
                            button.large()
                        } else {
                            button
                        };
                        if !self.presentation.power_labels {
                            button = button.icon_only().tooltip(label);
                        }
                        if button.clicked() {
                            self.status = match self.power.start(action) {
                                Ok(_) => t("Power action sent.").to_string(),
                                Err(error) => error,
                            };
                        }
                    }
                    });
                }
                if !self.status.is_empty() {
                    ui.row().center().children(|ui| {
                        ui.text(self.status.clone()).muted();
                    });
                }
            });
            if !session_inside && self.presentation.show_session {
                ui.row().center().children(|ui| {
                    session_picker(
                        ui,
                        &mut self.selected_session,
                        &self.session_data,
                        password_width,
                        self.presentation.session_style,
                    );
                });
            }
            });
            if self.presentation.show_themes && !theme_choices(&self.config).is_empty() {
                let preset = self.config.theme.preset.clone();
                ui.container(Style::row().fill().items_start().justify_end().p(28.0 * scale)).children(|ui| {
                    let label = format!("Theme: {preset}");
                    if ui.button(label.clone()).icon(IconName::Settings).icon_only().outline().tooltip(label).clicked() {
                        self.next_theme();
                    }
                });
            }
        });
    }
}

const DEFAULT_LOGO: &[u8] = include_bytes!("../../../assets/brand/mandara-login-256.png");
const MAX_LOGO_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LOGO_SIDE: u32 = 2_048;
const MAX_LOGO_ALLOC: u64 = 32 * 1024 * 1024;

/// Loads the precompiled Mandara mark, or a trusted administrator-selected
/// image, once at startup.  The external path is bounded independently from
/// wallpapers because a login logo should never require a full-screen image
/// allocation.
fn load_logo(config: &crate::config::GreeterConfig, theme: &cpui::Theme) -> Option<Bitmap> {
    let path = config.logo.path.trim();
    let default_mark = path.is_empty();
    let image = if default_mark {
        image::load_from_memory(DEFAULT_LOGO).ok()?
    } else {
        load_logo_path(Path::new(path))?
    };
    let size = config.logo.size.clamp(16.0, 256.0).round() as u32;
    let image = image.thumbnail(size, size).to_rgba8();
    let (width, height) = image.dimensions();
    let mut rgba = image.into_raw();
    let opacity = config.logo.opacity.clamp(0.0, 1.0);
    let (pixels, remainder) = rgba.as_chunks_mut::<4>();
    debug_assert!(remainder.is_empty());
    for pixel in pixels {
        if default_mark && config.logo.accent {
            let luminance = (0.2126 * f32::from(pixel[0]) + 0.7152 * f32::from(pixel[1]) + 0.0722 * f32::from(pixel[2])) / 255.0;
            let lightness = 0.48 + 0.52 * luminance;
            pixel[0] = (theme.accent.r * lightness * 255.0).round() as u8;
            pixel[1] = (theme.accent.g * lightness * 255.0).round() as u8;
            pixel[2] = (theme.accent.b * lightness * 255.0).round() as u8;
        }
        pixel[3] = (f32::from(pixel[3]) * opacity).round() as u8;
    }
    Bitmap::from_rgba(width, height, rgba)
}

fn load_logo_path(path: &Path) -> Option<image::DynamicImage> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_LOGO_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_LOGO_SIDE);
    limits.max_image_height = Some(MAX_LOGO_SIDE);
    limits.max_alloc = Some(MAX_LOGO_ALLOC);
    reader.limits(limits);
    reader.decode().ok()
}

const MAX_BACKDROP_BYTES: u64 = 32 * 1024 * 1024;
const MAX_BACKDROP_SIDE: u32 = 4_096;
const MAX_BACKDROP_ALLOC: u64 = 96 * 1024 * 1024;
const MAX_BACKDROP_SIZE: (u32, u32) = (3_200, 1_800);

fn backdrop_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (MAX_BACKDROP_SIZE.0 as f32 / width.max(1) as f32)
        .min(MAX_BACKDROP_SIZE.1 as f32 / height.max(1) as f32)
        .min(1.0);
    ((width as f32 * scale).round() as u32, (height as f32 * scale).round() as u32)
}

/// The original greeter fades its top edge from 70% black and bottom edge to
/// 95% black. CPUI currently has no gradient primitive, so the renderer uses
/// a few translucent bands with these same endpoints.
fn vignette_alpha(strength: f32, edge_share: f32, top: bool) -> f32 {
    let strength = strength.clamp(0.0, 1.0);
    let edge_share = edge_share.clamp(0.0, 1.0);
    let factor = if top { 0.7 * (1.0 - edge_share) } else { 0.95 * edge_share };
    strength * factor
}

const BACKDROP_EFFECT_SIZE: (u32, u32) = (960, 540);

/// Returns the one RGBA overlay that needs soft, filled light. The other
/// shared overlay modes are crisp line work and stay in the canvas painter.
fn backdrop_overlay(theme: &cpui::Theme, overlay: crate::config::Overlay) -> Option<Bitmap> {
    (overlay == crate::config::Overlay::Prism).then(|| prism_overlay(theme))
}

/// A still version of the original Prism sky. Its deep ink wash and wide
/// glows are generated once, so the login screen does not animate just to
/// keep its background attractive.
fn prism_overlay(theme: &cpui::Theme) -> Bitmap {
    let (width, height) = BACKDROP_EFFECT_SIZE;
    let colors = [theme.accent, theme.selection, theme.success, theme.warning].map(lighten_orb);
    let specs = [
        (0.16, 0.84, 0.40, 0, 0.34),
        (0.92, 0.10, 0.48, 1, 0.62),
        (0.68, 1.00, 0.42, 2, 0.52),
        (0.46, 0.00, 0.38, 3, 0.46),
    ];
    let extent = width.max(height) as f32;
    let ink = Color {
        r: theme.background.r * 0.35,
        g: theme.background.g * 0.35,
        b: theme.background.b * 0.45,
        a: 1.0,
    };
    let mut rgba = vec![0; width as usize * height as usize * 4];
    for y in 0..height {
        let wash = 0.12 + 0.43 * y as f32 / (height - 1) as f32;
        for x in 0..width {
            let pixel = &mut rgba[((y * width + x) as usize) * 4..][..4];
            composite(pixel, ink, wash);
            for (center_x, center_y, radius, color, alpha) in specs {
                let radius = radius * extent;
                let distance = ((x as f32 - center_x * width as f32).powi(2)
                    + (y as f32 - center_y * height as f32).powi(2))
                .sqrt();
                let falloff = (1.0 - distance / radius).clamp(0.0, 1.0).powi(2);
                composite(pixel, colors[color], falloff * alpha);
            }
        }
    }
    Bitmap::from_rgba(width, height, rgba).expect("a correctly sized Prism RGBA layer")
}

/// Draws the configured line-based overlay above the shared tint, dim and
/// vignette layers. Prism is an image layer and intentionally does nothing
/// here.
fn paint_canvas_overlay(p: &mut cpui::Painter<'_>, overlay: crate::config::Overlay) {
    match overlay {
        crate::config::Overlay::None | crate::config::Overlay::Prism => {}
        crate::config::Overlay::Hud => paint_hud_overlay(p),
        crate::config::Overlay::Horizon => paint_horizon_overlay(p),
    }
}

fn paint_hud_overlay(p: &mut cpui::Painter<'_>) {
    let (width, height) = p.size();
    let unit = (width.min(height) / 18.0).clamp(32.0, 64.0);
    let foreground = p.theme().foreground;
    let grid = color_alpha(foreground, 0.045);
    let frame = color_alpha(foreground, 0.34);
    let tick = color_alpha(foreground, 0.22);
    let hair = 1.0;
    let mut x = unit;
    while x < width {
        p.line((x, 0.0), (x, height), hair, grid);
        x += unit;
    }
    let mut y = unit;
    while y < height {
        p.line((0.0, y), (width, y), hair, grid);
        y += unit;
    }

    let inset = (unit * 0.56).clamp(20.0, 36.0);
    let arm = (unit * 0.52).clamp(18.0, 32.0);
    for (x, y, dx, dy) in [
        (inset, inset, 1.0, 1.0),
        (width - inset, inset, -1.0, 1.0),
        (inset, height - inset, 1.0, -1.0),
        (width - inset, height - inset, -1.0, -1.0),
    ] {
        p.line((x, y), (x + arm * dx, y), hair, frame);
        p.line((x, y), (x, y + arm * dy), hair, frame);
    }

    let pitch = (unit * 0.24).clamp(10.0, 16.0);
    let start = inset + arm + pitch;
    let mut index = 0;
    let mut ruler_y = start;
    while ruler_y < height - start {
        let length = if index % 5 == 0 { unit * 0.34 } else { unit * 0.18 };
        p.line((inset, ruler_y), (inset + length, ruler_y), hair, tick);
        ruler_y += pitch;
        index += 1;
    }
    let mut index = 0;
    let mut ruler_x = start;
    while ruler_x < width * 0.55 {
        let length = if index % 5 == 0 { unit * 0.34 } else { unit * 0.18 };
        p.line((ruler_x, height - inset), (ruler_x, height - inset - length), hair, tick);
        ruler_x += pitch;
        index += 1;
    }
}

fn paint_horizon_overlay(p: &mut cpui::Painter<'_>) {
    const BANDS: usize = 16;
    let (width, height) = p.size();
    let (top, bottom) = if p.theme().is_dark() {
        (
            Color { r: 0.025, g: 0.035, b: 0.060, a: 1.0 },
            Color { r: 0.005, g: 0.010, b: 0.020, a: 1.0 },
        )
    } else {
        (
            Color { r: 0.97, g: 0.95, b: 0.90, a: 1.0 },
            Color { r: 0.75, g: 0.72, b: 0.66, a: 1.0 },
        )
    };
    for index in 0..BANDS {
        let share = (index as f32 + 0.5) / BANDS as f32;
        p.rect(
            CpuiRect::new(0.0, index as f32 * height / BANDS as f32, width, height / BANDS as f32 + 1.0),
            mix_color(top, bottom, share),
        );
    }
    let line_y = height * 0.618;
    p.line((0.0, line_y), (width, line_y), 1.0, color_alpha(p.theme().accent, 0.42));
}

fn color_alpha(mut color: Color, alpha: f32) -> Color {
    color.a = alpha.clamp(0.0, 1.0);
    color
}

fn mix_color(from: Color, to: Color, share: f32) -> Color {
    let share = share.clamp(0.0, 1.0);
    Color {
        r: from.r + (to.r - from.r) * share,
        g: from.g + (to.g - from.g) * share,
        b: from.b + (to.b - from.b) * share,
        a: from.a + (to.a - from.a) * share,
    }
}

/// A cached version of the original greeter's nearly transparent noise.
///
/// The source uses an RGBA texture with alpha three or four out of 255. The
/// CPUI copy keeps that tiny-alpha characteristic and scales one fixed
/// texture rather than allocating an image on every redraw.
fn grain_overlay(strength: f32) -> Option<Bitmap> {
    let strength = strength.clamp(0.0, 1.0);
    if strength <= 0.0 {
        return None;
    }
    let (width, height) = BACKDROP_EFFECT_SIZE;
    let mut state: u32 = 0x9E37_79B9;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for _ in 0..width as usize * height as usize {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        let value = if state & 1 == 0 { 255 } else { 0 };
        let alpha = ((4 - ((state >> 8) & 1)) as f32 * strength).round() as u8;
        rgba.extend([value, value, value, alpha]);
    }
    Bitmap::from_rgba(width, height, rgba)
}

/// The original GPUI orbs drift over tens of seconds. CPUI deliberately
/// renders a still frame of the same four palette-coloured glows: it preserves
/// the configured atmosphere without a permanent animation or redraw loop.
fn orb_overlay(theme: &cpui::Theme, intensity: f32) -> Option<Bitmap> {
    let intensity = intensity.clamp(0.0, 1.0);
    if intensity <= 0.0 {
        return None;
    }
    let (width, height) = BACKDROP_EFFECT_SIZE;
    let extent = width.max(height) as f32;
    let colors = [theme.accent, theme.selection, theme.success, theme.warning].map(lighten_orb);
    let specs = [
        (0.18, 0.72, 0.16, 0),
        (0.83, 0.62, 0.12, 1),
        (0.62, 0.18, 0.10, 2),
        (0.36, 0.40, 0.07, 3),
    ];
    let mut rgba = vec![0; width as usize * height as usize * 4];
    for y in 0..height {
        for x in 0..width {
            let pixel = &mut rgba[((y * width + x) as usize) * 4..][..4];
            for (center_x, center_y, radius, color) in specs {
                let radius = radius * extent;
                let distance = ((x as f32 - center_x * width as f32).powi(2)
                    + (y as f32 - center_y * height as f32).powi(2))
                .sqrt();
                let falloff = (1.0 - distance / radius).clamp(0.0, 1.0).powi(2);
                composite(pixel, colors[color], falloff * 0.32 * intensity);
            }
        }
    }
    Bitmap::from_rgba(width, height, rgba)
}

fn lighten_orb(color: Color) -> Color {
    Color {
        r: color.r + (1.0 - color.r) * 0.45,
        g: color.g + (1.0 - color.g) * 0.45,
        b: color.b + (1.0 - color.b) * 0.45,
        a: 1.0,
    }
}

/// Alpha-composites one non-premultiplied RGBA source colour into a pixel.
fn composite(pixel: &mut [u8], source: Color, alpha: f32) {
    let source_alpha = (source.a * alpha).clamp(0.0, 1.0);
    if source_alpha <= 0.0 {
        return;
    }
    let destination_alpha = f32::from(pixel[3]) / 255.0;
    let output_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
    for (index, source_channel) in [source.r, source.g, source.b].into_iter().enumerate() {
        let destination = f32::from(pixel[index]) / 255.0;
        let output = (source_channel * source_alpha + destination * destination_alpha * (1.0 - source_alpha)) / output_alpha;
        pixel[index] = (output * 255.0).round() as u8;
    }
    pixel[3] = (output_alpha * 255.0).round() as u8;
}

/// Matches the original greeter's inexpensive still-image softening: work
/// on a quarter-size image and let the compositor scale it for the output.
/// It runs once while the greeter starts, never in the frame loop.
fn soften_backdrop(image: image::DynamicImage, blur: f32) -> image::RgbaImage {
    let blur = blur.clamp(0.0, 1.0);
    if blur <= 0.01 {
        return image.to_rgba8();
    }
    image
        .resize(
            (image.width() / 4).max(16),
            (image.height() / 4).max(9),
            image::imageops::FilterType::Triangle,
        )
        .blur(0.5 + blur * 9.0)
        .to_rgba8()
}

fn shared_wallpapers(users: &[user_source::User], enabled: bool, directory: &Path) -> HashMap<String, PathBuf> {
    if !enabled {
        return HashMap::new();
    }
    users
        .iter()
        .filter_map(|user| {
            mandara_config::paths::shared_login_wallpaper(directory, &user.name, user.uid)
                .map(|wallpaper| (user.name.clone(), wallpaper))
        })
        .collect()
}

fn load_backdrop(config: &crate::config::GreeterConfig, demo: bool) -> Option<LoadedBackdrop> {
    load_backdrop_with_preferred(config, demo, None)
}

/// Loads the selected account's ownership-validated wallpaper first, then
/// falls back to the configured wallpaper list when it is absent or corrupt.
fn load_backdrop_with_preferred(
    config: &crate::config::GreeterConfig,
    demo: bool,
    preferred: Option<&Path>,
) -> Option<LoadedBackdrop> {
    if config.background.mode == crate::config::BackgroundMode::Solid {
        return None;
    }
    let mut images = crate::config::list_images(&config.image_dirs(demo));
    crate::config::apply_playlist(&mut images, &config.background.playlist);
    preferred
        .into_iter()
        .chain(images.iter().map(PathBuf::as_path))
        .find_map(|path| load_backdrop_path(path, config.background.blur, config.theme.from_wallpaper))
}

fn load_backdrop_path(path: &Path, blur: f32, seed_colors: bool) -> Option<LoadedBackdrop> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BACKDROP_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_BACKDROP_SIDE);
    limits.max_image_height = Some(MAX_BACKDROP_SIDE);
    limits.max_alloc = Some(MAX_BACKDROP_ALLOC);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let seed = seed_colors
        .then(|| mandara_theme::material::extract_seeds_from_image(&image, 1).ok())
        .flatten()
        .and_then(|seeds| seeds.first().map(|seed| seed.color));
    let (width, height) = backdrop_size(image.width(), image.height());
    let image = if (width, height) == (image.width(), image.height()) {
        image
    } else {
        image.resize(width, height, image::imageops::FilterType::Triangle)
    };
    let image = soften_backdrop(image, blur);
    let bitmap = Bitmap::from_rgba(image.width(), image.height(), image.into_raw())?;
    Some(LoadedBackdrop { bitmap, seed })
}

pub fn options() -> cpui::Options {
    let (light, dark) = theme::themes();
    cpui::Options::new("Mandara Login").size(1_920, 1_080).fullscreen(true).themes(light, dark)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::greetd::{AuthMessageType, Request, Response};
    use std::collections::VecDeque;

    struct Script(VecDeque<Response>);

    impl Transport for Script {
        fn roundtrip(&mut self, _request: &Request) -> io::Result<Response> {
            Ok(self.0.pop_front().expect("scripted greetd response"))
        }
    }

    #[test]
    fn demo_starts_with_a_labelled_fixture_user() {
        let app = GreeterApp::default();
        assert!(app.demo);
        assert_eq!(app.users.len(), 1);
        assert_eq!(app.users[0].label, "Demo user");
    }

    #[test]
    fn greeter_starts_from_the_full_hd_reference_surface() {
        let options = options();
        assert!(options.fullscreen);
        assert_eq!(options.size, (1_920.0, 1_080.0));
    }

    #[test]
    fn configured_user_list_hides_accounts_and_supports_manual_login() {
        let users = vec![
            User { name: "alice".into(), label: "Alice".into(), avatar: None },
            User { name: "bob".into(), label: "Bob".into(), avatar: None },
            User { name: "guest".into(), label: "Guest".into(), avatar: None },
        ];
        let state = session_source::GreeterState { last_user: Some("bob".into()), ..Default::default() };
        let config = crate::config::UserConfig { hidden: vec!["guest".into()], ..Default::default() };

        let (listed, manual) = configured_users(users.clone(), &config, &state);
        assert_eq!(listed.iter().map(|user| user.name.as_str()).collect::<Vec<_>>(), ["alice", "bob"]);
        assert!(!manual);

        let last_user = crate::config::UserConfig { list: crate::config::UserList::LastUser, ..config.clone() };
        let (listed, manual) = configured_users(users.clone(), &last_user, &state);
        assert_eq!(listed.iter().map(|user| user.name.as_str()).collect::<Vec<_>>(), ["bob"]);
        assert!(!manual);

        let manual_user = crate::config::UserConfig { list: crate::config::UserList::Manual, ..config };
        let (listed, manual) = configured_users(users, &manual_user, &state);
        assert!(listed.is_empty());
        assert!(manual);
    }

    #[test]
    fn manual_username_never_falls_back_to_a_listed_account() {
        let app = GreeterApp { manual_username: Some("  ".into()), ..Default::default() };
        assert!(app.login_name().is_empty());

        let app = GreeterApp { manual_username: Some("  alice  ".into()), ..Default::default() };
        assert_eq!(app.login_name(), "alice");
    }

    #[test]
    fn reset_authentication_conceals_a_revealed_password() {
        let mut app = GreeterApp {
            password: "secret".into(),
            password_revealed: true,
            ..Default::default()
        };

        app.reset_authentication();

        assert!(app.password.is_empty());
        assert!(!app.password_revealed);
    }

    #[test]
    fn submitting_a_password_conceals_the_next_secret_prompt() {
        let mut app = GreeterApp {
            password: "secret".into(),
            password_revealed: true,
            ..Default::default()
        };

        assert_eq!(app.take_password_answer(), "secret");
        assert!(app.password.is_empty());
        assert!(!app.password_revealed);
    }

    #[test]
    fn user_switch_restores_and_saves_a_remembered_session() {
        let dir = tempfile::tempdir().expect("temporary state directory");
        let mut app = GreeterApp {
            users: vec![
                User { name: "alice".into(), label: "Alice".into(), avatar: None },
                User { name: "bob".into(), label: "Bob".into(), avatar: None },
            ],
            session_ids: vec!["mandara".into(), "niri".into()],
            selected: 1,
            password: "secret".into(),
            status: "stale message".into(),
            state: session_source::GreeterState {
                sessions: [("bob".into(), "niri".into())].into_iter().collect(),
                ..Default::default()
            },
            state_path: dir.path().join("state.toml"),
            default_session: 0,
            ..Default::default()
        };

        app.reset_for_selected_user();

        assert_eq!(app.selected_session, 1);
        assert!(app.password.is_empty());
        assert!(app.status.is_empty());
        app.save_successful_selection().expect("save selected session");

        let saved = session_source::GreeterState::load(&app.state_path);
        assert_eq!(saved.last_user.as_deref(), Some("bob"));
        assert_eq!(saved.sessions.get("bob").map(String::as_str), Some("niri"));
    }

    #[test]
    fn presentation_uses_the_shared_card_or_password_width() {
        let mut config = crate::config::GreeterConfig::default();
        config.password.width = 512.0;
        config.card.enabled = false;
        assert_eq!(Presentation::from_config(&config).card_width, 512.0);

        config.card.enabled = true;
        config.card.width = 640.0;
        config.card.padding = 40.0;
        let presentation = Presentation::from_config(&config);
        assert_eq!(presentation.card_width, 640.0);
        assert_eq!(presentation.vertical_gap, 22.0);
        assert_eq!(presentation.avatar_size, config.user.avatar_size);
        assert_eq!(presentation.backdrop_dim, config.background.dim);
        config.background.vignette = 0.25;
        assert_eq!(Presentation::from_config(&config).backdrop_vignette, 0.25);
        config.background.grain = 0.35;
        config.background.orbs = true;
        config.background.orb_intensity = 0.6;
        config.background.overlay = crate::config::Overlay::Prism;
        let presentation = Presentation::from_config(&config);
        assert_eq!(presentation.backdrop_grain, 0.35);
        assert_eq!(presentation.backdrop_orb_intensity, 0.6);
        assert_eq!(presentation.backdrop_overlay, crate::config::Overlay::Prism);
        assert_eq!(presentation.card_radius, config.card.radius);
        assert_eq!(presentation.password_width, config.password.width);
        config.background.solid = "#010203".into();
        config.background.tint = "#ff0000".into();
        config.background.tint_strength = 0.25;
        let presentation = Presentation::from_config(&config);
        assert_eq!(presentation.backdrop_solid.unwrap().b, 3.0 / 255.0);
        assert_eq!(presentation.backdrop_tint.unwrap().a, 0.25);
        assert_eq!(presentation.clock_size, config.clock.size);
        config.clock.tint = true;
        config.clock.opacity = 0.72;
        config.date.opacity = 0.61;
        let presentation = Presentation::from_config(&config);
        assert!(presentation.clock_tint);
        assert_eq!(presentation.clock_opacity, 0.72);
        assert_eq!(presentation.date_opacity, 0.61);

        config.clock.face = crate::config::ClockFace::Ruler;
        config.clock.stacked = true;
        config.clock.weight = 340;
        config.date.weight = 530;
        let presentation = Presentation::from_config(&config);
        assert_eq!(presentation.clock_face, crate::config::ClockFace::Ruler);
        assert!(presentation.clock_stacked);
        assert_eq!(presentation.clock_weight, 340);
        assert_eq!(presentation.date_weight, 530);
        config.card.fill = "#123456".into();
        config.card.opacity = 0.4;
        config.card.session_inside = false;
        assert_eq!(Presentation::from_config(&config).card_fill.unwrap().a, 0.4);
        config.card.fill.clear();
        assert_eq!(Presentation::from_config(&config).card_opacity, 0.4);
        assert!(!Presentation::from_config(&config).session_inside);
        assert!(!session_in_card(&Presentation::from_config(&config)));

        config.card.session_inside = true;
        assert!(session_in_card(&Presentation::from_config(&config)));
        config.card.enabled = false;
        assert!(!session_in_card(&Presentation::from_config(&config)));
        config.session.style = crate::config::SessionStyle::Chip;
        assert_eq!(Presentation::from_config(&config).session_style, crate::config::SessionStyle::Chip);

        config.date.format = "%Y/%m/%d".into();
        assert_eq!(Presentation::from_config(&config).date_format, "%Y/%m/%d");

        config.banner.text = "Authorized use only".into();
        config.banner.size = 18.0;
        let presentation = Presentation::from_config(&config);
        assert_eq!(presentation.banner.as_deref(), Some("Authorized use only"));
        assert_eq!(presentation.banner_size, 18.0);

        config.keyboard.layout = "fr".into();
        assert_eq!(Presentation::from_config(&config).keyboard_layout, "FR");

        config.password.placeholder = "Password for Mandara".into();
        assert_eq!(Presentation::from_config(&config).password_placeholder, "Password for Mandara");

        config.user.show_name = false;
        assert!(!Presentation::from_config(&config).show_user_name);

        config.password.submit = crate::config::SubmitButton::Hidden;
        assert_eq!(Presentation::from_config(&config).password_submit, crate::config::SubmitButton::Hidden);

        config.password.reveal_toggle = false;
        assert!(!Presentation::from_config(&config).password_reveal_toggle);
    }

    #[test]
    fn card_styles_map_to_distinct_cpui_appearances() {
        let mut config = crate::config::GreeterConfig::default();
        config.card.enabled = true;
        config.card.padding = 24.0;
        config.card.radius = 28.0;
        config.card.border = 1.0;

        let plain = card_appearance(&Presentation::from_config(&config));
        assert!(plain.draws_panel);
        assert_eq!(plain.padding, 24.0);
        assert_eq!(plain.radius, 28.0);
        assert_eq!(plain.ring_width, 0.0);

        config.card.style = crate::config::CardStyle::Hud;
        let hud = card_appearance(&Presentation::from_config(&config));
        assert!(hud.draws_panel);
        assert!(hud.accent_frame);
        assert_eq!(hud.radius, 2.0);
        assert!(hud.border_width >= 1.0);

        config.card.style = crate::config::CardStyle::Bezel;
        let bezel = card_appearance(&Presentation::from_config(&config));
        assert!(bezel.draws_panel);
        assert!(bezel.ring_width > 0.0);
        assert!(bezel.padding > plain.padding);
        assert!(bezel.shadow_blur > plain.shadow_blur);

        config.card.style = crate::config::CardStyle::Horizon;
        let horizon_presentation = Presentation::from_config(&config);
        let horizon = card_appearance(&horizon_presentation);
        assert!(!horizon.draws_panel);
        assert!(!session_in_card(&horizon_presentation));
    }

    #[test]
    fn presentation_honors_shared_layout_visibility() {
        let mut config = crate::config::GreeterConfig::default();
        for element in [
            crate::config::Element::Banner,
            crate::config::Element::Logo,
            crate::config::Element::Clock,
            crate::config::Element::Date,
            crate::config::Element::User,
            crate::config::Element::Users,
            crate::config::Element::Password,
            crate::config::Element::Session,
            crate::config::Element::Keyboard,
            crate::config::Element::Power,
        ] {
            config.placement_mut(element).visible = false;
        }

        let presentation = Presentation::from_config(&config);
        assert!(!presentation.show_banner);
        assert!(!presentation.show_logo);
        assert!(!presentation.show_clock);
        assert!(!presentation.show_date);
        assert!(!presentation.show_user);
        assert!(!presentation.show_users);
        assert!(!presentation.show_password);
        assert!(!presentation.show_session);
        assert!(!presentation.show_keyboard);
        assert!(!presentation.show_power);
    }

    #[test]
    fn hidden_layout_controls_are_not_exposed_offscreen() {
        let (light, _) = crate::theme::themes();
        let mut target = cpui::Offscreen::new(1366.0, 768.0, 1.0).expect("offscreen target");
        let mut context = cpui::Context::new(light);
        let mut app = GreeterApp::default();
        app.presentation.show_users = false;
        app.presentation.show_password = false;
        app.presentation.show_session = false;

        assert!(context.frame(&mut target, &mut app).drawn);
        let accessibility = context.accessibility();
        assert!(
            accessibility.nodes.iter().all(|(_, node)| {
                !matches!(node.role(), cpui::accesskit::Role::PasswordInput | cpui::accesskit::Role::ComboBox)
            }),
            "hidden credential and session controls must not remain in the accessibility tree"
        );
    }

    #[test]
    fn card_styles_render_distinct_native_compositions() {
        let (light, _) = crate::theme::themes();
        let render = |style| {
            let mut target = cpui::Offscreen::new(1366.0, 768.0, 1.0).expect("offscreen target");
            let mut context = cpui::Context::new(light);
            let mut app = GreeterApp::default();
            app.presentation.card_enabled = true;
            app.presentation.card_style = style;
            assert!(context.frame(&mut target, &mut app).drawn, "{style:?} must render");
            target.snapshot().pixels.clone()
        };

        let plain = render(crate::config::CardStyle::Plain);
        let hud = render(crate::config::CardStyle::Hud);
        let bezel = render(crate::config::CardStyle::Bezel);
        let horizon = render(crate::config::CardStyle::Horizon);

        assert_ne!(plain, hud, "HUD must not collapse to the plain panel");
        assert_ne!(plain, bezel, "Bezel must not collapse to the plain panel");
        assert_ne!(plain, horizon, "Horizon must not draw a plain panel");
    }

    #[test]
    fn clock_faces_render_distinct_native_compositions() {
        let (light, _) = crate::theme::themes();
        let render = |face| {
            let mut target = cpui::Offscreen::new(1_366.0, 768.0, 1.0).expect("offscreen target");
            let mut context = cpui::Context::new(light);
            let mut app = GreeterApp::default();
            app.presentation.clock_face = face;
            app.presentation.clock_stacked = true;
            assert!(context.frame(&mut target, &mut app).drawn, "{face:?} clock must render");
            target.snapshot().pixels.clone()
        };

        let digits = render(crate::config::ClockFace::Digits);
        let ruler = render(crate::config::ClockFace::Ruler);
        let halo = render(crate::config::ClockFace::Halo);
        let vast = render(crate::config::ClockFace::Vast);

        assert_ne!(digits, ruler, "ruler clock must not collapse to digits");
        assert_ne!(digits, halo, "halo clock must not collapse to digits");
        assert_ne!(digits, vast, "vast clock must not collapse to digits");
    }

    #[test]
    fn presentation_only_exposes_configured_power_actions() {
        let mut config = crate::config::GreeterConfig::default();
        config.power.suspend = false;
        config.power.reboot = true;
        config.power.poweroff = false;

        let presentation = Presentation::from_config(&config);
        assert!(!presentation.power_enabled(PowerAction::Suspend));
        assert!(presentation.power_enabled(PowerAction::Reboot));
        assert!(!presentation.power_enabled(PowerAction::PowerOff));
    }

    #[test]
    fn presentation_preserves_power_button_tokens() {
        let mut config = crate::config::GreeterConfig::default();
        config.power.labels = false;
        config.power.style = crate::config::PowerStyle::Outlined;
        config.power.size = 52.0;

        let presentation = Presentation::from_config(&config);
        assert!(!presentation.power_labels);
        assert_eq!(presentation.power_style, crate::config::PowerStyle::Outlined);
        assert_eq!(presentation.power_size, 52.0);
    }

    #[test]
    fn every_password_submit_style_renders_with_a_value() {
        for submit in [
            crate::config::SubmitButton::Inside,
            crate::config::SubmitButton::Beside,
            crate::config::SubmitButton::Hidden,
            crate::config::SubmitButton::Pill,
        ] {
            let (light, _) = crate::theme::themes();
            let mut target = cpui::Offscreen::new(1366.0, 768.0, 1.0).expect("offscreen target");
            let mut context = cpui::Context::new(light);
            let mut app = GreeterApp { password: "probe".into(), ..Default::default() };
            app.presentation.password_submit = submit;

            assert!(context.frame(&mut target, &mut app).drawn, "{submit:?} submit style must render");
        }
    }

    #[test]
    fn session_styles_render_distinct_native_selectors() {
        let (light, _) = crate::theme::themes();
        let render = |style| {
            let mut target = cpui::Offscreen::new(1366.0, 768.0, 1.0).expect("offscreen target");
            let mut context = cpui::Context::new(light);
            let mut app = GreeterApp::default();
            app.presentation.session_style = style;
            context.frame(&mut target, &mut app);
            target.snapshot().pixels.clone()
        };

        let pill = render(crate::config::SessionStyle::Pill);
        let field = render(crate::config::SessionStyle::Field);
        let chip = render(crate::config::SessionStyle::Chip);

        assert_ne!(pill, field, "field selectors must be wide and large");
        assert_ne!(pill, chip, "chip selectors must be compact");
    }

    #[test]
    fn hex_colors_require_six_digits() {
        assert_eq!(hex_color("#ff8000", 0.5).unwrap(), Color { r: 1.0, g: 128.0 / 255.0, b: 0.0, a: 0.5 });
        assert!(hex_color("#bad", 1.0).is_none());
    }

    #[test]
    fn default_logo_is_embedded_and_respects_the_configured_size() {
        let (light, _) = crate::theme::themes();
        let mut config = crate::config::GreeterConfig::default();

        assert_eq!(load_logo(&config, &light).expect("embedded Mandara mark").size(), (56, 56));

        config.logo.size = 84.0;
        assert_eq!(load_logo(&config, &light).expect("resized Mandara mark").size(), (84, 84));
    }

    #[test]
    fn presentation_scale_keeps_laptop_layouts_compact_without_shrinking_desktops() {
        assert_eq!(presentation_scale(1_920.0), 1.0);
        assert_eq!(presentation_scale(2_560.0), 1.0);
        assert_eq!(presentation_scale(1_280.0), 0.62);
        assert_eq!(presentation_scale(320.0), 0.62);
        assert_eq!(presentation_scale(f32::NAN), 1.0);
    }

    #[test]
    fn large_text_scales_the_entire_login_composition() {
        let mut config = crate::config::GreeterConfig::default();
        assert_eq!(accessibility_scale(&config), 1.0);

        config.accessibility.large_text = true;
        assert_eq!(accessibility_scale(&config), 1.2);
        assert_eq!(presentation_scale(1_920.0) * accessibility_scale(&config), 1.2);
    }

    #[test]
    fn high_contrast_adds_a_readability_scrim() {
        let mut config = crate::config::GreeterConfig::default();
        config.background.dim = 0.0;
        assert_eq!(effective_backdrop_dim(&Presentation::from_config(&config)), 0.0);

        config.accessibility.high_contrast = true;
        assert_eq!(effective_backdrop_dim(&Presentation::from_config(&config)), 0.25);

        config.background.dim = 0.9;
        assert_eq!(effective_backdrop_dim(&Presentation::from_config(&config)), 1.0);
    }

    #[test]
    fn composition_height_repairs_only_the_doubled_widescreen_shape() {
        assert_eq!(composition_height(1_280.0, 720.0), 720.0);
        assert_eq!(composition_height(1_920.0, 1_080.0), 1_080.0);
        assert_eq!(composition_height(1_280.0, 1_440.0), 720.0);
        assert_eq!(composition_height(1_080.0, 1_920.0), 1_920.0);
    }

    #[test]
    fn keyboard_label_prefers_config_then_system_sources() {
        let configured = crate::config::KeyboardConfig { layout: "  de  ".into() };
        assert_eq!(keyboard_label_from_sources(&configured, Some("us"), None, None), "DE");

        let automatic = crate::config::KeyboardConfig::default();
        assert_eq!(keyboard_label_from_sources(&automatic, Some("fr,us"), None, None), "FR");
        assert_eq!(
            keyboard_label_from_sources(
                &automatic,
                None,
                Some("Section \"InputClass\"\n  Option \"XkbLayout\" \"gb\"\nEndSection"),
                None,
            ),
            "GB"
        );
        assert_eq!(keyboard_label_from_sources(&automatic, None, None, Some("KEYMAP=jp")), "JP");
        assert_eq!(keyboard_label_from_sources(&automatic, None, None, None), "US");
    }

    #[test]
    fn theme_switcher_restores_only_visible_catalog_choices() {
        let mut config = crate::config::GreeterConfig::default();
        config.theme.switcher = vec!["not-a-theme".into(), "night-citrine".into()];
        config.placement_mut(crate::config::Element::Themes).visible = true;
        let state = session_source::GreeterState { theme: Some("night-citrine".into()), ..Default::default() };

        assert_eq!(theme_choices(&config), vec!["night-citrine"]);
        assert_eq!(remembered_theme(&config, &state).as_deref(), Some("night-citrine"));

        config.placement_mut(crate::config::Element::Themes).visible = false;
        assert_eq!(remembered_theme(&config, &state), None);
    }

    #[test]
    fn theme_switcher_cycles_and_persists_the_selected_catalog_entry() {
        let dir = tempfile::tempdir().expect("temporary state directory");
        let mut config = crate::config::GreeterConfig::default();
        config.theme.switcher = vec!["montaza-twilight".into(), "night-citrine".into()];
        config.placement_mut(crate::config::Element::Themes).visible = true;
        let presentation = Presentation::from_config(&config);
        let mut app = GreeterApp {
            config: config.clone(),
            presentation,
            configured_theme: theme::theme_for_config(&config),
            state_path: dir.path().join("state.toml"),
            ..Default::default()
        };

        app.next_theme();

        assert_eq!(app.config.theme.preset, "night-citrine");
        assert_eq!(app.state.theme.as_deref(), Some("night-citrine"));
        assert_eq!(session_source::GreeterState::load(&app.state_path).theme.as_deref(), Some("night-citrine"));
        assert!(!app.theme_applied, "the next frame must install the selected CPUI theme");
    }

    #[test]
    fn visible_theme_switcher_adds_a_native_control() {
        let (light, _) = crate::theme::themes();
        let render = |visible| {
            let mut target = cpui::Offscreen::new(1_366.0, 768.0, 1.0).expect("offscreen target");
            let mut context = cpui::Context::new(light);
            let mut app = GreeterApp::default();
            app.presentation.show_themes = visible;
            assert!(context.frame(&mut target, &mut app).drawn);
            target.snapshot().pixels.clone()
        };

        assert_ne!(render(false), render(true), "enabling themes must expose its interactive chip");
    }

    #[test]
    fn configured_date_patterns_override_the_english_default() {
        assert_eq!(date_pattern("  %Y/%m/%d  "), "%Y/%m/%d");
        assert!(!date_pattern("").is_empty());
    }

    #[test]
    fn submitting_the_password_field_matches_clicking_sign_in() {
        assert!(submit_requested(true, false));
        assert!(submit_requested(false, true));
        assert!(!submit_requested(false, false));
    }

    #[test]
    fn backdrop_size_limits_large_images_without_upscaling() {
        assert_eq!(backdrop_size(7_680, 4_320), (3_200, 1_800));
        assert_eq!(backdrop_size(800, 600), (800, 600));
        assert_eq!(backdrop_size(4_000, 1_000), (3_200, 800));
    }

    #[test]
    fn vignette_matches_the_original_edge_strengths() {
        assert_eq!(vignette_alpha(1.0, 0.0, true), 0.7);
        assert_eq!(vignette_alpha(1.0, 1.0, true), 0.0);
        assert_eq!(vignette_alpha(1.0, 0.0, false), 0.0);
        assert_eq!(vignette_alpha(1.0, 1.0, false), 0.95);
        assert_eq!(vignette_alpha(2.0, 0.0, true), 0.7);
    }

    #[test]
    fn static_backdrop_effects_honor_the_shared_configuration() {
        let mut config = crate::config::GreeterConfig::default();
        config.background.grain = 0.4;
        config.background.orbs = true;
        config.background.orb_intensity = 0.7;
        let presentation = Presentation::from_config(&config);
        let (light, _) = crate::theme::themes();

        assert_eq!(grain_overlay(presentation.backdrop_grain).as_ref().map(Bitmap::size), Some((960, 540)));
        assert_eq!(orb_overlay(&light, presentation.backdrop_orb_intensity).as_ref().map(Bitmap::size), Some((960, 540)));

        config.background.grain = 0.0;
        config.background.orbs = false;
        config.background.orb_intensity = 1.0;
        let presentation = Presentation::from_config(&config);
        assert!(grain_overlay(presentation.backdrop_grain).is_none());
        assert!(orb_overlay(&light, presentation.backdrop_orb_intensity).is_none());
    }

    #[test]
    fn prism_overlay_uses_an_rgba_layer_while_hud_and_horizon_use_canvas_geometry() {
        let (light, _) = crate::theme::themes();

        assert_eq!(backdrop_overlay(&light, crate::config::Overlay::Prism).as_ref().map(Bitmap::size), Some((960, 540)));
        assert!(backdrop_overlay(&light, crate::config::Overlay::None).is_none());
        assert!(backdrop_overlay(&light, crate::config::Overlay::Hud).is_none());
        assert!(backdrop_overlay(&light, crate::config::Overlay::Horizon).is_none());
    }

    #[test]
    fn static_orbs_are_composited_above_the_backdrop() {
        let (light, _) = crate::theme::themes();
        let base = || {
            let presentation = Presentation {
                backdrop_solid: Some(Color { r: 0.04, g: 0.04, b: 0.05, a: 1.0 }),
                backdrop_dim: 0.0,
                backdrop_vignette: 0.0,
                backdrop_tint: None,
                ..Presentation::from_config(&crate::config::GreeterConfig::default())
            };
            GreeterApp {
                backdrop: None,
                presentation,
                orb_overlay: None,
                grain_overlay: None,
                logo: None,
                configured_theme: light,
                theme_applied: false,
                ..Default::default()
            }
        };
        let sample = |app: &mut GreeterApp| {
            let mut target = cpui::Offscreen::new(960.0, 540.0, 1.0).expect("offscreen target");
            let mut context = cpui::Context::new(light);
            context.frame(&mut target, app);
            target.snapshot().pixels[389 * 960 + 173]
        };

        let mut plain = base();
        let plain_pixel = sample(&mut plain);
        let mut decorated = base();
        decorated.orb_overlay = orb_overlay(&light, 1.0);
        let decorated_pixel = sample(&mut decorated);

        assert_ne!(decorated_pixel, plain_pixel, "the lower-left orb must change the backdrop pixels");
    }

    #[test]
    fn configured_backdrop_overlays_are_composited_in_their_own_regions() {
        let (light, _) = crate::theme::themes();
        let base = |overlay| {
            let presentation = Presentation {
                backdrop_solid: Some(Color { r: 0.04, g: 0.04, b: 0.05, a: 1.0 }),
                backdrop_dim: 0.0,
                backdrop_vignette: 0.0,
                backdrop_tint: None,
                backdrop_overlay: overlay,
                ..Presentation::from_config(&crate::config::GreeterConfig::default())
            };
            GreeterApp {
                backdrop: None,
                presentation,
                orb_overlay: None,
                overlay_layer: backdrop_overlay(&light, overlay),
                grain_overlay: None,
                configured_theme: light,
                theme_applied: false,
                ..Default::default()
            }
        };
        let frame = |overlay| {
            let mut target = cpui::Offscreen::new(960.0, 540.0, 1.0).expect("offscreen target");
            let mut context = cpui::Context::new(light);
            let mut app = base(overlay);
            context.frame(&mut target, &mut app);
            target.snapshot().pixels.clone()
        };
        let differs = |before: &[u32], after: &[u32], x: std::ops::Range<usize>, y: std::ops::Range<usize>| {
            y.flat_map(|y| x.clone().map(move |x| y * 960 + x)).any(|index| before[index] != after[index])
        };
        let plain = frame(crate::config::Overlay::None);
        let hud = frame(crate::config::Overlay::Hud);
        let prism = frame(crate::config::Overlay::Prism);
        let horizon = frame(crate::config::Overlay::Horizon);

        assert!(differs(&plain, &hud, 24..42, 120..500), "HUD grid must draw on the backdrop");
        assert!(differs(&plain, &prism, 150..220, 420..500), "Prism glow field must draw on the backdrop");
        assert!(differs(&plain, &horizon, 24..100, 80..150), "Horizon field must replace the backdrop");
    }

    #[test]
    fn manual_login_autofocuses_the_username_before_the_password() {
        let (light, _) = crate::theme::themes();
        let mut target = cpui::Offscreen::new(1366.0, 768.0, 1.0).expect("offscreen target");
        let mut context = cpui::Context::new(light);
        let mut app = GreeterApp::default();
        app.use_manual_username();
        context.frame(&mut target, &mut app);

        context.input.text.push_str("manual-user");
        context.frame(&mut target, &mut app);

        assert_eq!(app.manual_username.as_deref(), Some("manual-user"));
        assert!(app.password.is_empty());
    }

    #[test]
    fn blurred_background_uses_a_small_softened_wallpaper() {
        let dir = tempfile::tempdir().expect("temporary image directory");
        image::RgbaImage::from_pixel(40, 20, image::Rgba([1, 2, 3, 255]))
            .save(dir.path().join("wallpaper.png"))
            .expect("write test wallpaper");
        let mut config = crate::config::GreeterConfig::default();
        config.background.image_dirs = vec![dir.path().to_path_buf()];
        config.background.blur = 0.5;

        assert_eq!(load_backdrop(&config, false).map(|backdrop| backdrop.bitmap.size()), Some((16, 8)));
    }

    #[test]
    fn wallpaper_backdrop_keeps_one_material_seed_from_the_decoded_image() {
        let dir = tempfile::tempdir().expect("temporary image directory");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([220, 42, 85, 255]))
            .save(dir.path().join("wallpaper.png"))
            .expect("write test wallpaper");
        let mut config = crate::config::GreeterConfig::default();
        config.theme.from_wallpaper = true;
        config.background.image_dirs = vec![dir.path().to_path_buf()];

        let backdrop = load_backdrop(&config, false).expect("loaded backdrop");
        assert_eq!(backdrop.bitmap.size(), (8, 8));
        assert_eq!(backdrop.seed.expect("one seed").to_rgba8(), [220, 42, 85, 255]);
    }

    #[test]
    fn solid_background_does_not_load_an_available_image() {
        let dir = tempfile::tempdir().expect("temporary image directory");
        let image_path = dir.path().join("wallpaper.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
            .save(&image_path)
            .expect("write test wallpaper");
        let mut config = crate::config::GreeterConfig::default();
        config.background.mode = crate::config::BackgroundMode::Solid;
        config.background.image_dirs = vec![dir.path().to_path_buf()];

        assert!(load_backdrop(&config, false).is_none());
    }

    #[test]
    fn aurora_background_keeps_an_available_wallpaper() {
        let dir = tempfile::tempdir().expect("temporary image directory");
        let image_path = dir.path().join("wallpaper.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
            .save(&image_path)
            .expect("write test wallpaper");
        let mut config = crate::config::GreeterConfig::default();
        config.background.mode = crate::config::BackgroundMode::Aurora;
        config.background.image_dirs = vec![dir.path().to_path_buf()];

        assert!(load_backdrop(&config, false).is_some());
    }

    #[test]
    fn configured_playlist_selects_the_custom_wallpaper() {
        let dir = tempfile::tempdir().expect("temporary image directory");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
            .save(dir.path().join("alphabetical-first.png"))
            .expect("write first wallpaper");
        image::RgbaImage::from_pixel(2, 1, image::Rgba([4, 5, 6, 255]))
            .save(dir.path().join("chosen-wallpaper.png"))
            .expect("write chosen wallpaper");
        let mut config = crate::config::GreeterConfig::default();
        config.background.image_dirs = vec![dir.path().to_path_buf()];
        config.background.playlist = vec!["chosen-wallpaper.png".into()];

        assert_eq!(load_backdrop(&config, false).map(|backdrop| backdrop.bitmap.size()), Some((2, 1)));
    }

    #[test]
    fn selected_user_wallpaper_overrides_the_configured_wallpaper() {
        let dir = tempfile::tempdir().expect("temporary image directory");
        let configured = dir.path().join("configured.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
            .save(&configured)
            .expect("write configured wallpaper");
        let selected = dir.path().join("selected.png");
        image::RgbaImage::from_pixel(2, 1, image::Rgba([4, 5, 6, 128]))
            .save(&selected)
            .expect("write selected wallpaper");
        let mut config = crate::config::GreeterConfig::default();
        config.background.image_dirs = vec![dir.path().to_path_buf()];

        assert_eq!(
            load_backdrop_with_preferred(&config, false, Some(&selected)).map(|backdrop| backdrop.bitmap.size()),
            Some((2, 1)),
        );
    }

    #[test]
    fn shared_wallpapers_use_only_the_validated_owner_file() {
        use std::os::unix::fs::MetadataExt as _;

        let dir = tempfile::tempdir().expect("temporary wallpaper directory");
        let uid = std::fs::metadata(dir.path()).expect("read temporary directory metadata").uid();
        image::RgbImage::from_pixel(1, 1, image::Rgb([1, 2, 3]))
            .save(dir.path().join("ada.jpg"))
            .expect("write shared wallpaper");
        let users = vec![user_source::User {
            name: "ada".into(),
            display: "Ada".into(),
            uid,
            home: PathBuf::from("/home/ada"),
            shell: "/bin/sh".into(),
        }];

        let wallpapers = shared_wallpapers(&users, true, dir.path());
        assert_eq!(wallpapers.get("ada"), Some(&dir.path().join("ada.jpg")));
        assert!(shared_wallpapers(&users, false, dir.path()).is_empty());
    }

    #[test]
    fn manual_login_restores_the_configured_wallpaper() {
        let dir = tempfile::tempdir().expect("temporary image directory");
        let configured = dir.path().join("configured.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
            .save(&configured)
            .expect("write configured wallpaper");
        let selected = dir.path().join("selected.png");
        image::RgbaImage::from_pixel(2, 1, image::Rgba([4, 5, 6, 255]))
            .save(&selected)
            .expect("write selected wallpaper");
        let mut config = crate::config::GreeterConfig::default();
        config.background.image_dirs = vec![dir.path().to_path_buf()];
        config.theme.from_wallpaper = true;
        let mut app = GreeterApp {
            demo: false,
            users: vec![User { name: "ada".into(), label: "Ada".into(), avatar: None }],
            config: config.clone(),
            wallpapers: [("ada".into(), selected)].into_iter().collect(),
            ..Default::default()
        };

        app.reset_for_selected_user();
        assert_eq!(app.backdrop.as_ref().map(|backdrop| backdrop.bitmap.size()), Some((2, 1)));
        let selected_theme = theme::theme_for_config_seed(&config, app.backdrop.as_ref().and_then(|backdrop| backdrop.seed));
        assert_eq!(app.configured_theme, selected_theme, "selecting a user must update the wallpaper-derived palette");
        app.use_manual_username();
        assert_eq!(app.backdrop.as_ref().map(|backdrop| backdrop.bitmap.size()), Some((1, 1)));
        let configured_theme = theme::theme_for_config_seed(&config, app.backdrop.as_ref().and_then(|backdrop| backdrop.seed));
        assert_eq!(app.configured_theme, configured_theme, "manual login must restore the configured wallpaper palette");
    }

    #[test]
    fn authentication_flow_continues_a_follow_up_pam_prompt() {
        let mut conversation = Conversation::new(Script(VecDeque::from([
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Secret,
                auth_message: "Password:".into(),
            },
            Response::AuthMessage {
                auth_message_type: AuthMessageType::Visible,
                auth_message: "Verification code:".into(),
            },
            Response::Success,
            Response::Success,
        ])));
        let mut prompt = None;

        let (step, _) = advance_authentication(&mut conversation, "ada", "password".into(), &mut prompt);
        assert_eq!(step, Step::Prompt { secret: false, message: "Verification code:".into() });
        assert_eq!(prompt, Some(AuthPrompt { secret: false, message: "Verification code:".into() }));

        let (step, _) = advance_authentication(&mut conversation, "ada", "123456".into(), &mut prompt);
        assert_eq!(step, Step::Authenticated);
        assert_eq!(prompt, None);
    }
}
