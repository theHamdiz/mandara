//! Demo-mode login screen rendered by CPUI.
//!
//! This slice does not talk to greetd and never checks a password. It exists
//! to prove the fullscreen greeter surface, text input and layout on CPUI;
//! the GUI-free greetd/IPC modules come in the next slice.

use cpui::{App, Ui};
use mandara_i18n::t;
use mandara_effects::{CpuiPaint, CpuEffects, EffectsBackend as _, Glass, Rect as FxRect, Rgba, Shadow};

use crate::greetd::{Conversation, DemoGreetd, Step, wipe};
use crate::theme;

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub name: String,
    pub label: String,
}

pub struct GreeterApp {
    pub demo: bool,
    pub users: Vec<User>,
    pub selected: usize,
    pub password: String,
    pub session: String,
    pub sessions: Vec<String>,
    pub status: String,
    pub conversation: Option<Conversation<DemoGreetd>>,
}

impl Default for GreeterApp {
    fn default() -> Self {
        // Demo fixtures are clearly labelled in the UI; they are never shown
        // as real accounts or a real login.
        Self {
            demo: true,
            users: vec![User { name: "demo".into(), label: "Demo user".into() }],
            selected: 0,
            password: String::new(),
            session: "Mandara".into(),
            sessions: vec!["Mandara".into(), "Niri".into(), "Labwc".into()],
            status: String::new(),
            conversation: None,
        }
    }
}

impl App for GreeterApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let _ = ui.set_language(mandara_i18n::language().code());
        ui.column().fill().center().gap(12).children(|ui| {
            ui.canvas(360, 2).paint(|p| {
                let accent = p.theme().accent;
                let mut paint = CpuiPaint(p);
                CpuEffects.glass(
                    &mut paint,
                    FxRect::new(0.0, 0.0, 360.0, 2.0),
                    Glass {
                        radius: 1.0,
                        tint: Rgba::from_cpui(accent),
                        rim_width: 1.0,
                        rim: Rgba::hex(0xffffff).alpha(0.5),
                        shadow: Shadow::default(),
                    },
                );
            });
            ui.card().w(360).children(|ui| {
                ui.title(t("Mandara Login"));
                if self.demo {
                    ui.alert(t("Demo: no password is checked and no session is started."));
                }
                let options = self
                    .users
                    .iter()
                    .enumerate()
                    .map(|(index, user)| (index, user.label.clone()))
                    .collect::<Vec<_>>();
                ui.field(t("User")).children(|ui| {
                    ui.select(&mut self.selected, &options);
                });
                ui.field(t("Password")).children(|ui| {
                    ui.text_input(&mut self.password);
                });
                let sessions = self.sessions.iter().map(|name| (name.clone(), name.clone())).collect::<Vec<_>>();
                ui.field(t("Session")).children(|ui| {
                    ui.select(&mut self.session, &sessions);
                });
                if ui.button(t("Sign in")).primary().clicked() {
                    // Demo only: the copied greetd protocol runs against its
                    // fake daemon; no PAM, no session, no power action.
                    let user = self.users.get(self.selected).map_or_else(String::new, |u| u.name.clone());
                    let mut conversation = Conversation::new(DemoGreetd::default());
                    let (step, _notes) = conversation.begin(&user, Some(self.password.clone()));
                    wipe(&mut self.password);
                    self.status = match step {
                        Step::Authenticated => t("Demo: credentials accepted; no session started.").to_string(),
                        Step::Denied(message) => format!("{}: {message}", t("Demo login denied")),
                        Step::Prompt { message, .. } => message,
                        Step::Failed(message) => format!("{}: {message}", t("Login failed")),
                    };
                    self.conversation = Some(conversation);
                }
                ui.row().gap(8).children(|ui| {
                    for label in [t("Sleep"), t("Restart"), t("Shut down")] {
                        if ui.button(label).clicked() {
                            self.status = t("Demo: power actions are disabled.").to_string();
                        }
                    }
                });
                if !self.status.is_empty() {
                    ui.text(self.status.clone()).muted();
                }
            });
        });
    }
}

pub fn options() -> cpui::Options {
    let (light, dark) = theme::themes();
    cpui::Options::new("Mandara Login").fullscreen(true).themes(light, dark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_starts_with_a_labelled_fixture_user() {
        let app = GreeterApp::default();
        assert!(app.demo);
        assert_eq!(app.users.len(), 1);
        assert_eq!(app.users[0].label, "Demo user");
    }
}
