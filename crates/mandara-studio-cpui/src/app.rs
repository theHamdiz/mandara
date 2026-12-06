//! The Studio shell: navigation and the first config-backed page.
//!
//! State is owned by this struct (CPUI is immediate mode), not in GPUI entities.
//! The settings registry, plugin store and translations come with later slices.

use cpui::{App, Ui};
use mandara_effects::{CpuiPaint, CpuEffects, EffectsBackend as _, Glass, Rect as FxRect, Rgba, Shadow};
use mandara_theme::MandaraPalette;
use serde_json::Value;

use crate::config_model::ConfigModel;
use crate::preview::{Preview, PreviewBackend};
use crate::theme_bridge;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Bar,
    Themes,
    Plugins,
}

impl Page {
    pub const ALL: [Self; 4] = [Self::Home, Self::Bar, Self::Themes, Self::Plugins];

    pub fn label(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Bar => "Bar",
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
    pub config: ConfigModel,
    pub preview: PreviewBackend,
}

impl Default for StudioApp {
    fn default() -> Self {
        Self {
            page: Page::Home,
            palette: mandara_theme::engine::default_palette(false),
            tick: 0,
            config: ConfigModel::default(),
            preview: PreviewBackend::default(),
        }
    }
}

impl App for StudioApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let mut page = self.page;
        ui.row().gap(12).children(|ui| {
            ui.column().w(180).gap(4).children(|ui| {
                ui.heading("Mandara Studio");
                for item in Page::ALL {
                    ui.sidebar_item(&mut page, item, item.label());
                }
            });
            ui.column().p(16).gap(8).children(|ui| match page {
                Page::Home => {
                    ui.title("Your desktop, your way");
                    ui.text("Shell settings and live previews will be restored here.");
                    ui.text("This window runs on CPUI; the shell may still be GPUI during migration.");
                    ui.text(format_args!("Frame {}", self.tick));
                }
                Page::Bar => {
                    ui.title("Bar");
                    ui.text("Settings below are read from the real ShellConfig by JSON pointer.");
                    let mut changes: Vec<(&'static str, Value)> = Vec::new();
                    ui.form().children(|ui| {
                        ui.field("Height").children(|ui| {
                            let mut height = self.config.number("/bar/height").unwrap_or(36.0) as f32;
                            if ui.slider(&mut height, 24.0..=72.0).changed() {
                                changes.push(("/bar/height", Value::from(f64::from(height))));
                            }
                        });
                        ui.field("Edge gap").children(|ui| {
                            let mut gap = self.config.number("/bar/edge_gap").unwrap_or(6.0) as f32;
                            if ui.slider(&mut gap, 0.0..=24.0).changed() {
                                changes.push(("/bar/edge_gap", Value::from(f64::from(gap))));
                            }
                        });
                        ui.field("Corner radius").children(|ui| {
                            let mut radius = self.config.number("/bar/corner_radius").unwrap_or(12.0) as f32;
                            if ui.slider(&mut radius, 0.0..=24.0).changed() {
                                changes.push(("/bar/corner_radius", Value::from(f64::from(radius))));
                            }
                        });
                        ui.field("Opacity").children(|ui| {
                            let mut opacity = self.config.number("/bar/opacity").unwrap_or(1.0) as f32;
                            if ui.slider(&mut opacity, 0.0..=1.0).changed() {
                                changes.push(("/bar/opacity", Value::from(f64::from(opacity))));
                            }
                        });
                        let mut seconds = self.config.boolean("/bar/show_seconds").unwrap_or(false);
                        if ui.switch(&mut seconds, "Show seconds").changed() {
                            changes.push(("/bar/show_seconds", Value::Bool(seconds)));
                        }
                        let mut over = self.config.boolean("/bar/over_fullscreen").unwrap_or(false);
                        if ui.switch(&mut over, "Keep bar above fullscreen").changed() {
                            changes.push(("/bar/over_fullscreen", Value::Bool(over)));
                        }
                    });
                    for (pointer, value) in changes {
                        let text = value.to_string();
                        match self.config.set(pointer, value) {
                            Ok(()) => {
                                if let Err(error) = self.preview.setting(pointer, &text) {
                                    drop(ui.toast(format!("preview: {error}")));
                                }
                            }
                            Err(error) => drop(ui.toast(format!("{pointer}: {error}"))),
                        }
                    }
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
        self.page = page;
    }
}

fn swatch(ui: &mut Ui<'_>, label: &str, color: mandara_theme::Color) {
    ui.text(label);
    ui.canvas(220, 24).paint(|p| {
        let mut paint = CpuiPaint(p);
        let tint = Rgba::from_cpui(theme_bridge::color(color));
        CpuEffects.glass(
            &mut paint,
            FxRect::new(0.0, 0.0, 220.0, 24.0),
            Glass {
                radius: crate::tokens::spacing::SM,
                tint,
                rim_width: 1.0,
                rim: Rgba::hex(0xffffff).alpha(0.5),
                shadow: Shadow::default(),
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_starts_on_home() {
        let app = StudioApp::default();
        assert_eq!(app.page, Page::Home);
        assert_eq!(Page::ALL.len(), 4);
    }
}
