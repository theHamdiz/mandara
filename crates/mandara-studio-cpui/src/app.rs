//! The Studio shell: navigation, translation, RTL layout and the config pages.
//!
//! State is owned by this struct (CPUI is immediate mode), not in GPUI entities.
//! The plugin store and the remaining pages come with later slices.

use cpui::{App, Ui};
use mandara_effects::{CpuiPaint, CpuEffects, EffectsBackend as _, Glass, Rect as FxRect, Rgba, Shadow};
use mandara_i18n::Lang;
use mandara_theme::MandaraPalette;
use serde_json::Value;

use crate::bidi;
use crate::config_model::ConfigModel;
use crate::i18n::{self, tx};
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
    pub selected_plugin: Option<String>,
}

impl Default for StudioApp {
    fn default() -> Self {
        Self {
            page: Page::Home,
            palette: mandara_theme::engine::default_palette(false),
            tick: 0,
            config: ConfigModel::default(),
            preview: PreviewBackend::default(),
            selected_plugin: None,
        }
    }
}

impl App for StudioApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let rtl = i18n::rtl();
        let _ = ui.set_language(i18n::tag());
        let mut page = self.page;

        ui.container(bidi::row_style(rtl).gap(crate::tokens::spacing::MD)).children(|ui| {
            // In RTL the navigation is declared last, so it lays out on the right.
            if rtl {
                content(ui, &mut self.config, &mut self.preview, &mut self.selected_plugin, &self.palette, self.tick, page, rtl);
                nav(ui, &mut page, rtl);
            } else {
                nav(ui, &mut page, rtl);
                content(ui, &mut self.config, &mut self.preview, &mut self.selected_plugin, &self.palette, self.tick, page, rtl);
            }
        });
        self.page = page;
    }
}

fn nav(ui: &mut Ui<'_>, page: &mut Page, rtl: bool) {
    ui.column().w(180).gap(4).children(|ui| {
        ui.heading(tx("Mandara Studio"));
        for item in Page::ALL {
            ui.sidebar_item(page, item, tx(item.label()));
        }
        ui.text(bidi::ltr_isolate("21 languages", rtl)).muted();
    });
}

