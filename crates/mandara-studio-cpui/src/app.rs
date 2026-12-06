//! The first Studio slice: navigation, a palette gallery and the widget bridge.
//!
//! State is owned by this struct (CPUI is immediate mode), not in GPUI entities.
//! The real settings registry and shell IPC are deliberately absent here.

use cpui::{App, Rect, Ui};
use mandara_theme::MandaraPalette;

use crate::theme_bridge;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Themes,
    Plugins,
}

impl Page {
    pub const ALL: [Self; 3] = [Self::Home, Self::Themes, Self::Plugins];

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Themes => "Themes",
            Self::Plugins => "Plugins",
        }
    }
}

pub struct StudioApp {
    pub page: Page,
    pub palette: MandaraPalette,
    /// Bumped by the benchmark so every frame rebuilds real content.
    pub tick: u32,
}

impl Default for StudioApp {
    fn default() -> Self {
        Self {
            page: Page::Home,
            palette: mandara_theme::engine::default_palette(false),
            tick: 0,
        }
    }
}

impl App for StudioApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let mut next = None;
        ui.row().gap(12).children(|ui| {
            ui.column().w(180).gap(4).children(|ui| {
                ui.heading("Mandara Studio");
                for page in Page::ALL {
                    if ui.button(page.label()).clicked() {
                        next = Some(page);
                    }
                }
            });
            ui.column().p(16).gap(8).children(|ui| match self.page {
                Page::Home => {
                    ui.title("Your desktop, your way");
                    ui.text("Shell settings and live previews will be restored here.");
                    ui.text("This window runs on CPUI; the shell may still be GPUI during migration.");
                    ui.text(format_args!("Frame {}", self.tick));
                }
                Page::Themes => {
                    ui.title("Themes");
                    ui.text(format_args!("Palette: {}", self.palette.name));
                    swatch(ui, "Primary", self.palette.primary);
                    swatch(ui, "Surface", self.palette.surface_container);
                    swatch(ui, "On surface", self.palette.on_surface);
                    swatch(ui, "Accent", self.palette.primary_glow);
                }
                Page::Plugins => {
                    ui.title("Plugins");
                    ui.text("The plugin store and grants pages come with the registry port.");
                }
            });
        });
        if let Some(page) = next {
            self.page = page;
        }
    }
}

fn swatch(ui: &mut Ui<'_>, label: &str, color: mandara_theme::Color) {
    ui.text(label);
    ui.canvas(220, 24).paint(|p| {
        p.rounded(Rect::new(0.0, 0.0, 220.0, 24.0), 6.0, theme_bridge::color(color));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_starts_on_home() {
        assert_eq!(StudioApp::default().page, Page::Home);
    }
}
