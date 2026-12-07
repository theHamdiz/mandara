//! Login screen rendered by CPUI.
//!
//! Demo mode is the default and never touches a real daemon. Live mode needs
//! both `MANDARA_GREETER_LIVE=1` and a greetd socket; it discovers real users
//! and sessions and drives the same `Conversation` over the real socket.

use std::{collections::HashMap, io, path::{Path, PathBuf}};
use chrono::{Local, Locale};

use cpui::{App, Bitmap, Color, IconName, Rect as CpuiRect, Sizing, Style, Ui};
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
    backdrop_vignette: f32,
    backdrop_grain: f32,
    backdrop_orb_intensity: f32,
    backdrop_overlay: crate::config::Overlay,
    card_enabled: bool,
    card_padding: f32,
    card_radius: f32,
    card_border: f32,
    card_fill: Option<Color>,
    card_border_color: Option<Color>,
    password_width: f32,
    password_large: bool,
    password_placeholder: String,
    password_submit: crate::config::SubmitButton,
    password_reveal_toggle: bool,
    backdrop_solid: Option<Color>,
    backdrop_tint: Option<Color>,
    clock_size: f32,
    date_size: f32,
    date_format: String,
    clock_24h: bool,
    clock_seconds: bool,
    power_suspend: bool,
    power_reboot: bool,
    power_poweroff: bool,
    power_labels: bool,
    power_style: crate::config::PowerStyle,
    power_size: f32,
}