#[allow(clippy::too_many_arguments)]
fn content(
    ui: &mut Ui<'_>,
    config: &mut ConfigModel,
    preview: &mut PreviewBackend,
    selected: &mut Option<String>,
    palette: &MandaraPalette,
    tick: u32,
    page: Page,
    rtl: bool,
) {
    ui.column().p(crate::tokens::spacing::LG).gap(8).children(|ui| match page {
        Page::Home => {
            ui.title(tx("Your desktop, your way"));
            ui.text(tx("Shell settings and live previews will be restored here."));
            ui.text(tx("This window runs on CPUI; the shell may still be GPUI during migration."));
            ui.text(bidi::ltr_isolate(&format!("Frame {tick}"), rtl));
            let mut language = i18n::current();
            let options = [
                (Lang::En, "English"),
                (Lang::Ar, "العربية"),
                (Lang::Fa, "فارسی"),
                (Lang::Ur, "اردو"),
                (Lang::Zh, "中文"),
            ];
            if ui.select(&mut language, &options).changed() {
                i18n::select(language);
                let _ = ui.set_language(i18n::tag());
            }
        }
        Page::Bar => {
            ui.title(tx("Bar"));
            ui.text(tx("Settings below are read from the real ShellConfig by JSON pointer."));
            let mut changes: Vec<(&'static str, Value)> = Vec::new();
            ui.form().children(|ui| {
                ui.field(tx("Height")).children(|ui| {
                    let mut height = config.number("/bar/height").unwrap_or(36.0) as f32;
                    if ui.slider(&mut height, 24.0..=72.0).changed() {
                        changes.push(("/bar/height", Value::from(f64::from(height))));
                    }
                });
                ui.field(tx("Edge gap")).children(|ui| {
                    let mut gap = config.number("/bar/edge_gap").unwrap_or(6.0) as f32;
                    if ui.slider(&mut gap, 0.0..=24.0).changed() {
                        changes.push(("/bar/edge_gap", Value::from(f64::from(gap))));
                    }
                });
                ui.field(tx("Corner radius")).children(|ui| {
                    let mut radius = config.number("/bar/corner_radius").unwrap_or(12.0) as f32;
                    if ui.slider(&mut radius, 0.0..=24.0).changed() {
                        changes.push(("/bar/corner_radius", Value::from(f64::from(radius))));
                    }
                });
                ui.field(tx("Opacity")).children(|ui| {
                    let mut opacity = config.number("/bar/opacity").unwrap_or(1.0) as f32;
                    if ui.slider(&mut opacity, 0.0..=1.0).changed() {
                        changes.push(("/bar/opacity", Value::from(f64::from(opacity))));
                    }
                });
                let mut seconds = config.boolean("/bar/show_seconds").unwrap_or(false);
                if ui.switch(&mut seconds, tx("Show seconds")).changed() {
                    changes.push(("/bar/show_seconds", Value::Bool(seconds)));
                }
                let mut over = config.boolean("/bar/over_fullscreen").unwrap_or(false);
                if ui.switch(&mut over, tx("Keep bar above fullscreen")).changed() {
                    changes.push(("/bar/over_fullscreen", Value::Bool(over)));
                }
            });
            for (pointer, value) in changes {
                let text = value.to_string();
                match config.set(pointer, value) {
                    Ok(()) => {
                        if let Err(error) = preview.setting(pointer, &text) {
                            drop(ui.toast(format!("preview: {error}")));
                        }
                    }
                    Err(error) => drop(ui.toast(format!("{pointer}: {error}"))),
                }
            }
        }
        Page::Themes => {
            ui.title(tx("Themes"));
            ui.text(bidi::ltr_isolate(&format!("Palette: {}", palette.name), rtl));
            swatch(ui, tx("Primary"), palette.primary);
            swatch(ui, tx("Surface"), palette.surface_container);
            swatch(ui, tx("On surface"), palette.on_surface);
            swatch(ui, tx("Accent"), palette.primary_glow);
        }
        Page::Plugins => {
            ui.title(tx("Plugins"));
            ui.text(tx("Built-ins start on; third-party plugins need enabling and grants."));
            ui.row().gap(crate::tokens::spacing::MD).children(|ui| {
                ui.column().w(240).gap(2).children(|ui| {
                    for (title, ids) in crate::plugin_catalog::CATEGORIES {
                        ui.sidebar_label(tx(title));
                        for id in *ids {
                            let mut on = config.plugin_enabled(id);
                            if ui.switch(&mut on, *id).changed() {
                                let pointer = if crate::plugin_catalog::is_builtin(id) {
                                    "/plugins/disabled"
                                } else {
                                    "/plugins/enabled"
                                };
                                match config.set_plugin_enabled(id, on) {
                                    Ok(()) => {
                                        let _ = preview.setting(pointer, &on.to_string());
                                    }
                                    Err(error) => drop(ui.toast(format!("{id}: {error}"))),
                                }
                            }
                            if ui.button(format!("{id} ›")).clicked() {
                                *selected = Some((*id).to_string());
                            }
                        }
                    }
                });
                ui.column().p(crate::tokens::spacing::MD).gap(6).children(|ui| {
                    if let Some(id) = selected.as_deref() {
                        ui.heading(id);
                        let category = crate::plugin_catalog::category_of(id).unwrap_or("Third-party");
                        ui.text(format!("{}: {}", tx("Category"), category));
                        ui.text(format!("{}: {}", tx("Enabled"), config.plugin_enabled(id)));
                        ui.sidebar_label(tx("Permissions"));
                        for capability in crate::plugin_catalog::COMMON_CAPABILITIES {
                            let mut granted = config.grants(id).iter().any(|value| value == capability);
                            if ui.switch(&mut granted, *capability).changed() {
                                match config.set_grant(id, capability, granted) {
                                    Ok(()) => {
                                        let pointer = format!("/plugins/grants/{id}/capabilities");
                                        let value = serde_json::to_string(&config.grants(id)).unwrap_or_default();
                                        let _ = preview.setting(&pointer, &value);
                                    }
                                    Err(error) => drop(ui.toast(format!("{capability}: {error}"))),
                                }
                            }
                        }
                    } else {
                        ui.text(tx("Select a plugin to see its settings and permissions."));
                    }
                });
            });
        }
    });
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