impl Presentation {
    fn from_config(config: &crate::config::GreeterConfig) -> Self {
        let card_width = if config.card.enabled { config.card.width } else { config.password.width };
        Self {
            card_width: card_width.clamp(160.0, 720.0),
            vertical_gap: (config.card.padding * 0.55).clamp(8.0, 28.0),
            avatar_size: config.user.avatar_size.clamp(32.0, 320.0),
            show_user_name: config.user.show_name,
            backdrop_dim: config.background.dim.clamp(0.0, 1.0),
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
            card_fill: hex_color(&config.card.fill, config.card.opacity),
            card_border_color: hex_color(&config.card.border_color, 1.0),
            password_width: config.password.width.clamp(160.0, 720.0),
            password_large: config.password.height >= 52.0,
            password_placeholder: password_placeholder(&config.password.placeholder),
            password_submit: config.password.submit,
            password_reveal_toggle: config.password.reveal_toggle,
            backdrop_solid: hex_color(&config.background.solid, 1.0),
            backdrop_tint: hex_color(&config.background.tint, config.background.tint_strength),
            clock_size: config.clock.size.clamp(24.0, 420.0),
            date_size: config.date.size.clamp(8.0, 120.0),
            date_format: date_pattern(&config.date.format),
            clock_24h: config.clock.format_24h,
            clock_seconds: config.clock.seconds,
            power_suspend: config.power.suspend,
            power_reboot: config.power.reboot,
            power_poweroff: config.power.poweroff,
            power_labels: config.power.labels,
            power_style: config.power.style,
            power_size: config.power.size.clamp(24.0, 72.0),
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

fn date_pattern(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() { t("%A, %-d %B").to_string() } else { value.to_string() }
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
    backdrop: Option<Bitmap>,
    /// Static RGBA layers matching the original backdrop controls. They are
    /// created once, so the greeter does not keep the iGPU awake for effects.
    orb_overlay: Option<Bitmap>,
    /// The dense holographic field used only by `background.overlay = "prism"`.
    overlay_layer: Option<Bitmap>,
    grain_overlay: Option<Bitmap>,
    clock_waker_started: bool,
    theme_applied: bool,
    configured_theme: cpui::Theme,
}

impl Default for GreeterApp {
    fn default() -> Self {
        // Demo fixtures are clearly labelled in the UI; they are never shown
        // as real accounts or a real login.
        let config = crate::config::GreeterConfig::load(true);
        let presentation = Presentation::from_config(&config);
        let configured_theme = theme::theme_for_config(&config);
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
            presentation,
            state: session_source::GreeterState::default(),
            state_path: session_source::state_path(true),
            default_session: 0,
            backdrop: load_backdrop(&config, true),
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
        let config = crate::config::GreeterConfig::load(false);
        let presentation = Presentation::from_config(&config);
        let configured_theme = theme::theme_for_config(&config);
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
        let state_path = session_source::state_path(false);
        let state = session_source::GreeterState::load(&state_path);
        let (users, manual_username) = configured_users(discovered, &config.user, &state);
        let default_session = session_source::default_session_index(&sessions, &config.session.default);
        let session_ids = sessions.iter().map(|session| session.id.clone()).collect::<Vec<_>>();
        let selected = state.last_user.as_ref().and_then(|name| users.iter().position(|user| &user.name == name)).unwrap_or(0);
        let selected_session = users
            .get(selected)
            .map(|user| state.session_index_for(&user.name, &session_ids, default_session))
            .unwrap_or(default_session);
        let selected_wallpaper = users.get(selected).and_then(|user| wallpapers.get(&user.name)).cloned();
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
            presentation,
            state,
            state_path,
            default_session,
            backdrop: load_backdrop_with_preferred(&config, false, selected_wallpaper.as_deref()),
            clock_waker_started: false,
            theme_applied: false,
            configured_theme,
            prompt: None,
        })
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
        ui.stack().fill().children(|ui| {
            if let Some(backdrop) = &self.backdrop {
                ui.image(backdrop).size(Sizing::FILL, Sizing::FILL);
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
                veil.a = self.presentation.backdrop_dim;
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
            ui.column().fill().center().gap(self.presentation.vertical_gap).children(|ui| {
            let now = Local::now();
            let clock_format = match (self.presentation.clock_24h, self.presentation.clock_seconds) {
                (true, true) => "%H:%M:%S",
                (true, false) => "%H:%M",
                (false, true) => "%I:%M:%S %p",
                (false, false) => "%I:%M %p",
            };
            ui.row().center().children(|ui| {
                ui.text(now.format(clock_format)).text_size(self.presentation.clock_size).font_bold();
            });
            ui.row().center().children(|ui| {
                ui.text(localized_date(now, &self.presentation.date_format)).text_size(self.presentation.date_size).muted();
            });
            let mut surface = self.presentation.card_fill.unwrap_or(ui.theme().surface);
            let mut border = self.presentation.card_border_color.unwrap_or(ui.theme().border);
            if !self.presentation.card_enabled {
                surface.a = 0.0;
                border.a = 0.0;
            }
            ui.container(
                Style::column()
                    .w(self.presentation.card_width)
                    .p(self.presentation.card_padding)
                    .gap(self.presentation.vertical_gap)
                    .items_center()
                    .bg(surface)
                    .border(self.presentation.card_border, border)
                    .rounded(self.presentation.card_radius),
            ).children(|ui| {
                // Match the GPUI greeter's login hierarchy: the selected
                // person is the visual focus, with Mandara Login kept as the
                // quiet product label rather than the card's only heading.
                let selected_user = self.manual_username.is_none().then(|| self.users.get(self.selected)).flatten();
                if let Some(user) = selected_user {
                    ui.row().center().children(|ui| {
                        let avatar = ui.avatar(&user.label).size(self.presentation.avatar_size);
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
                if self.demo {
                    ui.container(Style::column().w(self.presentation.password_width)).children(|ui| {
                        ui.alert(t("Demo: no password is checked and no session is started."));
                    });
                }
                let action_label = if self.prompt.is_some() { t("Continue").to_string() } else { t("Sign in").to_string() };
                let mut inline_submit_clicked = false;
                let password_submitted = ui.container(Style::column().w(self.presentation.password_width)).children(|ui| {
                    if self.prompt.is_none() {
                        if let Some(username) = &mut self.manual_username {
                            ui.field(t("Username")).children(|ui| {
                                ui.text_input(username).placeholder(t("Username")).w(self.presentation.password_width).autofocus();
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
                                ui.select(&mut self.selected, &options).w(self.presentation.password_width);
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
                                    (self.presentation.password_width - 52.0 * control_count as f32).max(100.0),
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
                                self.presentation.password_width,
                                self.presentation.password_large,
                                secret,
                                password_autofocus,
                            )
                        }
                    });
                    let sessions = self
                        .session_data
                        .iter()
                        .enumerate()
                        .map(|(index, (name, _, _))| (index, name.clone()))
                        .collect::<Vec<_>>();
                    ui.field(t("Session")).children(|ui| {
                        ui.select(&mut self.selected_session, &sessions).w(self.presentation.password_width);
                    });
                    submitted
                });
                let sign_in_clicked = match self.presentation.password_submit {
                    crate::config::SubmitButton::Inside | crate::config::SubmitButton::Beside => inline_submit_clicked,
                    crate::config::SubmitButton::Hidden => false,
                    crate::config::SubmitButton::Pill => ui.row().center().children(|ui| {
                        ui.button(action_label).primary().w(self.presentation.password_width).clicked()
                    }),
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
                ui.row().center().gap(8).children(|ui| {
                    for action in PowerAction::ALL.into_iter().filter(|action| self.presentation.power_enabled(*action)) {
                        let label = action.label();
                        let mut button = ui.button(label.clone()).icon(power_icon(action));
                        button = match self.presentation.power_style {
                            crate::config::PowerStyle::Soft => button,
                            crate::config::PowerStyle::Outlined => button.outline(),
                            crate::config::PowerStyle::Tonal => button.primary(),
                        };
                        button = if self.presentation.power_size <= 38.0 {
                            button.small()
                        } else if self.presentation.power_size >= 48.0 {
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
                if !self.status.is_empty() {
                    ui.row().center().children(|ui| {
                        ui.text(self.status.clone()).muted();
                    });
                }
            });
            });
        });
    }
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

fn load_backdrop(config: &crate::config::GreeterConfig, demo: bool) -> Option<Bitmap> {
    load_backdrop_with_preferred(config, demo, None)
}

/// Loads the selected account's ownership-validated wallpaper first, then
/// falls back to the configured wallpaper list when it is absent or corrupt.
fn load_backdrop_with_preferred(config: &crate::config::GreeterConfig, demo: bool, preferred: Option<&Path>) -> Option<Bitmap> {
    if config.background.mode == crate::config::BackgroundMode::Solid {
        return None;
    }
    let mut images = crate::config::list_images(&config.image_dirs(demo));
    crate::config::apply_playlist(&mut images, &config.background.playlist);
    preferred.into_iter().chain(images.iter().map(PathBuf::as_path)).find_map(|path| load_backdrop_path(path, config.background.blur))
}

fn load_backdrop_path(path: &Path, blur: f32) -> Option<Bitmap> {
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
    let (width, height) = backdrop_size(image.width(), image.height());
    let image = if (width, height) == (image.width(), image.height()) {
        image
    } else {
        image.resize(width, height, image::imageops::FilterType::Triangle)
    };
    let image = soften_backdrop(image, blur);
    Bitmap::from_rgba(image.width(), image.height(), image.into_raw())
}

pub fn options() -> cpui::Options {
    let (light, dark) = theme::themes();
    cpui::Options::new("Mandara Login").fullscreen(true).themes(light, dark)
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
        config.card.fill = "#123456".into();
        config.card.opacity = 0.4;
        assert_eq!(Presentation::from_config(&config).card_fill.unwrap().a, 0.4);

        config.date.format = "%Y/%m/%d".into();
        assert_eq!(Presentation::from_config(&config).date_format, "%Y/%m/%d");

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
    fn hex_colors_require_six_digits() {
        assert_eq!(hex_color("#ff8000", 0.5).unwrap(), Color { r: 1.0, g: 128.0 / 255.0, b: 0.0, a: 0.5 });
        assert!(hex_color("#bad", 1.0).is_none());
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

        assert_eq!(load_backdrop(&config, false).map(|bitmap| bitmap.size()), Some((16, 8)));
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

        assert_eq!(load_backdrop(&config, false).map(|bitmap| bitmap.size()), Some((2, 1)));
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
            load_backdrop_with_preferred(&config, false, Some(&selected)).map(|bitmap| bitmap.size()),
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
        let mut app = GreeterApp {
            demo: false,
            users: vec![User { name: "ada".into(), label: "Ada".into(), avatar: None }],
            config: config.clone(),
            wallpapers: [("ada".into(), selected)].into_iter().collect(),
            ..Default::default()
        };

        app.reset_for_selected_user();
        assert_eq!(app.backdrop.as_ref().map(Bitmap::size), Some((2, 1)));
        app.use_manual_username();
        assert_eq!(app.backdrop.as_ref().map(Bitmap::size), Some((1, 1)));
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
